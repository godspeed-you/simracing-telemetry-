//! Session metadata of decoded native data, shared by the live source and
//! the raw importer.

use crate::abi::AbiProfile;
use crate::decode::{DECODER_VERSION, NativeIdentity};
use std::collections::BTreeMap;
use telemetry_core::SCHEMA_VERSION;
use telemetry_core::channel::ChannelDescriptor;
use telemetry_core::session::{
    Attributed, SessionId, SessionIdentity, SessionMeta, SourceFile, SourceInfo, SourceKind,
};

pub const SIMULATOR: &str = "Assetto Corsa EVO";
const ORIGIN: &str = "acevo.shm";

/// Notes every native session carries.
pub fn standard_notes(profile: &AbiProfile, unverified: bool) -> Vec<String> {
    let mut n = vec![
        "native AC EVO shared memory, decoded per the versioned ABI ledger (docs/ACEVO-ABI.md)".to_string(),
        "samples are polled observations with their capture time; producer updates between polls are not contained".to_string(),
        "no lap times, track position or setup advice are derived from this source (SPEC-005B)".to_string(),
    ];
    if profile.status == "provisional" {
        n.push(format!(
            "ledger {} is PROVISIONAL: every channel is unverified",
            profile.id
        ));
    } else if unverified {
        n.push(
            "game build outside the tested list of the ledger: every channel is unverified".into(),
        );
    }
    n
}

/// Metadata for one native session. Personal fields are never set.
#[allow(clippy::too_many_arguments)]
pub fn session_meta(
    id: SessionId,
    profile: &AbiProfile,
    identity: &NativeIdentity,
    unverified: bool,
    channels: Vec<ChannelDescriptor>,
    files: Vec<SourceFile>,
    duration_ns: i64,
    extra_notes: Vec<String>,
    source_metadata: BTreeMap<String, String>,
) -> SessionMeta {
    let attr = |v: &str| Attributed::non_empty(v, ORIGIN);
    let mut notes = standard_notes(profile, unverified);
    if identity.synthetic {
        notes.push("source is marked as SYNTHETIC test data".into());
    }
    notes.extend(extra_notes);
    SessionMeta {
        schema_version: SCHEMA_VERSION,
        id,
        source: SourceInfo {
            kind: if identity.synthetic {
                SourceKind::Synthetic
            } else {
                SourceKind::NativeRaw
            },
            files,
            parser: format!(
                "telemetry-acevo {} ({DECODER_VERSION})",
                env!("CARGO_PKG_VERSION")
            ),
            mapping_version: profile.id.to_string(),
            synthetic: identity.synthetic,
        },
        identity: SessionIdentity {
            simulator: attr(SIMULATOR),
            simulator_build: attr(&identity.build),
            car: attr(&identity.car),
            venue: attr(&identity.track),
            layout: attr(&identity.layout),
            ..SessionIdentity::default()
        },
        duration_ns,
        laps: Vec::new(),
        source_metadata,
        notes,
        channels,
    }
}
