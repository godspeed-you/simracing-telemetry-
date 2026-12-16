//! SPEC-003B commands: migrate, analyze, intervals, relations, layout,
//! family, reference, compare and cache (docs/CLI.md).

use crate::{CliResult, StoreArg, WriteStoreArg, open_store, open_store_ro, parse_session};
use clap::Subcommand;
use serde_json::json;
use std::path::{Path, PathBuf};
use telemetry_analysis::intervals::IntervalClass;
use telemetry_reference::compare::{Request, compare, events_csv, traces_csv};
use telemetry_reference::index::{families_of, index_session};
use telemetry_reference::intervals::{classify_sessions, layout_identity, session_facts};
use telemetry_reference::refs::{create_full, create_partial, revalidate_all, validate};
use telemetry_reference::{Library, ServiceError};
use telemetry_storage::{ImportEvidence, MigrateReport};

/// Actor recorded in the audit log for CLI operations (the owner at the
/// terminal).
pub const ACTOR: &str = "cli";

fn e(x: ServiceError) -> String {
    x.to_string()
}

fn pretty(v: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

#[derive(Subcommand, Debug)]
pub enum LayoutOp {
    /// Show the effective layout identity and its evidence
    Show {
        session: String,
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Assign a canonical layout slug ([a-z0-9-]); audited, reversible
    Assign {
        session: String,
        layout: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Remove the owner assignment (falls back to import evidence)
    Unassign {
        session: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
}

#[derive(Subcommand, Debug)]
pub enum FamilyOp {
    /// Separate two sessions that the relations linked
    Split {
        a: String,
        b: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Join two sessions into one family
    Merge {
        a: String,
        b: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Use this session as its family's representative
    Representative {
        session: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Deactivate an override by its number
    Undo {
        id: i64,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Show overrides and the audit log
    Log {
        #[command(flatten)]
        store: StoreArg,
    },
}

#[derive(Subcommand, Debug)]
pub enum RefOp {
    /// Create a reference from a consistent interval
    Create {
        session: String,
        /// Interval key (see `simtel intervals`)
        interval: String,
        #[arg(long, default_value = "")]
        label: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Create a partial-inspection reference over FROM..TO seconds of an interval
    Partial {
        session: String,
        interval: String,
        /// Start, seconds since the recording start
        #[arg(long)]
        from: f64,
        /// End, seconds since the recording start
        #[arg(long)]
        to: f64,
        #[arg(long, default_value = "")]
        label: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// List references with their status and validation result
    List {
        #[command(flatten)]
        store: StoreArg,
        #[arg(long)]
        json: bool,
    },
    /// Retire a reference (telemetry and the record are kept)
    Retire {
        id: String,
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Re-validate every active reference; orphan those whose inputs changed
    Validate {
        #[command(flatten)]
        store: WriteStoreArg,
    },
    /// Set the shared selection: primary first, then up to three overlays
    Select {
        ids: Vec<String>,
        #[command(flatten)]
        store: WriteStoreArg,
    },
}

#[derive(Subcommand, Debug)]
pub enum CacheOp {
    /// Show entries and bytes of the derived cache
    Stats {
        #[command(flatten)]
        store: StoreArg,
    },
    /// Remove every cache entry (references and selection are kept)
    Clear {
        #[command(flatten)]
        store: WriteStoreArg,
    },
}

pub fn migrate(store: &WriteStoreArg, backup: Option<&Path>, json_out: bool) -> CliResult<()> {
    let root = store
        .store
        .store
        .clone()
        .unwrap_or_else(crate::default_store);
    let timeout = std::time::Duration::from_secs_f64(store.lock_timeout);
    let r = telemetry_storage::migrate(&root, timeout, backup, None).map_err(|x| x.to_string())?;
    if json_out {
        outln!("{}", pretty(&r));
        return Ok(());
    }
    match r {
        MigrateReport::Migrated {
            from,
            to,
            sessions,
            layout_evidence_rows,
            backup,
        } => {
            outln!(
                "migrated catalog {from} -> {to}: {sessions} session(s), {layout_evidence_rows} layout evidence row(s)"
            );
            match backup {
                Some(b) => outln!(
                    "backup     {} (restore: stop simtel, copy it back to catalog.sqlite)",
                    b.display()
                ),
                None => outln!("backup     none (no --backup given)"),
            }
            outln!("next       simtel analyze   (index relations and interval facts)");
        }
        MigrateReport::AlreadyCurrent { version } => outln!("already current (catalog {version})"),
    }
    Ok(())
}

/// Folder evidence from `<car>/<layout>/file.ld`: only the two names.
pub fn folder_evidence(file: &Path) -> ImportEvidence {
    let name = |p: Option<&Path>| {
        p.and_then(|x| x.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    };
    let layout_dir = file.parent();
    ImportEvidence {
        layout_folder: name(layout_dir),
        car_folder: name(layout_dir.and_then(|p| p.parent())),
    }
}

/// Post-import analysis (index + interval facts). Failures are reported,
/// never fatal: the import itself has committed.
pub fn post_import(store: telemetry_storage::Store, id: &str) -> serde_json::Value {
    let mut lib = Library::new(store);
    let idx = index_session(&mut lib, id);
    let facts = session_facts(&mut lib, id);
    json!({
        "index": match &idx { Ok(r) => json!({"status": r.status, "blocks": r.blocks, "relations": r.relations.iter().filter(|x| x.kind != "distinct").map(|x| json!({"a": x.a, "b": x.b, "kind": x.kind})).collect::<Vec<_>>()}), Err(x) => json!({"error": x.to_string()}) },
        "facts": match &facts { Ok(f) => json!({"markers": f.markers.len(), "resets": f.resets.len(), "missing": f.missing}), Err(x) => json!({"error": x.to_string()}) },
    })
}

pub fn analyze(sessions: &[String], store: &WriteStoreArg, json_out: bool) -> CliResult<()> {
    let st = open_store(store)?;
    let mut lib = Library::new(st);
    let all: Vec<String> = if sessions.is_empty() {
        lib.store
            .list()
            .map_err(|x| x.to_string())?
            .into_iter()
            .map(|s| s.id)
            .collect()
    } else {
        for s in sessions {
            parse_session(s)?;
        }
        sessions.to_vec()
    };
    let mut out = Vec::new();
    for id in &all {
        let r = index_session(&mut lib, id).map_err(e)?;
        let f = session_facts(&mut lib, id).map_err(e)?;
        if !json_out {
            outln!(
                "{id}  index {} ({} blocks, {} candidate(s)), {} marker(s), {} reset(s){}",
                r.status,
                r.blocks,
                r.candidates,
                f.markers.len(),
                f.resets.len(),
                r.reason
                    .as_deref()
                    .map(|x| format!(" — {x}"))
                    .unwrap_or_default()
            );
        }
        out.push(json!({"session": id, "index": r, "markers": f.markers.len(), "resets": f.resets.len(), "missing": f.missing}));
    }
    let orphaned = revalidate_all(&mut lib, ACTOR).map_err(e)?;
    for (id, why) in &orphaned {
        if !json_out {
            outln!("reference {id} orphaned: {why}");
        }
    }
    if json_out {
        outln!(
            "{}",
            pretty(&json!({"sessions": out, "orphaned": orphaned}))
        );
    }
    Ok(())
}

pub fn intervals(session: Option<&str>, store: &StoreArg, json_out: bool) -> CliResult<()> {
    let st = open_store_ro(store)?;
    let mut lib = Library::new(st);
    let only: Vec<String> = session.map(|s| vec![s.to_string()]).unwrap_or_default();
    let v = classify_sessions(&mut lib, &only).map_err(e)?;
    if json_out {
        outln!("{}", pretty(&v));
        return Ok(());
    }
    for s in &v {
        outln!(
            "{}  car {}  layout {} ({}){}",
            s.session,
            s.car.as_deref().unwrap_or("?"),
            s.layout.layout.as_deref().unwrap_or("-"),
            s.layout.status,
            s.duplicate_of
                .as_deref()
                .map(|d| format!("  duplicate of {d}"))
                .unwrap_or_default()
        );
        outln!(
            "  layout stats: limiter {} m/s (n {}), median closed distance {} m (n {})",
            s.stats
                .limiter_mps
                .map_or("-".into(), |x| format!("{x:.2}")),
            s.stats.limiter_n,
            s.stats.median_m.map_or("-".into(), |x| format!("{x:.1}")),
            s.stats.closed_n
        );
        for iv in &s.intervals {
            outln!(
                "  {:<34} {:<24} {:>8.3} s {:>9} m  {:?}->{:?}",
                iv.key,
                iv.class.label(),
                iv.duration_ns as f64 * 1e-9,
                iv.distance_m.map_or("-".into(), |d| format!("{d:.1}")),
                iv.start.source,
                iv.end.source
            );
            if iv.class != IntervalClass::Consistent {
                for r in &iv.reasons {
                    outln!("      - {r}");
                }
            }
        }
        if !s.missing.is_empty() {
            outln!("  missing: {}", s.missing.join("; "));
        }
    }
    outln!("timing: unverified (no independent timing source); 'consistent' is not 'verified'");
    Ok(())
}

pub fn relations(store: &StoreArg, json_out: bool) -> CliResult<()> {
    let st = open_store_ro(store)?;
    let f = families_of(&st).map_err(e)?;
    if json_out {
        outln!("{}", pretty(&f));
        return Ok(());
    }
    outln!("rule {}: {} famil(ies)", f.rule, f.families.len());
    for fam in f.families.iter().filter(|x| x.members.len() > 1) {
        outln!(
            "  family of {} (coverage {}): {}",
            fam.representative,
            fam.coverage,
            fam.members.join(", ")
        );
        for n in &fam.notes {
            outln!("    note: {n}");
        }
    }
    for r in f.relations.iter().filter(|r| r.kind != "distinct") {
        outln!("  {} {} {}  ({})", r.a, r.kind, r.b, r.evidence);
    }
    if !f.not_evaluated.is_empty() {
        outln!(
            "  not evaluated (run `simtel analyze`): {}",
            f.not_evaluated.join(", ")
        );
    }
    Ok(())
}

pub fn layout(op: LayoutOp) -> CliResult<()> {
    match op {
        LayoutOp::Show {
            session,
            store,
            json,
        } => {
            parse_session(&session)?;
            let st = open_store_ro(&store)?;
            let li = layout_identity(&st, &session).map_err(e)?;
            if json {
                outln!("{}", pretty(&li));
            } else {
                outln!(
                    "{session}: {} {}",
                    li.status,
                    li.layout.as_deref().unwrap_or("-")
                );
                for ev in &li.evidence {
                    outln!(
                        "  {} {:<14} {:<24} raw {:?}{}",
                        if ev.active { "*" } else { " " },
                        ev.source,
                        ev.layout,
                        ev.raw,
                        ev.car_folder
                            .as_deref()
                            .map(|c| format!(" car folder {c:?}"))
                            .unwrap_or_default()
                    );
                }
                if let Some(r) = &li.reason {
                    outln!("  {r}");
                }
            }
        }
        LayoutOp::Assign {
            session,
            layout,
            store,
        } => {
            parse_session(&session)?;
            let mut st = open_store(&store)?;
            st.assign_layout(&session, Some(&layout), ACTOR)
                .map_err(|x| x.to_string())?;
            outln!("{session}: layout assigned {layout} (owner)");
            let orphaned = revalidate_all(&mut Library::new(st), ACTOR).map_err(e)?;
            for (id, why) in orphaned {
                outln!("reference {id} orphaned: {why}");
            }
        }
        LayoutOp::Unassign { session, store } => {
            parse_session(&session)?;
            let mut st = open_store(&store)?;
            st.assign_layout(&session, None, ACTOR)
                .map_err(|x| x.to_string())?;
            outln!("{session}: owner layout assignment removed");
            let orphaned = revalidate_all(&mut Library::new(st), ACTOR).map_err(e)?;
            for (id, why) in orphaned {
                outln!("reference {id} orphaned: {why}");
            }
        }
    }
    Ok(())
}

pub fn family(op: FamilyOp) -> CliResult<()> {
    let (store, args): (&WriteStoreArg, (&str, String, Option<String>)) = match &op {
        FamilyOp::Split { a, b, store } => (store, ("split", a.clone(), Some(b.clone()))),
        FamilyOp::Merge { a, b, store } => (store, ("merge", a.clone(), Some(b.clone()))),
        FamilyOp::Representative { session, store } => {
            (store, ("representative", session.clone(), None))
        }
        FamilyOp::Undo { id, store } => {
            let mut st = open_store(store)?;
            let ok = st.undo_override(*id, ACTOR).map_err(|x| x.to_string())?;
            outln!(
                "{}",
                if ok {
                    format!("override #{id} undone")
                } else {
                    format!("override #{id} was not active")
                }
            );
            return Ok(());
        }
        FamilyOp::Log { store } => {
            let st = open_store_ro(store)?;
            for o in st.overrides().map_err(|x| x.to_string())? {
                outln!(
                    "#{} {} {} {} {} by {}",
                    o.id,
                    if o.active { "active  " } else { "inactive" },
                    o.op,
                    o.a,
                    o.b.unwrap_or_default(),
                    o.actor
                );
            }
            for l in st.override_log(50).map_err(|x| x.to_string())? {
                outln!("log {} {} {} {}", l.at_unix, l.actor, l.action, l.detail);
            }
            return Ok(());
        }
    };
    parse_session(&args.1)?;
    if let Some(b) = &args.2 {
        parse_session(b)?;
    }
    let mut st = open_store(store)?;
    let id = st
        .add_override(args.0, &args.1, args.2.as_deref(), ACTOR)
        .map_err(|x| x.to_string())?;
    outln!(
        "override #{id}: {} {} {}",
        args.0,
        args.1,
        args.2.unwrap_or_default()
    );
    Ok(())
}

pub fn reference(op: RefOp) -> CliResult<()> {
    match op {
        RefOp::Create {
            session,
            interval,
            label,
            store,
        } => {
            parse_session(&session)?;
            let mut lib = Library::new(open_store(&store)?);
            let r = create_full(&mut lib, &session, &interval, &label, ACTOR).map_err(e)?;
            outln!(
                "reference {} v{} ({}, {} / {}) from {} {}",
                r.id,
                r.version,
                r.kind,
                r.car,
                r.layout,
                r.session_id,
                r.interval_key
            );
        }
        RefOp::Partial {
            session,
            interval,
            from,
            to,
            label,
            store,
        } => {
            parse_session(&session)?;
            if !(from.is_finite() && to.is_finite() && from >= 0.0 && to > from) {
                return Err("--from/--to must be finite seconds with from < to".into());
            }
            let mut lib = Library::new(open_store(&store)?);
            let r = create_partial(
                &mut lib,
                &session,
                &interval,
                (from * 1e9) as i64,
                (to * 1e9) as i64,
                &label,
                ACTOR,
            )
            .map_err(e)?;
            outln!("partial-inspection reference {} v{}", r.id, r.version);
        }
        RefOp::List { store, json } => {
            let st = open_store_ro(&store)?;
            let rows = st.references().map_err(|x| x.to_string())?;
            let sel = st.selection().map_err(|x| x.to_string())?;
            let mut lib = Library::new(st);
            let mut out = Vec::new();
            for r in rows {
                let v = validate(&mut lib, &r).map_err(e)?;
                let slot = sel.iter().find(|s| s.reference_id == r.id).map(|s| s.slot);
                if !json {
                    outln!(
                        "{} v{:<3} {:<8} {:<18} {} / {}  {} {}{}{}",
                        r.id,
                        r.version,
                        r.status,
                        r.kind,
                        r.car,
                        r.layout,
                        r.session_id,
                        r.interval_key,
                        slot.map(|s| if s == 0 {
                            "  [primary]".to_string()
                        } else {
                            format!("  [overlay {s}]")
                        })
                        .unwrap_or_default(),
                        v.as_deref()
                            .map(|x| format!("  UNAVAILABLE: {x}"))
                            .unwrap_or_default()
                    );
                }
                out.push(json!({"reference": r, "selection_slot": slot, "unavailable": v}));
            }
            if json {
                outln!("{}", pretty(&out));
            }
        }
        RefOp::Retire { id, store } => {
            let mut st = open_store(&store)?;
            st.set_reference_status(&id, "retired", Some("retired by owner"), ACTOR)
                .map_err(|x| x.to_string())?;
            outln!("reference {id} retired (telemetry kept)");
        }
        RefOp::Validate { store } => {
            let mut lib = Library::new(open_store(&store)?);
            let o = revalidate_all(&mut lib, ACTOR).map_err(e)?;
            if o.is_empty() {
                outln!("all active references valid");
            }
            for (id, why) in o {
                outln!("reference {id} orphaned: {why}");
            }
        }
        RefOp::Select { ids, store } => {
            let mut st = open_store(&store)?;
            st.set_selection(&ids, ACTOR).map_err(|x| x.to_string())?;
            outln!(
                "selection: {}",
                if ids.is_empty() {
                    "cleared".into()
                } else {
                    ids.join(", ")
                }
            );
        }
    }
    Ok(())
}

pub fn compare_cmd(
    session: &str,
    interval: &str,
    refs: &[String],
    partial_start: Option<f64>,
    out: &Path,
    store: &WriteStoreArg,
) -> CliResult<()> {
    parse_session(session)?;
    let mut lib = Library::new(open_store(store)?);
    let req = Request {
        session: session.into(),
        interval_key: interval.into(),
        references: refs.to_vec(),
        partial_start_ns: partial_start.map(|s| (s * 1e9) as i64),
    };
    let r = compare(&mut lib, &req).map_err(e)?;
    std::fs::create_dir_all(out).map_err(|x| format!("{}: {x}", out.display()))?;
    let t0 = r
        .payload
        .current
        .interval_key
        .split(':')
        .nth(1)
        .and_then(|x| x.parse::<i64>().ok())
        .unwrap_or(0);
    let t0 = req.partial_start_ns.unwrap_or(t0);
    let files: [(&str, String); 3] = [
        ("report.json", pretty(&r)),
        ("traces.csv", traces_csv(&r, t0)),
        ("events.csv", events_csv(&r)),
    ];
    for (name, body) in &files {
        let p: PathBuf = out.join(name);
        if p.exists() {
            return Err(format!(
                "{} exists; choose an empty --out directory",
                p.display()
            ));
        }
        std::fs::write(&p, body).map_err(|x| format!("{}: {x}", p.display()))?;
    }
    for s in &r.payload.slots {
        if s.available {
            outln!(
                "slot {} {} v{}: final delta {}  coverage {:?}  anchors {}/{} rejected",
                s.slot,
                s.reference.id,
                s.reference.version,
                match (s.summary.final_delta_s, s.summary.final_delta_resolution_s) {
                    (Some(d), Some(res)) => format!(
                        "{:+.*} s (estimated, resolution {res} s)",
                        if res < 1.0 { 1 } else { 0 },
                        telemetry_analysis::metrics::round_to(d, res)
                    ),
                    (Some(_), None) => "too uncertain to display".into(),
                    _ => "unavailable".into(),
                },
                s.summary.coverage,
                s.summary.anchors_accepted,
                s.summary.anchors_rejected
            );
        } else {
            outln!(
                "slot {} {}: unavailable — {}",
                s.slot,
                s.reference.id,
                s.unavailable_reason.clone().unwrap_or_default()
            );
        }
    }
    outln!(
        "wrote report.json, traces.csv, events.csv to {}",
        out.display()
    );
    Ok(())
}

pub fn cache(op: CacheOp) -> CliResult<()> {
    match op {
        CacheOp::Stats { store } => {
            let st = open_store_ro(&store)?;
            let s = st
                .cache_stats(telemetry_storage::v2::DEFAULT_CACHE_BYTES)
                .map_err(|x| x.to_string())?;
            outln!("{}", pretty(&s));
        }
        CacheOp::Clear { store } => {
            let mut st = open_store(&store)?;
            let n = st.cache_clear().map_err(|x| x.to_string())?;
            outln!("removed {n} cache entr(ies)");
        }
    }
    Ok(())
}
