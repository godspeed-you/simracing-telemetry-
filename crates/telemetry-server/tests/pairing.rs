//! R11 (CR-017, ADR-0009): four-digit PIN pairing over HTTP, local
//! rearming through the loopback admin listener, bind policy, session
//! behaviour. Unit tests of the PIN state machine are in `src/auth.rs`.

mod common;

use common::*;
use std::time::Duration;
use telemetry_server::admin;
use telemetry_server::auth::PairingMode;
use telemetry_server::config::{ConfigError, pairing_mode, validate};
use telemetry_server::{ServeConfig, Server};

fn pin_cfg_private(store: &std::path::Path) -> Option<ServeConfig> {
    let ip = private_ipv4()?;
    let mut c = ServeConfig::new(store.to_path_buf());
    c.bind = std::net::SocketAddr::from((ip, 0));
    c.lan = true;
    c.browser_control = true;
    Some(c)
}

async fn pair_raw(r: &Running, pin: &str) -> Resp {
    post(
        r,
        "/api/v1/auth/pair",
        &serde_json::json!({"code": pin}).to_string(),
        None,
        None,
    )
    .await
}

fn other_pin(r: &Running) -> String {
    (0..10_000)
        .map(|n| format!("{n:04}"))
        .find(|x| Some(x) != r.codes.viewer.as_ref() && Some(x) != r.codes.operator.as_ref())
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pin_pairing_roles_single_use_limits_and_local_rearm() {
    watchdog(120, async {
        let fx = fixture(30);
        let Some(cfg) = pin_cfg_private(&fx.store) else {
            println!("SKIPPED: this machine has no private IPv4 address for a LAN bind");
            return;
        };
        assert_eq!(
            pairing_mode(&cfg),
            PairingMode::Pin,
            "PIN is the default on a private bind"
        );
        let r = start(cfg).await;
        let (v, o) = (
            r.codes.viewer.clone().unwrap(),
            r.codes.operator.clone().unwrap(),
        );
        assert_eq!(r.codes.mode, PairingMode::Pin);
        assert!(v.len() == 4 && o.len() == 4 && v != o);
        // public status: open, no PINs
        let st = get(&r, "/api/v1/auth/session", None).await;
        assert_eq!(st.json()["pairing"]["state"], "open");
        assert_eq!(st.json()["pairing"]["mode"], "pin");
        assert!(!st.body.contains(&v) && !st.body.contains(&o));
        // anonymous LAN client: refused
        assert_eq!(get(&r, "/api/v1/capabilities", None).await.status, 401);
        // wrong PIN: generic answer
        let bad = pair_raw(&r, &other_pin(&r)).await;
        assert_eq!(bad.status, 401, "{}", bad.body);
        assert_eq!(bad.json()["error"]["code"], "bad_code");
        // the entered PIN selects the role (no role in the request)
        let vr = pair_raw(&r, &v).await;
        assert_eq!(vr.status, 200, "{}", vr.body);
        assert_eq!(vr.json()["role"], "viewer");
        let (vc, vx) = (
            vr.cookie().unwrap(),
            vr.json()["csrf"].as_str().unwrap().to_string(),
        );
        let or = pair_raw(&r, &o).await;
        assert_eq!(or.json()["role"], "operator");
        let oc = or.cookie().unwrap();
        // single use: both PINs used -> pairing closed
        let again = pair_raw(&r, &v).await;
        assert_eq!(again.status, 403, "{}", again.body);
        assert_eq!(again.json()["error"]["code"], "pairing_closed");
        // the viewer stays a viewer
        let sel = serde_json::json!({"references":[]}).to_string();
        assert_eq!(
            post(&r, "/api/v2/comparison", &sel, Some(&vc), Some(&vx))
                .await
                .status,
            403
        );
        assert_eq!(
            get(&r, "/api/v1/capabilities", Some(&vc)).await.json()["pairing_mode"],
            "pin"
        );
        // reconnects need no new PIN: the session cookie keeps working
        for _ in 0..3 {
            let mut ws = ws_hello(&r, Some(&vc), 30, None).await;
            let mut seen = Seen::default();
            read_until(&mut ws, Duration::from_secs(5), &mut seen, |s| {
                !s.of_type("snapshot").is_empty()
            })
            .await;
            assert!(!seen.of_type("welcome").is_empty());
        }
        // diagnostics never show PINs
        let d = get(&r, "/api/v1/diagnostics", Some(&oc)).await;
        assert!(!d.body.contains(&format!("\"{v}\"")) && !d.body.contains(&format!("\"{o}\"")));
        // local rearm through the admin listener
        let f = admin::read_file(&fx.store).expect("admin file");
        assert!(
            f.addr.starts_with("127.0.0.1:"),
            "loopback only: {}",
            f.addr
        );
        let (code, body) = admin::request(&f, "POST", "/local/pairing/rearm").unwrap();
        assert_eq!(code, 200, "{body}");
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        let (v2, o2) = (
            j["viewer_pin"].as_str().unwrap().to_string(),
            j["operator_pin"].as_str().unwrap().to_string(),
        );
        assert_eq!(
            get(&r, "/api/v1/auth/session", None).await.json()["pairing"]["state"],
            "open"
        );
        // per-client limit: three wrong PINs, then this client is refused
        let wrong = (0..10_000)
            .map(|n| format!("{n:04}"))
            .find(|x| x != &v2 && x != &o2)
            .unwrap();
        for _ in 0..3 {
            assert_eq!(pair_raw(&r, &wrong).await.status, 401);
        }
        let limited = pair_raw(&r, &v2).await;
        assert_eq!(limited.status, 429, "{}", limited.body);
        // existing sessions are unaffected by the limit and the rearm
        assert_eq!(get(&r, "/api/v1/capabilities", Some(&vc)).await.status, 200);
        assert_eq!(get(&r, "/api/v1/capabilities", Some(&oc)).await.status, 200);
        // the next rearm clears the limits; the new PIN pairs
        let (code, body) = admin::request(&f, "POST", "/local/pairing/rearm").unwrap();
        assert_eq!(code, 200);
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        let v3 = j["viewer_pin"].as_str().unwrap();
        assert_eq!(pair_raw(&r, v3).await.json()["role"], "viewer");
        let file = fx.store.join(admin::ADMIN_FILE);
        r.stop().await;
        assert!(!file.exists(), "admin file removed at shutdown");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admin_listener_requires_the_local_token() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = ServeConfig::new(fx.store.clone());
        cfg.bind = "127.0.0.1:0".parse().unwrap();
        cfg.browser_control = true;
        let r = start(cfg).await;
        assert_eq!(r.codes.mode, PairingMode::Pin);
        let f = admin::read_file(&fx.store).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(fx.store.join(admin::ADMIN_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o600, "owner-only admin file");
        }
        let a: std::net::SocketAddr = f.addr.parse().unwrap();
        let host = a.to_string();
        let localhost = format!("localhost:{}", a.port());
        let path = "/local/pairing/rearm";
        let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("no token", vec![("Host", &host)]),
            (
                "wrong token",
                vec![("Host", &host), ("X-Simtel-Admin", "00")],
            ),
            (
                "browser origin",
                vec![
                    ("Host", &host),
                    ("X-Simtel-Admin", &f.token),
                    ("Origin", "http://evil.example"),
                ],
            ),
            (
                "cookie",
                vec![
                    ("Host", &host),
                    ("X-Simtel-Admin", &f.token),
                    ("Cookie", "x=y"),
                ],
            ),
            // CR-019: strict Host (the CLI sends the announced address)
            (
                "foreign host",
                vec![("Host", "evil.example"), ("X-Simtel-Admin", &f.token)],
            ),
            (
                "localhost alias",
                vec![("Host", &localhost), ("X-Simtel-Admin", &f.token)],
            ),
        ];
        for (what, h) in cases {
            let resp = http(a, "POST", path, &h, Some("")).await;
            assert_eq!(resp.status, 403, "{what}: {}", resp.body);
        }
        let ok = http(
            a,
            "GET",
            "/local/pairing",
            &[("Host", &host), ("X-Simtel-Admin", &f.token)],
            None,
        )
        .await;
        assert_eq!(ok.status, 200, "{}", ok.body);
        assert!(
            !ok.body.contains(r.codes.operator.as_deref().unwrap()),
            "status has no PINs"
        );
        // the main listener has no admin route
        let main = post(&r, path, "{}", None, None).await;
        assert!(
            matches!(main.status, 404 | 405),
            "{} {}",
            main.status,
            main.body
        );
        r.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn high_entropy_mode_is_kept_and_rearm_refused() {
    watchdog(60, async {
        let fx = fixture(30);
        let mut cfg = local_cfg(&fx.store);
        cfg.browser_control = true;
        let r = start(cfg).await;
        assert_eq!(r.codes.mode, PairingMode::Code);
        assert!(r.codes.operator.as_ref().unwrap().len() > 20);
        assert!(
            admin::read_file(&fx.store).is_err(),
            "no admin listener in code mode"
        );
        // a code pairs several browsers (v0.0.2 behaviour)
        let c = r.codes.operator.clone().unwrap();
        pair(&r, &c).await;
        pair(&r, &c).await;
        r.stop().await;
    })
    .await;
}

#[test]
fn bind_policy_for_pins() {
    let st = std::path::PathBuf::from("/nonexistent");
    let cfg = |bind: &str, lan: bool| {
        let mut c = ServeConfig::new(st.clone());
        c.bind = bind.parse().unwrap();
        c.lan = lan;
        c
    };
    // defaults
    assert_eq!(
        pairing_mode(&cfg("127.0.0.1:8080", false)),
        PairingMode::Pin
    );
    assert_eq!(
        pairing_mode(&cfg("192.168.0.50:8080", true)),
        PairingMode::Pin
    );
    assert_eq!(pairing_mode(&cfg("[fd00::5]:8080", true)), PairingMode::Pin);
    assert_eq!(pairing_mode(&cfg("0.0.0.0:8080", true)), PairingMode::Code);
    assert_eq!(
        pairing_mode(&cfg("100.64.0.5:8080", true)),
        PairingMode::Code
    );
    assert_eq!(pairing_mode(&cfg("8.8.4.4:8080", true)), PairingMode::Code);
    // an explicit PIN on wildcard or non-private binds is refused
    let mut w = cfg("0.0.0.0:8080", true);
    w.allow_wildcard_bind = true;
    w.allowed_hosts = vec!["rig.local".into()];
    assert!(validate(&w).is_ok());
    w.pairing = Some(PairingMode::Pin);
    assert_eq!(validate(&w), Err(ConfigError::PinNeedsPrivateBind));
    let mut p = cfg("8.8.4.4:8080", true);
    p.allow_non_private_bind = true;
    assert!(validate(&p).is_ok());
    p.pairing = Some(PairingMode::Pin);
    assert_eq!(validate(&p), Err(ConfigError::PinNeedsPrivateBind));
    // high-entropy codes stay available everywhere
    let mut l = cfg("192.168.0.50:8080", true);
    l.pairing = Some(PairingMode::Code);
    assert!(validate(&l).is_ok());
    // window bounds
    l.pairing_window = Duration::from_secs(30);
    assert!(validate(&l).is_err());
    l.pairing_window = Duration::from_secs(31 * 60);
    assert!(validate(&l).is_err());
    let _ = Server::has_dashboard();
}

/// CR-019 (Unix): the CLI refuses an admin file that other users could read
/// or that is not a regular file.
#[cfg(unix)]
#[test]
fn unix_admin_file_must_be_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let d = TempDir::new("adminperm");
    std::fs::create_dir_all(&d.0).unwrap();
    let f = admin::AdminFile {
        format: admin::ADMIN_FORMAT.into(),
        addr: "127.0.0.1:9".into(),
        token: "00".repeat(32),
        pid: 1,
    };
    let path = admin::write_file(&d.0, &f).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(admin::read_file(&d.0).is_ok());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        admin::read_file(&d.0).is_err(),
        "world-readable file refused"
    );
    std::fs::remove_file(&path).unwrap();
    let other = d.0.join("elsewhere.json");
    std::fs::write(&other, serde_json::to_vec(&f).unwrap()).unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&other, &path).unwrap();
    assert!(admin::read_file(&d.0).is_err(), "symlink refused");
}

