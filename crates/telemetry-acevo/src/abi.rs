//! Versioned per-field ABI ledger of the AC EVO shared-memory regions
//! (ADR-0012). This table is the only place in the code base that knows
//! offsets, widths and scalings; `docs/abi/` is generated from it.
//!
//! Every statement here is evidence with a confidence class, not a vendor
//! guarantee. Community descriptions are hypotheses (see `provenance`).

use serde::Serialize;

/// One of the three named regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionId {
    Physics,
    Graphics,
    Static,
}

impl RegionId {
    pub const ALL: [RegionId; 3] = [RegionId::Physics, RegionId::Graphics, RegionId::Static];

    pub fn as_str(self) -> &'static str {
        match self {
            RegionId::Physics => "physics",
            RegionId::Graphics => "graphics",
            RegionId::Static => "static",
        }
    }

    pub fn from_id(s: &str) -> Option<RegionId> {
        RegionId::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// Element representation. All multi-byte values are little-endian; the
/// layout corresponds to 4-byte structure packing (profile `packing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Repr {
    I32,
    U32,
    F32,
    I16,
    U8,
    /// One byte, 0 = false, anything else = true.
    Bool8,
    /// Fixed-size NUL-padded text; `count` is the byte length.
    Char,
    /// Two u64 (128-bit identifier).
    U64Pair,
}

impl Repr {
    pub fn width(self) -> usize {
        match self {
            Repr::I32 | Repr::U32 | Repr::F32 => 4,
            Repr::I16 => 2,
            Repr::U8 | Repr::Bool8 | Repr::Char => 1,
            Repr::U64Pair => 16,
        }
    }
}

/// Confidence classes of ADR-0012 §2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Documented,
    IndependentlyCrossChecked,
    EmpiricallyCorroborated,
    Candidate,
    Unsupported,
    Contradicted,
}

impl Confidence {
    /// May a channel be produced from a field of this class?
    pub fn decodable(self) -> bool {
        matches!(
            self,
            Confidence::Documented
                | Confidence::IndependentlyCrossChecked
                | Confidence::EmpiricallyCorroborated
        )
    }

    /// May the canonical mapping be called verified?
    pub fn verified(self) -> bool {
        matches!(
            self,
            Confidence::Documented | Confidence::IndependentlyCrossChecked
        )
    }
}

/// One ledger entry.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Field {
    /// Ledger key, `<region>.<name>`.
    pub key: &'static str,
    pub region: RegionId,
    pub offset: usize,
    pub repr: Repr,
    /// Number of elements (bytes for `Char`).
    pub count: usize,
    /// Unit and scaling of the stored value.
    pub unit: &'static str,
    /// Sign convention, array order, coordinate convention.
    pub convention: &'static str,
    /// Missing, sentinel and transient behaviour observed.
    pub sentinel: &'static str,
    /// Observed producer cadence.
    pub cadence: &'static str,
    /// Where the hypothesis came from.
    pub provenance: &'static str,
    /// How it was validated on the project's captures.
    pub validation: &'static str,
    /// What remains unknown.
    pub uncertainty: &'static str,
    pub confidence: Confidence,
    /// Personal or identifying data: never decoded, logged or served.
    pub personal: bool,
}

impl Field {
    const fn new(
        key: &'static str,
        region: RegionId,
        offset: usize,
        repr: Repr,
        count: usize,
    ) -> Field {
        Field {
            key,
            region,
            offset,
            repr,
            count,
            unit: "",
            convention: "",
            sentinel: "",
            cadence: "",
            provenance: "",
            validation: "",
            uncertainty: "",
            confidence: Confidence::Candidate,
            personal: false,
        }
    }
    const fn unit(mut self, v: &'static str) -> Field {
        self.unit = v;
        self
    }
    const fn conv(mut self, v: &'static str) -> Field {
        self.convention = v;
        self
    }
    const fn sentinel(mut self, v: &'static str) -> Field {
        self.sentinel = v;
        self
    }
    const fn cadence(mut self, v: &'static str) -> Field {
        self.cadence = v;
        self
    }
    const fn prov(mut self, v: &'static str) -> Field {
        self.provenance = v;
        self
    }
    const fn val(mut self, v: &'static str) -> Field {
        self.validation = v;
        self
    }
    const fn unc(mut self, v: &'static str) -> Field {
        self.uncertainty = v;
        self
    }
    const fn conf(mut self, v: Confidence) -> Field {
        self.confidence = v;
        self
    }
    const fn personal(mut self) -> Field {
        self.personal = true;
        self
    }

