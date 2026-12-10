//! Embeds the built dashboard (`web/dist`) into the server (ADR-0004 §5).
//!
//! Without `web/dist` a small fallback page is embedded so `cargo test`
//! works without Node. `SIMTEL_REQUIRE_WEB=1` (CI, packaging) makes a
//! missing or incomplete frontend build a hard error.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn mime(p: &Path) -> Option<&'static str> {
    Some(match p.extension()?.to_str()? {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "json" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        println!("cargo:rerun-if-changed={}", p.display());
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dist = manifest.join("../../web/dist");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("assets.rs");
    println!("cargo:rerun-if-env-changed=SIMTEL_REQUIRE_WEB");
    println!("cargo:rerun-if-changed={}", dist.display());
    let require = std::env::var("SIMTEL_REQUIRE_WEB").is_ok_and(|v| v == "1");

    let mut files = Vec::new();
    walk(&dist, &mut files);
    let has_index = files.iter().any(|f| f.ends_with("index.html"));
    let build_id = std::fs::read_to_string(dist.join("build-id.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if require && (!has_index || build_id.is_none()) {
        panic!(
            "SIMTEL_REQUIRE_WEB=1 but {} has no complete frontend build (index.html + build-id.txt); run `npm ci && npm run build` in web/",
            dist.display()
        );
    }
    let mut code = String::new();
    code.push_str("pub static ASSETS: &[(&str, &[u8], &str)] = &[\n");
    let mut count = 0;
    if has_index && build_id.is_some() {
        for f in &files {
            let Some(m) = mime(f) else { continue };
            let rel = f.strip_prefix(&dist).expect("inside dist");
            let url: String = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if !url
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/'))
            {
                panic!("unexpected asset name {url:?}");
            }
            writeln!(
                code,
                "    (\"/{url}\", include_bytes!({:?}), {m:?}),",
                f.display().to_string()
            )
            .expect("write");
            count += 1;
        }
    }
    code.push_str("];\n");
    writeln!(
        code,
        "pub const BUILD_ID: &str = {:?};\npub const HAS_WEB: bool = {};",
        build_id.clone().unwrap_or_else(|| "no-web".into()),
        count > 0
    )
    .expect("write");
    std::fs::write(&out, code).expect("write assets.rs");
}
