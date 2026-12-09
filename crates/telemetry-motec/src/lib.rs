//! MoTeC LD/LDX support: bounded reader, importer into the normalized
//! telemetry model, and a synthetic fixture writer.
//!
//! Format provenance and known ambiguities: `docs/formats/MOTEC-LD.md`.

pub mod import;
pub mod ld;
pub mod ldx;
pub mod synth;
pub mod writer;

pub use import::{IdentityOverrides, ImportOptions, InputFile, import_ld};
pub use ld::{LdError, LdFile, LdLimits};
pub use ldx::{LdxError, LdxFile, LdxLimits};