    /// Bytes covered by the field.
    pub fn len(&self) -> usize {
        self.repr.width() * self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn end(&self) -> usize {
        self.offset + self.len()
    }
}

/// Region-level facts.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct RegionAbi {
    pub id: RegionId,
    /// Mapping name suffix after the profile's prefix.
    pub name: &'static str,
    /// Bytes the decoder needs (end of the last decodable field); a
    /// shorter observation is not decoded. Not a claim about the native
    /// structure size.
    pub extent: usize,
    /// Offset of the 32-bit update counter, if the region has one.
    pub counter: Option<usize>,
    /// Observed mapping view size (page rounded; not the structure size).
    pub observed_view: &'static str,
}

/// A ledger: one interface version.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct AbiProfile {
    /// Ledger id, stored with every decoded session.
    pub id: &'static str,
    /// Interface version string of the static region this ledger covers.
    pub interface_version: &'static str,
    /// Game builds the ledger was validated on.
    pub tested_builds: &'static [&'static str],
    pub packing: &'static str,
    /// Mapping name prefix (`Local\acevo_pmf_`).
    pub mapping_prefix: &'static str,
    pub regions: [RegionAbi; 3],
    pub fields: &'static [Field],
    /// Third-party descriptions used as hypotheses (pinned revisions).
    pub references: &'static [&'static str],
    pub status: &'static str,
}

impl AbiProfile {
    pub fn field(&self, key: &str) -> Option<&'static Field> {
        self.fields.iter().find(|f| f.key == key)
    }

    pub fn region(&self, id: RegionId) -> &RegionAbi {
        &self.regions[id as usize]
    }

    pub fn mapping_name(&self, id: RegionId) -> String {
        format!("{}{}", self.mapping_prefix, self.region(id).name)
    }
}

use Confidence::{Contradicted, EmpiricallyCorroborated as Corroborated};
use RegionId::{Graphics as G, Physics as P, Static as S};
use Repr::{Bool8, Char, F32, I16, I32, U8, U64Pair};

const HDR: &str = "community header dSyncro/acevo-shared-memory@9d54c2f (MIT), offsets computed for 4-byte packing";
const OWNER: &str = "owner's preliminary analysis of the 2026-12 captures; community header dSyncro/acevo-shared-memory@9d54c2f (MIT)";
const PENDING: &str = "pending: not yet reproduced with this project's tools";
const WHEELS: &str = "array order FL, FR, RL, RR (hypothesis)";

