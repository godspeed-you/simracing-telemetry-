//! End-to-end service flow on synthetic multi-lap sessions.
use std::fs;
use std::path::PathBuf;
use telemetry_analysis::intervals::{BoundarySource, IntervalClass};
use telemetry_analysis::relations::RelationKind;
use telemetry_motec::{ImportOptions, InputFile, import_ld};
use telemetry_reference::compare::{Request, compare, events_csv, traces_csv};
use telemetry_reference::index::{families_of, index_session, pair};
use telemetry_reference::intervals::classify_sessions;
use telemetry_reference::refs::{create_full, create_partial, revalidate_all, validate};
use telemetry_reference::synthld::{SynthSession, default_laps, generate};
use telemetry_reference::{Library, ServiceError};
use telemetry_storage::{ImportEvidence, InsertOutcome, Store, StoreOptions};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-svc-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn import(st: &mut Store, s: &SynthSession, name: &str, layout_folder: Option<&str>) -> String {
    let f = format!("{name}.ld");
    let x = format!("{name}.ldx");
    let sess = import_ld(
        InputFile {
            file_name: &f,
            bytes: &s.ld,
        },
        Some(InputFile {
            file_name: &x,
            bytes: &s.ldx,
        }),
        &ImportOptions::default(),
    )
    .unwrap();
    let ev = ImportEvidence {
        car_folder: Some("Synthetic GT".into()),
        layout_folder: layout_folder.map(str::to_string),
    };
    match st.insert_session_with(&sess, &ev).unwrap() {
        InsertOutcome::Imported(id) | InsertOutcome::AlreadyPresent(id) => id.0,
    }
}

fn opts() -> StoreOptions {
    StoreOptions {
        min_free_bytes: 0,
        ..StoreOptions::default()
    }
}

