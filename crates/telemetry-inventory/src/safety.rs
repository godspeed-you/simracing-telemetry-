//! Entry-path validation for untrusted archives.

use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "rejection", content = "detail", rename_all = "snake_case")]
pub enum PathRejection {
    Empty,
    NulByte,
    ControlCharacter,
    Absolute,
    DrivePrefix,
    ParentTraversal,
    ReservedName(String),
    TooLong,
    TooDeep,
}

impl fmt::Display for PathRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathRejection::Empty => f.write_str("empty path"),
            PathRejection::NulByte => f.write_str("NUL byte in path"),
            PathRejection::ControlCharacter => f.write_str("control character in path"),
            PathRejection::Absolute => f.write_str("absolute path"),
            PathRejection::DrivePrefix => f.write_str("drive or UNC prefix"),
            PathRejection::ParentTraversal => f.write_str("parent directory traversal (..)"),
            PathRejection::ReservedName(n) => write!(f, "reserved device name {n:?}"),
            PathRejection::TooLong => f.write_str("path too long"),
            PathRejection::TooDeep => f.write_str("path nesting too deep"),
        }
    }
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate an archive entry name and return its normalized relative
/// components (joined with `/`). Both `/` and `\` are separators; `.`
/// components are dropped. Anything that could escape the destination or
/// address a device is rejected — on every platform, so an archive that is
/// unsafe on Windows is also reported as unsafe on Linux.
pub fn sanitize_entry_path(name: &str) -> Result<String, PathRejection> {
    if name.is_empty() {
        return Err(PathRejection::Empty);
    }
    if name.len() > 1024 {
        return Err(PathRejection::TooLong);
    }
    if name.contains('\0') {
        return Err(PathRejection::NulByte);
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(PathRejection::ControlCharacter);
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Err(PathRejection::Absolute);
    }
    let b = name.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return Err(PathRejection::DrivePrefix);
    }
    let mut parts = Vec::new();
    for comp in name.split(['/', '\\']) {
        match comp {
            "" | "." => continue,
            ".." => return Err(PathRejection::ParentTraversal),
            c => {
                if c.contains(':') {
                    return Err(PathRejection::DrivePrefix);
                }
                let stem = c
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end()
                    .to_ascii_uppercase();
                if RESERVED.contains(&stem.as_str()) {
                    return Err(PathRejection::ReservedName(c.to_string()));
                }
                parts.push(c);
            }
        }
    }
    if parts.is_empty() {
        return Err(PathRejection::Empty);
    }
    if parts.len() > 32 {
        return Err(PathRejection::TooDeep);
    }
    Ok(parts.join("/"))
}

/// Destination path for a sanitized relative path.
pub fn dest_path(root: &std::path::Path, sanitized: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for c in sanitized.split('/') {
        p.push(c);
    }
    p
}

/// Windows attribute bit: reparse point (symlink/junction).
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
/// p7zip convention: high 16 bits carry a Unix mode when this bit is set.
pub const FILE_ATTRIBUTE_UNIX_EXTENSION: u32 = 0x8000;

/// Whether 7z entry attributes describe a symbolic link or reparse point.
pub fn attributes_are_link(has_attributes: bool, attrs: u32) -> bool {
    if !has_attributes {
        return false;
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return true;
    }
    if attrs & FILE_ATTRIBUTE_UNIX_EXTENSION != 0 {
        let mode = attrs >> 16;
        return mode & 0o170000 == 0o120000;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_paths() {
        assert_eq!(
            sanitize_entry_path("MoTec/BMW M4/Track/a.ld").unwrap(),
            "MoTec/BMW M4/Track/a.ld"
        );
        assert_eq!(sanitize_entry_path("a\\b\\.\\c.ldx").unwrap(), "a/b/c.ldx");
        assert_eq!(sanitize_entry_path("./x//y").unwrap(), "x/y");
        assert_eq!(
            sanitize_entry_path("Nürburgring/ü.ld").unwrap(),
            "Nürburgring/ü.ld"
        );
        assert_eq!(sanitize_entry_path("console.ld").unwrap(), "console.ld");
    }

    #[test]
    fn rejects_hostile_paths() {
        use PathRejection::*;
        let cases: &[(&str, PathRejection)] = &[
            ("", Empty),
            ("./", Empty),
            ("../etc/passwd", ParentTraversal),
            ("a/../../b", ParentTraversal),
            ("a\\..\\b", ParentTraversal),
            ("/etc/passwd", Absolute),
            ("\\\\server\\share\\x", Absolute),
            ("C:\\Windows\\x", DrivePrefix),
            ("c:x", DrivePrefix),
            ("a/b:stream", DrivePrefix),
            ("a/CON", ReservedName("CON".into())),
            ("nul.txt", ReservedName("nul.txt".into())),
            ("a\0b", NulByte),
            ("a\nb", ControlCharacter),
        ];
        for (p, e) in cases {
            assert_eq!(sanitize_entry_path(p).as_ref(), Err(e), "{p:?}");
        }
        assert_eq!(sanitize_entry_path(&"a/".repeat(40)), Err(TooDeep));
        assert_eq!(sanitize_entry_path(&"a".repeat(2000)), Err(TooLong));
    }

    #[test]
    fn link_attributes() {
        assert!(attributes_are_link(true, FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(attributes_are_link(
            true,
            FILE_ATTRIBUTE_UNIX_EXTENSION | (0o120777 << 16)
        ));
        assert!(!attributes_are_link(
            true,
            FILE_ATTRIBUTE_UNIX_EXTENSION | (0o100644 << 16)
        ));
        assert!(!attributes_are_link(false, 0xffff_ffff));
        assert!(!attributes_are_link(true, 0x20));
    }
}