/// Fields of interface version 1.0.
static FIELDS_1_0: &[Field] = &[
    // ------------------------------------------------------------ physics
    Field::new("physics.packet_id", P, 0, I32, 1)
        .unit("count")
        .conv("increments per producer update")
        .cadence("about 333 Hz (owner's preliminary analysis)")
        .prov(OWNER)
        .val(PENDING)
        .unc("whether it changes before, after or around a write is unknown: a stable counter is not proof of an atomic snapshot")
        .conf(Corroborated),
    Field::new("physics.throttle", P, 4, F32, 1)
        .unit("ratio 0..1")
        .prov(OWNER)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("physics.brake", P, 8, F32, 1)
        .unit("ratio 0..1")
        .conv("pedal input, not pressure")
        .prov(OWNER)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("physics.fuel", P, 12, F32, 1).unit("L (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.gear", P, 16, I32, 1)
        .unit("index")
        .conv("0 = reverse, 1 = neutral, 2.. = forward gears (hypothesis)")
        .prov(OWNER)
        .val(PENDING)
        .unc("reverse and neutral encodings need a controlled test")
        .conf(Corroborated),
    Field::new("physics.rpm", P, 20, I32, 1)
        .unit("1/min")
        .prov(OWNER)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("physics.steer", P, 24, F32, 1)
        .unit("normalized steering input (not an angle)")
        .conv("sign opposite to the MoTeC steering angle (owner: about -258 deg per unit for the BMW M4 GT3 Evo)")
        .prov(OWNER)
        .val(PENDING)
        .unc("the factor is car specific; never applied to other cars")
        .conf(Corroborated),
    Field::new("physics.speed_kmh", P, 28, F32, 1)
        .unit("km/h")
        .conv("nonnegative magnitude")
        .prov(OWNER)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("physics.velocity", P, 32, F32, 3)
        .unit("m/s (hypothesis)")
        .conv("vector; frame and axis order unvalidated")
        .prov(OWNER)
        .val(PENDING),
    Field::new("physics.acc_g", P, 44, F32, 3)
        .unit("g")
        .conv("[0] lateral, [1] vertical, [2] longitudinal; signs unvalidated")
        .prov(OWNER)
        .val(PENDING)
        .unc("gravity convention and axis signs")
        .conf(Corroborated),
    Field::new("physics.wheel_slip", P, 56, F32, 4).conv(WHEELS).prov(HDR).val(PENDING),
    Field::new("physics.wheel_load", P, 72, F32, 4)
        .unit("N (hypothesis)")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING),
    Field::new("physics.tyre_pressure", P, 88, F32, 4)
        .unit("psi")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING)
        .unc("gauge or absolute; wheel order")
        .conf(Corroborated),
    Field::new("physics.wheel_angular_speed", P, 104, F32, 4)
        .unit("rad/s (hypothesis)")
        .conv(WHEELS)
        .prov(HDR)
        .val(PENDING),
    Field::new("physics.tyre_core_temp", P, 152, F32, 4)
        .unit("degC (hypothesis)")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING),
    Field::new("physics.camber", P, 168, F32, 4).unit("rad (hypothesis)").conv(WHEELS).prov(HDR).val(PENDING),
    Field::new("physics.suspension_travel", P, 184, F32, 4)
        .unit("m")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING)
        .unc("zero reference and compression sign")
        .conf(Corroborated),
    Field::new("physics.tc_setting", P, 204, F32, 1)
        .conv("described as a setting, not an intervention")
        .prov(HDR)
        .val(PENDING),
    Field::new("physics.heading", P, 208, F32, 1)
        .unit("rad (hypothesis)")
        .prov(OWNER)
        .val(PENDING)
        .unc("zero direction and sign"),
    Field::new("physics.pitch", P, 212, F32, 1).unit("rad (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.roll", P, 216, F32, 1).unit("rad (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.abs_setting", P, 252, F32, 1)
        .conv("described as a setting, not an intervention")
        .prov(HDR)
        .val(PENDING),
    Field::new("physics.ride_height", P, 268, F32, 2).conv("front, rear (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.clutch", P, 364, F32, 1).unit("ratio 0..1 (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.tyre_contact_point", P, 420, F32, 12)
        .unit("m")
        .conv("four XYZ vectors, wheel order as above; world frame unvalidated")
        .prov(OWNER)
        .val(PENDING),
    Field::new("physics.brake_bias", P, 564, F32, 1)
        .unit("ratio, front fraction")
        .sentinel("transient zero or abnormal values near respawns (owner's preliminary analysis)")
        .prov(OWNER)
        .val(PENDING)
        .unc("needs a controlled change of the setting")
        .conf(Corroborated),
    Field::new("physics.local_velocity", P, 568, F32, 3).unit("m/s (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.slip_ratio", P, 640, F32, 4)
        .unit("ratio")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING)
        .unc("definition and sign"),
    Field::new("physics.slip_angle", P, 656, F32, 4)
        .unit("rad (hypothesis)")
        .conv(WHEELS)
        .prov(OWNER)
        .val(PENDING),
    Field::new("physics.tc_in_action", P, 672, I32, 1)
        .conv("described as 0/1 intervention flag")
        .sentinel("constant zero in the owner's captures while the MoTeC export shows interventions")
        .prov(OWNER)
        .val(PENDING)
        .unc("offset, support or semantics wrong: a zero here proves nothing")
        .conf(Contradicted),
    Field::new("physics.abs_in_action", P, 676, I32, 1)
        .conv("described as 0/1 intervention flag")
        .sentinel("constant zero in the owner's captures while the MoTeC export shows interventions")
        .prov(OWNER)
        .val(PENDING)
        .unc("offset, support or semantics wrong: a zero here proves nothing")
        .conf(Contradicted),
    Field::new("physics.water_temp", P, 712, F32, 1).unit("degC (hypothesis)").prov(HDR).val(PENDING),
    Field::new("physics.brake_torque", P, 716, F32, 4).unit("N.m (hypothesis)").conv(WHEELS).prov(HDR).val(PENDING),
    // ----------------------------------------------------------- graphics
    Field::new("graphics.packet_id", G, 0, I32, 1)
        .unit("count")
        .cadence("about 59-60 Hz (owner's preliminary analysis)")
        .prov(OWNER)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("graphics.status", G, 4, I32, 1)
        .conv("0 off, 1 replay, 2 live, 3 pause (hypothesis)")
        .prov(HDR)
        .val(PENDING)
        .unc("needs the lifecycle capture (pause, replay, menu)"),
    Field::new("graphics.focused_car_id", G, 8, U64Pair, 1).prov(HDR).val(PENDING).personal(),
    Field::new("graphics.player_car_id", G, 24, U64Pair, 1).prov(HDR).val(PENDING).personal(),
    Field::new("graphics.tc_active", G, 45, Bool8, 1)
        .conv("described as HUD-rate intervention flag")
        .prov(HDR)
        .val(PENDING)
        .unc("candidate location of the intervention indicator; unvalidated"),
    Field::new("graphics.abs_active", G, 46, Bool8, 1)
        .conv("described as HUD-rate intervention flag")
        .prov(HDR)
        .val(PENDING)
        .unc("candidate location of the intervention indicator; unvalidated"),
    Field::new("graphics.gear_int", G, 68, I16, 1).prov(HDR).val(PENDING),
    Field::new("graphics.steer_degrees", G, 156, I32, 1)
        .unit("deg (hypothesis)")
        .prov(HDR)
        .val(PENDING)
        .unc("candidate for a steering wheel angle; resolution 1 deg"),
    Field::new("graphics.current_lap_time_ms", G, 188, I32, 1)
        .unit("ms")
        .prov(OWNER)
        .val(PENDING)
        .unc("which event resets it; not an official lap time until checked against the HUD (SPEC-005B)"),
    Field::new("graphics.predicted_lap_time_ms", G, 192, I32, 1).unit("ms").prov(OWNER).val(PENDING),
    Field::new("graphics.npos", G, 1244, F32, 1)
        .unit("ratio 0..1 (hypothesis)")
        .conv("normalized lap position")
        .prov(HDR)
        .val(PENDING),
    Field::new("graphics.car_location", G, 1388, I32, 1).conv("enumeration (hypothesis)").prov(HDR).val(PENDING),
    Field::new("graphics.electronics_tc_level", G, 1872, U8, 1).conv("setting (hypothesis)").prov(HDR).val(PENDING),
    Field::new("graphics.electronics_abs_level", G, 1874, U8, 1).conv("setting (hypothesis)").prov(HDR).val(PENDING),
    Field::new("graphics.electronics_brake_bias", G, 1880, F32, 1).conv("setting (hypothesis)").prov(HDR).val(PENDING),
    Field::new("graphics.last_lap_time_ms", G, 2396, I32, 1)
        .unit("ms")
        .prov(OWNER)
        .val(PENDING)
        .unc("not an official lap time until checked against the HUD (SPEC-005B)"),
    Field::new("graphics.best_lap_time_ms", G, 2400, I32, 1).unit("ms").prov(OWNER).val(PENDING),
    Field::new("graphics.driver_name", G, 3020, Char, 33).prov(HDR).val(PENDING).personal(),
    Field::new("graphics.driver_surname", G, 3053, Char, 33).prov(HDR).val(PENDING).personal(),
    Field::new("graphics.car_model", G, 3086, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(HDR)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("graphics.is_in_pit_box", G, 3119, Bool8, 1).prov(OWNER).val(PENDING),
    Field::new("graphics.is_in_pit_lane", G, 3120, Bool8, 1).prov(OWNER).val(PENDING),
    Field::new("graphics.is_valid_lap", G, 3121, Bool8, 1).prov(OWNER).val(PENDING),
    Field::new("graphics.car_coordinates", G, 3124, F32, 180)
        .unit("m (hypothesis)")
        .conv("60 XYZ vectors; first entry matched the player's contact-point mean within about 0.4 m (owner's preliminary analysis)")
        .sentinel("jumps of kilometres at respawns")
        .prov(OWNER)
        .val(PENDING)
        .unc("axes, vehicle index, other vehicles; not a validated position (SPEC-005B)"),
    Field::new("graphics.active_cars", G, 3852, U8, 1).prov(HDR).val(PENDING),
    Field::new("graphics.car_ids", G, 3940, U64Pair, 60).prov(HDR).val(PENDING).personal(),
    // ------------------------------------------------------------- static
    Field::new("static.sm_version", S, 0, Char, 15)
        .conv("NUL-padded ASCII")
        .prov(OWNER)
        .val("the owner read \"1.0\" from the static region of the captures")
        .conf(Corroborated),
    Field::new("static.game_version", S, 15, Char, 15)
        .conv("NUL-padded ASCII")
        .prov(OWNER)
        .val("the owner read \"0.10.2\" from the static region of the captures")
        .conf(Corroborated),
    Field::new("static.session_type", S, 32, I32, 1).conv("enumeration (hypothesis)").prov(HDR).val(PENDING),
    Field::new("static.session_name", S, 36, Char, 33).prov(HDR).val(PENDING),
    Field::new("static.track", S, 136, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(HDR)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("static.track_configuration", S, 169, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(HDR)
        .val(PENDING)
        .conf(Corroborated),
    Field::new("static.track_length_m", S, 204, F32, 1).unit("m (hypothesis)").prov(HDR).val(PENDING),
];

/// Interface version 1.0.
///
/// `ledger-0` is **provisional**: offsets and classes restate the owner's
/// preliminary analysis and a community header and have not been
/// reproduced by this project yet. It must be replaced by an evidence
/// based `ledger-1` before any native candidate is handed out.
pub static ACEVO_1_0: AbiProfile = AbiProfile {
    id: "acevo-shm-1.0/ledger-0-provisional",
    interface_version: "1.0",
    tested_builds: &["0.10.2"],
    packing: "little-endian; 4-byte structure packing; captured mapping sizes are page rounded and are not structure sizes",
    mapping_prefix: "Local\\acevo_pmf_",
    regions: [
        RegionAbi {
            id: RegionId::Physics,
            name: "physics",
            extent: 680,
            counter: Some(0),
            observed_view: "4096 bytes (owner's v0.0.3 captures)",
        },
        RegionAbi {
            id: RegionId::Graphics,
            name: "graphics",
            extent: 3124,
            counter: Some(0),
            observed_view: "8192 bytes (owner's v0.0.3 captures)",
        },
        RegionAbi {
            id: RegionId::Static,
            name: "static",
            extent: 208,
            counter: None,
            observed_view: "4096 bytes (owner's v0.0.3 captures)",
        },
    ],
    fields: FIELDS_1_0,
    references: &[
        "https://github.com/dSyncro/acevo-shared-memory @ 9d54c2fea714e407e0bd3b8f8192a733b2df900f (MIT): C header used as a layout hypothesis; nothing copied",
        "https://github.com/albertowd/live-telemetry-evo @ 0dd9992cde4d599d8f914300957eb16955b05804 (develop; no license file): docs/SHARED_MEMORY.md read as a description only; nothing copied",
        "vendor guide named by the second reference (Steam guide 3707421508): not retrievable at the time of writing (HTTP 429); not used",
    ],
    status: "provisional",
};

/// All ledgers known to this build.
pub static PROFILES: &[&AbiProfile] = &[&ACEVO_1_0];

/// The ledger for an interface version string, if any.
pub fn profile_for(interface_version: &str) -> Option<&'static AbiProfile> {
    PROFILES
        .iter()
        .copied()
        .find(|p| p.interface_version == interface_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_is_well_formed() {
        for p in PROFILES {
            let mut keys = std::collections::BTreeSet::new();
            for f in p.fields {
                assert!(keys.insert(f.key), "duplicate key {}", f.key);
                assert!(f.key.starts_with(f.region.as_str()), "{}", f.key);
                assert!(f.count > 0 && !f.provenance.is_empty(), "{}", f.key);
                // alignment of 4-byte packing
                let align = f.repr.width().min(4);
                assert_eq!(f.offset % align, 0, "{} misaligned", f.key);
                if f.confidence.decodable() {
                    assert!(
                        f.end() <= p.region(f.region).extent,
                        "{} beyond the region extent",
                        f.key
                    );
                    assert!(!f.personal, "{} personal and decodable", f.key);
                }
            }
            // no two fields overlap
            for r in RegionId::ALL {
                let mut v: Vec<&Field> = p.fields.iter().filter(|f| f.region == r).collect();
                v.sort_by_key(|f| f.offset);
                for w in v.windows(2) {
                    assert!(
                        w[0].end() <= w[1].offset,
                        "{} overlaps {}",
                        w[0].key,
                        w[1].key
                    );
                }
            }
            for (i, r) in p.regions.iter().enumerate() {
                assert_eq!(r.id as usize, i);
            }
        }
        assert!(profile_for("1.0").is_some());
        assert!(profile_for("1.1").is_none());
        assert_eq!(
            ACEVO_1_0.mapping_name(RegionId::Physics),
            "Local\\acevo_pmf_physics"
        );
    }

    #[test]
    fn personal_fields_are_marked() {
        for k in [
            "graphics.driver_name",
            "graphics.driver_surname",
            "graphics.player_car_id",
            "graphics.focused_car_id",
            "graphics.car_ids",
        ] {
            assert!(ACEVO_1_0.field(k).unwrap().personal, "{k}");
        }
    }
}