#[test]
fn import_index_classify_reference_compare_report() {
    let t = TempDir::new("flow");
    let (store, _) = Store::open(&t.0.join("store"), opts()).unwrap();
    let mut lib = Library::new(store);
    let full = generate(&default_laps(), Some(3));
    let sid = import(&mut lib.store, &full, "laps", Some("Synthetic Circuit"));
    let rep = index_session(&mut lib, &sid).unwrap();
    assert_eq!(rep.status, "indexed");
    assert!(rep.blocks > 100);
    let si = classify_sessions(&mut lib, &[]).unwrap();
    assert_eq!(si.len(), 1);
    let s = &si[0];
    assert_eq!(s.layout.status, "agreed");
    assert_eq!(s.layout.resolved(), Some("synthetic-circuit"));
    let classes: Vec<_> = s.intervals.iter().map(|i| i.class).collect();
    println!("classes {classes:?}; stats {:?}", s.stats);
    for iv in &s.intervals {
        println!(
            "  {} {:?} {:?} {:?}",
            iv.key, iv.class, iv.distance_m, iv.reasons
        );
    }
    // laps 0..2 consistent, lap 3 interrupted by the respawn
    let laps: Vec<_> = s
        .intervals
        .iter()
        .filter(|i| i.start.source == BoundarySource::Ldx && i.end.source == BoundarySource::Ldx)
        .collect();
    assert_eq!(laps.len(), 4, "four marker-bounded laps");
    assert_eq!(laps[3].class, IntervalClass::Interrupted);
    assert!(
        laps[..3]
            .iter()
            .all(|i| i.class == IntervalClass::Consistent)
    );
    assert!(
        s.intervals
            .iter()
            .all(|i| i.class != IntervalClass::Verified)
    );
    assert_eq!(s.lap_beacon, "all zero (no timing evidence)");
    // a reference only from a consistent interval
    let refused = create_full(&mut lib, &sid, &laps[3].key, "x", "owner").unwrap_err();
    assert!(matches!(refused, ServiceError::Refused(_)), "{refused}");
    let r0 = create_full(&mut lib, &sid, &laps[0].key, "lap 1", "owner").unwrap();
    let r0b = create_full(&mut lib, &sid, &laps[0].key, "lap 1", "owner").unwrap();
    assert_eq!(r0.id, r0b.id, "identity is deterministic");
    assert!(r0.id.starts_with("r-") && r0.id.len() == 18);
    let r2 = create_full(&mut lib, &sid, &laps[2].key, "lap 3", "owner").unwrap();
    assert_eq!(r2.version, 2);
    assert_eq!(validate(&mut lib, &r0).unwrap(), None);
    // offline comparison of lap 2 against two references
    let req = Request {
        session: sid.clone(),
        interval_key: laps[1].key.clone(),
        references: vec![r0.id.clone(), r2.id.clone()],
        partial_start_ns: None,
    };
    let a = compare(&mut lib, &req).unwrap();
    let b = compare(&mut lib, &req).unwrap();
    assert_eq!(
        serde_json::to_string(&a.payload).unwrap(),
        serde_json::to_string(&b.payload).unwrap(),
        "deterministic payload"
    );
    let sl = &a.payload.slots[0];
    assert!(sl.available);
    assert!(sl.summary.end_pair);
    let truth = full.lap_times[1] - full.lap_times[0];
    let got = sl.summary.final_delta_s.unwrap();
    println!(
        "lap 2 vs lap 1: final delta {got:.3} s (truth {truth:.3}), coverage {:?}, anchors {}/{}",
        sl.summary.coverage, sl.summary.anchors_accepted, sl.summary.anchors_rejected
    );
    assert!((got - truth).abs() < 0.05, "{got} vs {truth}");
    assert!(sl.summary.coverage.get("anchored").copied().unwrap_or(0.0) > 0.99);
    assert!(!sl.analysis.events.is_empty() && !sl.analysis.segments.is_empty());
    let directional: Vec<_> = sl
        .analysis
        .events
        .iter()
        .filter(|e| e.directional)
        .collect();
    println!("directional events: {}", directional.len());
    assert!(
        !directional.is_empty(),
        "the research perturbations are detected"
    );
    let json = serde_json::to_string(&a).unwrap();
    assert!(json.contains("simtel-comparison-1"));
    assert!(
        !json.contains("laps.ld"),
        "no source file names in the report"
    );
    let csv = traces_csv(&a, laps[1].start.t_ns);
    assert!(csv.lines().count() > 1000);
    let ev = events_csv(&a);
    assert!(ev.contains(",segment,") && ev.contains(",event,"));
    // incompatible reference: different layout assignment refuses
    lib.store
        .assign_layout(&sid, Some("other-layout"), "owner")
        .unwrap();
    let why = validate(&mut lib, &r0).unwrap();
    println!("after re-assignment: {why:?}");
    assert!(why.unwrap().contains("layout"));
    let orphaned = revalidate_all(&mut lib, "owner").unwrap();
    assert_eq!(orphaned.len(), 2);
    assert_eq!(
        lib.store.reference(&r0.id).unwrap().unwrap().status,
        "orphaned"
    );
    let a2 = compare(&mut lib, &req).unwrap();
    assert!(
        a2.payload
            .slots
            .iter()
            .all(|s| !s.available && s.unavailable_reason.is_some())
    );
}

#[test]
fn partial_inspection_is_a_separate_type() {
    let t = TempDir::new("partial");
    let (store, _) = Store::open(&t.0.join("store"), opts()).unwrap();
    let mut lib = Library::new(store);
    let full = generate(&default_laps(), Some(3));
    let sid = import(&mut lib.store, &full, "laps", Some("Synthetic Circuit"));
    let si = classify_sessions(&mut lib, &[]).unwrap().remove(0);
    let laps: Vec<_> = si
        .intervals
        .iter()
        .filter(|i| i.start.source == BoundarySource::Ldx && i.end.source == BoundarySource::Ldx)
        .cloned()
        .collect();
    // inspect the first 40 s of lap 1 against the first 40 s of lap 3
    let (a0, a1) = (
        laps[0].start.t_ns + 5_000_000_000,
        laps[0].start.t_ns + 45_000_000_000,
    );
    let p = create_partial(&mut lib, &sid, &laps[0].key, a0, a1, "partial", "owner").unwrap();
    assert_eq!(p.kind, "partial-inspection");
    let req = Request {
        session: sid.clone(),
        interval_key: laps[2].key.clone(),
        references: vec![p.id.clone()],
        partial_start_ns: None,
    };
    assert!(
        compare(&mut lib, &req).is_err(),
        "a partial comparison needs a selected start"
    );
    let rep = compare(
        &mut lib,
        &Request {
            partial_start_ns: Some(laps[2].start.t_ns + 5_000_000_000),
            ..req
        },
    )
    .unwrap();
    assert_eq!(rep.payload.comparison_type, "partial-inspection");
    let sl = &rep.payload.slots[0];
    assert!(sl.available);
    assert_eq!(sl.summary.final_delta_s, None, "no whole-run delta");
    assert!(!sl.summary.end_pair);
}

