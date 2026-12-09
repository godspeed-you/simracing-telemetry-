//! End-to-end tests of the `simtel` binary against synthetic fixtures only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SMALL_SESSION: &str = "s-7a91e36555856997";

fn bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_simtel"));
    c.env_remove("SIMTEL_STORE");
    c
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().expect("spawn simtel")
}

fn ok_json(args: &[&str]) -> serde_json::Value {
    let o = run(args);
    assert_eq!(
        o.status.code(),
        Some(0),
        "args {args:?}\nstderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "args {args:?}: stdout is not JSON ({e})\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-cli-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn s(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn synth_and_import(t: &Tmp) -> String {
    let o = run(&["synth-ld", "--out", &t.s("s.ld")]);
    assert!(o.status.success());
    let v = ok_json(&["import", &t.s("s.ld"), "--store", &t.s("st"), "--json"]);
    assert_eq!(v["outcome"], "imported");
    v["session_id"].as_str().unwrap().to_owned()
}

#[test]
fn import_is_idempotent_and_listed() {
    let t = Tmp::new("import");
    let id = synth_and_import(&t);
    assert_eq!(id, SMALL_SESSION, "synthetic fixture id is pinned");
    let again = ok_json(&["import", &t.s("s.ld"), "--store", &t.s("st"), "--json"]);
    assert_eq!(again["outcome"], "already_present");
    assert_eq!(again["session_id"], SMALL_SESSION);

    let list = ok_json(&["list", "--store", &t.s("st"), "--json"]);
    let arr = list.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], SMALL_SESSION);
}

#[test]
fn inspect_file_and_stored_session_agree() {
    let t = Tmp::new("inspect");
    let id = synth_and_import(&t);
    let from_file = ok_json(&["inspect", &t.s("s.ld"), "--json"]);
    let from_store = ok_json(&["inspect", &id, "--store", &t.s("st"), "--json"]);
    assert_eq!(from_file["session"]["id"], from_store["session"]["id"]);
    assert_eq!(from_file["total_samples"], from_store["total_samples"]);
    assert_eq!(
        from_file["session"]["channels"].as_array().unwrap().len(),
        from_store["session"]["channels"].as_array().unwrap().len()
    );
}

#[test]
fn virtual_clock_replay_is_deterministic_across_processes() {
    let t = Tmp::new("replay");
    let id = synth_and_import(&t);
    let args = [
        "replay",
        &id,
        "--store",
        &t.s("st"),
        "--speed",
        "10",
        "--virtual-clock",
        "--gap",
        "2.0:2.5",
        "--json",
    ];
    let a = ok_json(&args);
    let b = ok_json(&args);
    assert_eq!(a["ended"], "Completed");
    assert_eq!(a["samples"], b["samples"]);
    assert_eq!(a["trace_sha256"], b["trace_sha256"]);
    assert!(a["gap_or_disconnect_events"].as_u64().unwrap() >= 1);
    // Unpaced replay delivers the same samples (gap removes some, so compare
    // against an ungapped run instead).
    let full = ok_json(&[
        "replay",
        &id,
        "--store",
        &t.s("st"),
        "--speed",
        "max",
        "--json",
    ]);
    assert_eq!(full["samples"], 23928);
}

#[test]
fn verify_export_doctor() {
    let t = Tmp::new("verify");
    let id = synth_and_import(&t);
    let o = run(&["verify", &id, "--store", &t.s("st")]);
    assert_eq!(o.status.code(), Some(0));

    let o = run(&["export", &id, "--out", &t.s("exp"), "--store", &t.s("st")]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(&t.s("exp")).join("manifest.json")).unwrap(),
    )
    .unwrap();
    assert!(manifest.is_object());

    let d = run(&["doctor", "--deep", "--store", &t.s("st")]);
    assert_eq!(d.status.code(), Some(0));
}

#[test]
fn errors_use_exit_code_2() {
    let t = Tmp::new("errors");
    let o = run(&["inspect", &t.s("missing.ld")]);
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty());

    synth_and_import(&t);
    let o = run(&["verify", "s-0000000000000000", "--store", &t.s("st")]);
    assert_eq!(o.status.code(), Some(2));

    let o = run(&[
        "replay",
        SMALL_SESSION,
        "--store",
        &t.s("st"),
        "--speed",
        "0",
    ]);
    assert_eq!(o.status.code(), Some(2));
    let o = run(&[
        "replay",
        SMALL_SESSION,
        "--store",
        &t.s("st"),
        "--gap",
        "2.0:0.5",
    ]);
    assert_eq!(o.status.code(), Some(2), "inverted gap must be rejected");

    // Not an LD file.
    std::fs::write(t.0.join("junk.ld"), b"not motec").unwrap();
    let o = run(&["import", &t.s("junk.ld"), "--store", &t.s("st")]);
    assert_eq!(o.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn closed_stdout_is_not_a_panic() {
    let t = Tmp::new("pipe");
    synth_and_import(&t);
    let mut child = bin()
        .args([
            "replay",
            SMALL_SESSION,
            "--store",
            &t.s("st"),
            "--speed",
            "max",
            "--output",
            "jsonl",
            "--max-print",
            "100000",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take()); // close the read end before the child writes
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("panicked"), "stderr: {err}");
    assert_eq!(o.status.code(), Some(0));
}