/// SDDL (owner + DACL) of a file, read natively (no external tool).
#[cfg(windows)]
#[allow(unsafe_code)]
fn sddl_of(path: &std::path::Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `w` is a NUL-terminated path; the optional out-pointers are
    // null; `sd` receives a LocalAlloc'd descriptor freed below.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    assert_eq!(rc, 0, "GetNamedSecurityInfoW failed");
    let mut text: *mut u16 = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `sd` is a valid descriptor; `text` receives a LocalAlloc'd
    // NUL-terminated string of `len` characters, freed below.
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            info,
            &mut text,
            &mut len,
        )
    };
    assert_ne!(
        ok, 0,
        "ConvertSecurityDescriptorToStringSecurityDescriptorW failed"
    );
    // SAFETY: `text` points to `len` valid UTF-16 units (incl. NUL).
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len as usize) })
        .trim_end_matches('\0')
        .to_string();
    // SAFETY: both were allocated by the calls above and are not used again.
    unsafe {
        LocalFree(text as _);
        LocalFree(sd as _);
    }
    s
}

/// CR-019 (Windows): the token file gets a protected owner-only DACL even
/// in a directory whose inherited ACL grants Everyone read access. The
/// check reads the file's security descriptor back (not just a successful
/// write); a normally created file in the same directory is the negative
/// control.
#[cfg(windows)]
#[test]
fn windows_admin_file_has_owner_only_protected_dacl() {
    let d = TempDir::new("admindacl");
    std::fs::create_dir_all(&d.0).unwrap();
    let dir = d.0.display().to_string();
    // a shared directory: Everyone (S-1-1-0) may read, inherited by files
    let o = std::process::Command::new("icacls")
        .args([&dir, "/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let control = d.0.join("control.txt");
    std::fs::write(&control, b"x").unwrap();
    let control_sddl = sddl_of(&control);
    assert!(
        control_sddl.contains(";;;WD)"),
        "negative control inherits Everyone: {control_sddl}"
    );
    let f = admin::AdminFile {
        format: admin::ADMIN_FORMAT.into(),
        addr: "127.0.0.1:9".into(),
        token: "00".repeat(32),
        pid: 1,
    };
    let path = admin::write_file(&d.0, &f).unwrap();
    let sddl = sddl_of(&path);
    println!("admin file SDDL: {sddl}");
    let dacl = &sddl[sddl.find("D:").expect("DACL")..];
    assert!(
        dacl.starts_with("D:P"),
        "protected DACL (no inheritance): {sddl}"
    );
    for forbidden in [";;;WD)", ";;;BU)", ";;;AU)", ";;;IU)", ";;;AN)"] {
        assert!(!dacl.contains(forbidden), "{forbidden} in {sddl}");
    }
    assert!(!dacl.contains("ID;"), "no inherited entries: {sddl}");
    assert!(dacl.contains(";;;SY)"), "{sddl}");
    // the owner (the test user) can read it back
    assert_eq!(admin::read_file(&d.0).unwrap().token, f.token);
}