#[test]
fn overlapping_recordings_form_a_family() {
    let t = TempDir::new("family");
    let (store, _) = Store::open(&t.0.join("store"), opts()).unwrap();
    let mut lib = Library::new(store);
    let sims = default_laps();
    let four = generate(&sims, None);
    let two = generate(&sims[..2], None);
    let a = import(&mut lib.store, &four, "four", Some("Synthetic Circuit"));
    let b = import(&mut lib.store, &two, "two", Some("Synthetic Circuit"));
    index_session(&mut lib, &a).unwrap();
    let rb = index_session(&mut lib, &b).unwrap();
    println!("{:?}", rb.relations);
    let p = pair(&lib.store, &a, &b).unwrap();
    assert_eq!(p.kind, RelationKind::PartialOverlap, "{p:?}");
    assert!(p.run_samples > 6000);
    let f = families_of(&lib.store).unwrap();
    assert_eq!(f.families.len(), 1);
    assert_eq!(f.families[0].representative, a, "longest member");
    assert_eq!(f.families[0].coverage, "incomplete");
    // the owner splits them: two families, evidence unchanged
    let id = lib
        .store
        .add_override("split", &a, Some(&b), "owner")
        .unwrap();
    assert_eq!(families_of(&lib.store).unwrap().families.len(), 2);
    assert_eq!(
        pair(&lib.store, &a, &b).unwrap().kind,
        RelationKind::PartialOverlap
    );
    lib.store.undo_override(id, "owner").unwrap();
    assert_eq!(families_of(&lib.store).unwrap().families.len(), 1);
    // statistics use the representative only: the duplicate is labelled
    let si = classify_sessions(&mut lib, std::slice::from_ref(&b))
        .unwrap()
        .remove(0);
    assert_eq!(si.duplicate_of.as_deref(), Some(a.as_str()));
}

#[test]
fn compatibility_refuses_layout_car_direction_timing_and_simulator_mismatches() {
    use telemetry_reference::refs::{Identity, compatibility};
    let t = TempDir::new("compat");
    let (store, _) = Store::open(&t.0.join("store"), opts()).unwrap();
    let mut lib = Library::new(store);
    let full = generate(&default_laps(), Some(3));
    let sid = import(&mut lib.store, &full, "laps", Some("Synthetic Circuit"));
    let si = classify_sessions(&mut lib, &[]).unwrap().remove(0);
    let iv = si
        .intervals
        .iter()
        .find(|i| i.class == IntervalClass::Consistent)
        .unwrap()
        .clone();
    let r = create_full(&mut lib, &sid, &iv.key, "x", "test").unwrap();
    let base: Identity = serde_json::from_str(&r.identity_json).unwrap();
    assert!(compatibility(&base, &si, &iv).compatible);
    type Mutate = Box<dyn Fn(&mut Identity)>;
    let cases: [(&str, Mutate); 5] = [
        ("layout", Box::new(|i| i.layout = "other".into())),
        ("car", Box::new(|i| i.car = "Other Car".into())),
        (
            "direction",
            Box::new(|i| i.direction = Some("counter-clockwise".into())),
        ),
        (
            "timing domain",
            Box::new(|i| i.timing_domain = "other-domain".into()),
        ),
        (
            "simulator",
            Box::new(|i| i.simulator = Some("Other Sim".into())),
        ),
    ];
    let mut si_sim = si.clone();
    si_sim.simulator = Some("Assetto Corsa EVO".into());
    for (what, f) in cases {
        let mut id = base.clone();
        f(&mut id);
        let s = if what == "simulator" { &si_sim } else { &si };
        let c = compatibility(&id, s, &iv);
        println!("{what}: {:?}", c.refusals);
        assert!(!c.compatible, "{what} mismatch must refuse");
        assert!(
            c.refusals
                .iter()
                .any(|x| x.contains(what) || (what == "timing domain" && x.contains("timing"))),
            "{what}: {:?}",
            c.refusals
        );
    }
    // a current interval without a comparable start is refused
    let edge = si.intervals.iter().find(|i| !i.start.source.is_crossing());
    if let Some(e) = edge {
        assert!(!compatibility(&base, &si, e).compatible);
    }
}
