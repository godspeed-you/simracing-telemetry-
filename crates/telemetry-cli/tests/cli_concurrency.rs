//! Multi-process store concurrency (review finding CR-001), synthetic data.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

fn bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_simtel"));
    c.env_remove("SIMTEL_STORE");
    c.env_remove("SIMTEL_DEBUG_PAUSE_AT");
    c
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "simtel-conc-{tag}-{}-{}",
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

/// Write `n` distinct synthetic LD files (a byte after the venue string's
/// NUL terminator differs, so hashes and session ids differ).
fn distinct_files(t: &Tmp, n: u8) -> Vec<String> {
    let base = t.0.join("base.ld");
    let o = bin()
        .args(["synth-ld", "--out", &base.to_string_lossy()])
        .output()
        .unwrap();
    assert!(o.status.success());
    let bytes = std::fs::read(&base).unwrap();
    (0..n)
        .map(|i| {
            let mut b = bytes.clone();
            b[0x15E + 63] = 100 + i;
            let p = t.0.join(format!("f{i}.ld"));
            std::fs::write(&p, b).unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {}\nstderr: {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

fn import(store: &str, file: &str, extra: &[&str]) -> Command {
    let mut c = bin();
    c.args(["import", file, "--store", store, "--no-ldx", "--json"])
        .args(extra);
    c
}

#[test]
fn parallel_import_processes_share_a_store() {
    let t = Tmp::new("parallel");
    let store = t.s("st");
    let mut files = distinct_files(&t, 6);
    // The same content twice under different names.
    std::fs::copy(&files[0], t.0.join("dup.ld")).unwrap();
    files.push(t.s("dup.ld"));
    files.push(files[0].clone());
    let children: Vec<_> = files
        .iter()
        .map(|f| {
            import(&store, f, &["--lock-timeout", "120"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut imported = 0;
    let mut present = 0;
    for c in children {
        let o = c.wait_with_output().unwrap();
        assert_eq!(
            o.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        match json(&o)["outcome"].as_str().unwrap() {
            "imported" => imported += 1,
            "already_present" => present += 1,
            x => panic!("{x}"),
        }
    }
    // 6 distinct sessions; the two extra copies of f0 are duplicates.
    assert_eq!((imported, present), (6, 2));
    let l = json(
        &bin()
            .args(["list", "--store", &store, "--json"])
            .output()
            .unwrap(),
    );
    let l = l.as_array().unwrap();
    assert_eq!(l.len(), 6);
    for s in l {
        let o = bin()
            .args(["verify", s["id"].as_str().unwrap(), "--store", &store])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0));
    }
    let o = bin()
        .args(["doctor", "--deep", "--json", "--store", &store])
        .output()
        .unwrap();
    let d = json(&o);
    let orphans = d["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "reconcile")
        .unwrap()["detail"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(orphans.contains("tmp=0 orphans=0"), "{orphans}");
}

fn wait_for_pause(child: &mut std::process::Child) -> std::thread::JoinHandle<()> {
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::spawn(move || {
        let mut tx = Some(tx);
        for line in std::io::BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if line.contains("simtel-debug: paused at")
                && let Some(tx) = tx.take()
            {
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60))
        .expect("child import reached the pause point");
    h
}

/// An import process stopped while holding the write lock with its data
/// file already renamed into place (worst case of CR-001), then killed.
#[test]
fn killed_import_process_is_recovered_without_damage() {
    let t = Tmp::new("killed");
    let store = t.s("st");
    let files = distinct_files(&t, 2);
    // Create the store first.
    assert!(
        import(&store, &files[1], &[])
            .output()
            .unwrap()
            .status
            .success()
    );

    let mut child = import(&store, &files[0], &[])
        .env("SIMTEL_DEBUG_PAUSE_AT", "renamed:60000")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let reader = wait_for_pause(&mut child);
    let sessions_dir = Path::new(&store).join("sessions");
    assert_eq!(std::fs::read_dir(&sessions_dir).unwrap().count(), 2);

    // Readers are not blocked and do not see the uncommitted session.
    let l = json(
        &bin()
            .args(["list", "--store", &store, "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(l.as_array().unwrap().len(), 1);
    // A second writer waits for the lock and then gives up explicitly;
    // it must not delete the active import's file.
    let o = import(&store, &files[0], &["--lock-timeout", "0.5"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("locked"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(std::fs::read_dir(&sessions_dir).unwrap().count(), 2);

    // Crash the paused import. The OS releases its lock.
    child.kill().unwrap();
    let _ = child.wait();
    let _ = reader.join();

    // Recovery removes exactly the abandoned file; nothing is damaged.
    let d = json(
        &bin()
            .args([
                "doctor",
                "--json",
                "--store",
                &store,
                "--lock-timeout",
                "10",
            ])
            .output()
            .unwrap(),
    );
    let checks = d["checks"].as_array().unwrap();
    let rec = checks.iter().find(|c| c["check"] == "reconcile").unwrap();
    assert_eq!(rec["ok"], true, "{rec}");
    assert!(
        rec["detail"].as_str().unwrap().contains("orphans=1"),
        "{rec}"
    );
    let dmg = checks.iter().find(|c| c["check"] == "damaged").unwrap();
    assert_eq!(dmg["ok"], true, "{dmg}");

    // The interrupted file can be imported again.
    let o = import(&store, &files[0], &[]).output().unwrap();
    assert_eq!(json(&o)["outcome"], "imported");
    let l = json(
        &bin()
            .args(["list", "--store", &store, "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(l.as_array().unwrap().len(), 2);
    for s in l.as_array().unwrap() {
        let o = bin()
            .args(["verify", s["id"].as_str().unwrap(), "--store", &store])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0));
    }
}

#[test]
fn list_on_missing_store_is_empty() {
    let t = Tmp::new("missing");
    let o = bin()
        .args(["list", "--store", &t.s("nope"), "--json"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(json(&o), serde_json::json!([]));
    assert!(!t.0.join("nope").exists(), "read-only list created a store");
}
