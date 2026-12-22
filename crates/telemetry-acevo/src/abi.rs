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
    /// What the validation statements of the fields rest on.
    pub evidence: &'static [&'static str],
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

use Confidence::{
    Contradicted, EmpiricallyCorroborated as Corroborated,
    IndependentlyCrossChecked as CrossChecked,
};
use RegionId::{Graphics as G, Physics as P, Static as S};
use Repr::{Bool8, Char, F32, I16, I32, U8, U64Pair};

/// Evidence base of ledger-1 (details: docs/evidence/SPEC-005A.md §3).
const CAP: &str = "owner's four captures of 2026-12 (AC EVO 0.10.2, BMW M4 GT3 Evo, Nuerburgring GP and Touristenfahrten, 100 Hz polling, 2,610 s in total)";
const HDR: &str = "layout hypothesis: community header dSyncro/acevo-shared-memory@9d54c2f (MIT), 4-byte packing; not validated";
const WHEELS: &str =
    "array order LF, RF, LR, RR (each element matches only its own MoTeC wheel channel)";
const RESPAWN: &str = "zero or ramping values while the update counter is stopped at a respawn; such observations are not decoded";

/// Fields of interface version 1.0.
static FIELDS_1_0: &[Field] = &[
    // ------------------------------------------------------------ physics
    Field::new("physics.packet_id", P, 0, I32, 1)
        .unit("count")
        .conv("advances by one per producer update; stops at respawns while other bytes still change")
        .cadence("333.3 updates per second in all four captures (3 or 4 per 10 ms observation)")
        .prov(CAP)
        .val("rate over 43 min of updating data; never decreased; changes without an advance occurred only in the two respawn intervals (594 of 258,000 observations)")
        .unc("whether it changes before, after or around a write is unknown: a stable counter is not proof of an atomic snapshot")
        .conf(Corroborated),
    Field::new("physics.throttle", P, 4, F32, 1)
        .unit("ratio 0..1")
        .prov(CAP)
        .val("MoTeC THROTTLE (integer percent): slope 1.005, RMS 1.1 percent, r 0.99967 on 71,464 samples; the alignment itself uses throttle minus brake, so this validates scale and shape, not the time offset")
        .conf(CrossChecked),
    Field::new("physics.brake", P, 8, F32, 1)
        .unit("ratio 0..1")
        .conv("pedal input, not pressure")
        .prov(CAP)
        .val("MoTeC BRAKE: slope 0.997, RMS 0.5 percent, r 0.99979 (same remark as throttle)")
        .conf(CrossChecked),
    Field::new("physics.fuel", P, 12, F32, 1)
        .unit("L")
        .sentinel(RESPAWN)
        .prov(CAP)
        .val("MoTeC FUEL: slope 1.00001, RMS 0.0008 L")
        .conf(CrossChecked),
    Field::new("physics.gear", P, 16, I32, 1)
        .unit("index")
        .conv("0 = reverse, 1 = neutral, 2.. = forward gears")
        .prov(CAP)
        .val("MoTeC GEAR = index - 1 for 23,288 of 23,822 samples (index 2..7 <-> 1..6 and index 0 <-> -1, 140 samples in reverse); nearly all others are shifts, where the index is 1 while MoTeC holds a gear; the rpm/speed ratio is constant per index 2..7 and decreases with the index")
        .unc("neutral (1) at standstill agrees with MoTeC 0 in few samples only; HUD check pending")
        .conf(CrossChecked),
    Field::new("physics.rpm", P, 20, I32, 1)
        .unit("1/min")
        .prov(CAP)
        .val("MoTeC RPMS: slope 1.0001, RMS 12, r 0.99993")
        .conf(CrossChecked),
    Field::new("physics.steer", P, 24, F32, 1)
        .unit("normalized steering input -1..1 (not an angle)")
        .conv("MoTeC STEERANGLE = -258.00 deg x value for this car (r -0.999998); the graphics degrees field is +336 x value")
        .prov(CAP)
        .val("linear to both angle-like quantities; the two factors differ, so neither is taken as the steering wheel angle")
        .unc("the factor is car (or controller) specific and is never applied")
        .conf(Corroborated),
    Field::new("physics.speed_kmh", P, 28, F32, 1)
        .unit("km/h")
        .conv("nonnegative magnitude")
        .prov(CAP)
        .val("MoTeC SPEED: slope 1.00000, RMS 0.006 m/s (p99 0.015 m/s) on 71,464 samples (speed not used for the alignment); equals the magnitude of the velocity vector (RMS 0.015 m/s); its time integral equals the path length of the contact points within 0.005 percent over 34 km")
        .conf(CrossChecked),
    Field::new("physics.velocity", P, 32, F32, 3)
        .unit("m/s")
        .conv("vector in the frame of the contact points; axis order unvalidated")
        .prov(CAP)
        .val("magnitude equals the speed field (RMS 0.015 m/s)")
        .conf(Corroborated),
    Field::new("physics.acc_lat", P, 44, F32, 1)
        .unit("g")
        .conv("same sign as MoTeC G_LAT; equals -(speed x heading rate) / g")
        .prov(CAP)
        .val("MoTeC G_LAT (20 Hz, values in g): slope 0.995, r 0.980; internal: speed x heading rate = -9.8 m/s2 per unit, r -0.99")
        .unc("which side is positive in road terms (left or right) is not established")
        .conf(CrossChecked),
    Field::new("physics.acc_vert", P, 48, F32, 1)
        .unit("g (hypothesis)")
        .conv("near zero on average while driving: gravity is not included")
        .prov(HDR)
        .val("no reference channel")
        .unc("unit and sign"),
    Field::new("physics.acc_lon", P, 52, F32, 1)
        .unit("g")
        .conv("positive when speed increases")
        .prov(CAP)
        .val("internal: d(speed)/dt = 9.73 m/s2 per unit, r 0.98 to 0.99 (GP and controls captures); MoTeC G_LON (20 Hz) agrees in sign, slope 0.77, r 0.83")
        .unc("the MoTeC channel is too coarse to confirm the scale")
        .conf(Corroborated),
    Field::new("physics.wheel_slip", P, 56, F32, 4).prov(HDR).val("no reference channel"),
    Field::new("physics.wheel_load", P, 72, F32, 4)
        .unit("N (hypothesis)")
        .prov(HDR)
        .val("sum at standstill about 13.9 kN, plausible for the car; no reference channel"),
    Field::new("physics.tyre_pressure", P, 88, F32, 4)
        .unit("psi")
        .conv(WHEELS)
        .sentinel(RESPAWN)
        .prov(CAP)
        .val("MoTeC TYRE_PRESS_*: r 1.0000, RMS 0.0002 to 0.0004 psi per wheel")
        .unc("gauge or absolute")
        .conf(CrossChecked),
    Field::new("physics.wheel_angular_speed", P, 104, F32, 4)
        .unit("rad/s")
        .conv(WHEELS)
        .prov(CAP)
        .val("MoTeC WHEEL_SPEED_* = value x rolling radius (0.336 m front, 0.344 m rear from speed), r 1.000 on the own wheel")
        .conf(Corroborated),
    Field::new("physics.tyre_air_temp", P, 152, F32, 4)
        .unit("degC")
        .conv(WHEELS)
        .sentinel(RESPAWN)
        .prov(CAP)
        .val("MoTeC TYRE_TAIR_* (tyre air temperature): r 1.0000, RMS 0.002 to 0.004 K per wheel")
        .unc("described elsewhere as core temperature; the MoTeC name is used")
        .conf(CrossChecked),
    Field::new("physics.camber", P, 168, F32, 4)
        .unit("rad (hypothesis)")
        .conv("left and right wheels have opposite signs")
        .prov(HDR)
        .val("no reference channel"),
    Field::new("physics.suspension_travel", P, 184, F32, 4)
        .unit("m")
        .conv(WHEELS)
        .prov(CAP)
        .val("MoTeC SUS_TRAVEL_* (mm) = 1000 x value: r 0.994 to 0.996, RMS 0.7 to 0.9 mm per wheel")
        .unc("zero reference: values are negative and positive around a static position")
        .conf(CrossChecked),
    Field::new("physics.tc_active", P, 204, F32, 1)
        .unit("0.0 or 1.0")
        .conv("traction control is intervening (described elsewhere as a setting)")
        .prov(CAP)
        .val("every MoTeC TC sample that is on (231 of 23,822 at 20 Hz) has this field on within 60 ms; the field shows further short pulses MoTeC does not sample")
        .unc("one car, one session")
        .conf(CrossChecked),
    Field::new("physics.heading", P, 208, F32, 1)
        .unit("rad, -pi..pi")
        .conv("its rate is -0.999 x MoTeC ROTY (r -0.996)")
        .prov(CAP)
        .val("MoTeC ROTY against the numerical derivative")
        .unc("zero direction; not used (positions and heading are SPEC-005B)")
        .conf(Corroborated),
    Field::new("physics.pitch", P, 212, F32, 1).unit("rad (hypothesis)").prov(HDR).val("no reference channel"),
    Field::new("physics.roll", P, 216, F32, 1).unit("rad (hypothesis)").prov(HDR).val("no reference channel"),
    Field::new("physics.abs_active", P, 252, F32, 1)
        .unit("0.0 or 1.0")
        .conv("ABS is intervening (described elsewhere as a setting)")
        .prov(CAP)
        .val("every MoTeC ABS sample that is on (74 of 23,822) has this field on within 60 ms; further short pulses as for TC")
        .unc("one car, one session")
        .conf(CrossChecked),
    Field::new("physics.ride_height", P, 268, F32, 2)
        .unit("mm")
        .conv("[0] = MoTeC AERO_HEIGHT0, [1] = MoTeC AERO_HEIGHT3; front/rear by description only")
        .prov(CAP)
        .val("slope 1.001 on both, r 0.9996 and 0.9997, RMS 0.3 mm")
        .unc("which element is front")
        .conf(Corroborated),
    Field::new("physics.clutch", P, 364, F32, 1)
        .unit("ratio 0..1")
        .conv("clutch engagement: 1 - MoTeC CLUTCH pedal (r -0.9997)")
        .prov(CAP)
        .val("MoTeC CLUTCH")
        .conf(Corroborated),
    Field::new("physics.tyre_contact_point", P, 420, F32, 12)
        .unit("m")
        .conv("four XYZ vectors, front pair then rear pair")
        .sentinel("near zero while respawning")
        .prov(CAP)
        .val("wheelbase 2.917 m and track 1.80 m from the vectors (the car's published wheelbase is 2,917 mm); path length equals the speed integral")
        .unc("world frame, axes, left/right; not used (SPEC-005B)")
        .conf(Corroborated),
    Field::new("physics.brake_bias", P, 564, F32, 1)
        .unit("ratio, front fraction")
        .sentinel(RESPAWN)
        .prov(CAP)
        .val("constant 0.57 while driving in all captures; MoTeC front brake torque fraction 0.5707 (p05 0.570, p95 0.573, 13,027 samples); the graphics electronics block holds the same 0.57")
        .unc("only one setting observed natively: the controlled change is pending; not decoded (the electronics block copy has no transients)")
        .conf(Corroborated),
    Field::new("physics.local_velocity", P, 568, F32, 3)
        .unit("m/s")
        .conv("[2] is the forward axis")
        .prov(CAP)
        .val("magnitude equals the speed field (RMS 0.015 m/s)")
        .conf(Corroborated),
    Field::new("physics.slip_ratio", P, 640, F32, 4)
        .unit("ratio")
        .conv(WHEELS)
        .prov(CAP)
        .val("MoTeC WHEEL_SR_*: r 0.994 to 0.9998 on the own wheel, RMS 0.004 to 0.010")
        .unc("definition")
        .conf(CrossChecked),
    Field::new("physics.slip_angle", P, 656, F32, 4).unit("rad (hypothesis)").prov(HDR).val("no reference channel"),
    Field::new("physics.flag_672", P, 672, I32, 1)
        .conv("described as traction control intervention flag")
        .sentinel("constant zero in all four captures")
        .prov(CAP)
        .val("zero for all 258,000 unique observations while MoTeC and physics.tc_active show interventions")
        .unc("unsupported in this build or another meaning: a zero here proves nothing")
        .conf(Contradicted),
    Field::new("physics.flag_676", P, 676, I32, 1)
        .conv("described as ABS intervention flag")
        .sentinel("constant zero in all four captures")
        .prov(CAP)
        .val("zero for all 258,000 unique observations while MoTeC and physics.abs_active show interventions")
        .unc("unsupported in this build or another meaning: a zero here proves nothing")
        .conf(Contradicted),
    Field::new("physics.water_temp", P, 712, F32, 1).unit("degC (hypothesis)").prov(HDR).val("50 to 88 while driving; no reference channel"),
    Field::new("physics.brake_force_share", P, 716, F32, 4)
        .unit("dimensionless, about pedal x axle share (not N.m)")
        .conv("described as brake torque; values 0..0.56 front, 0..0.42 rear")
        .prov(CAP)
        .val("proportional to the MoTeC wheel brake torques (r 0.997), about 4,300 N.m of total torque per unit of the sum")
        .unc("scale"),
    // ----------------------------------------------------------- graphics
    Field::new("graphics.packet_id", G, 0, I32, 1)
        .unit("count")
        .cadence("58.9 to 59.8 updates per second")
        .prov(CAP)
        .val("rate over 43 min; never decreased")
        .conf(Corroborated),
    Field::new("graphics.status", G, 4, I32, 1)
        .conv("2 while driving; 3 during the two respawn transitions (1.8 and 1.9 s), exactly the intervals missing in the MoTeC export")
        .prov(CAP)
        .val("2 in 153,000 of 153,300 observations")
        .unc("meaning of 0, 1 and 3 needs the lifecycle capture (pause, replay, menu); not used"),
    Field::new("graphics.focused_car_id", G, 8, U64Pair, 1).prov(HDR).val("not read").personal(),
    Field::new("graphics.player_car_id", G, 24, U64Pair, 1).prov(HDR).val("not read").personal(),
    Field::new("graphics.tc_active", G, 45, Bool8, 1)
        .conv("HUD-rate copy of physics.tc_active")
        .prov(CAP)
        .val("covers the same 231 MoTeC TC samples")
        .conf(CrossChecked),
    Field::new("graphics.abs_active", G, 46, Bool8, 1)
        .conv("HUD-rate copy of physics.abs_active")
        .prov(CAP)
        .val("covers the same 74 MoTeC ABS samples")
        .conf(CrossChecked),
    Field::new("graphics.gear_int", G, 68, I16, 1)
        .conv("same index as physics.gear, except during shifts")
        .prov(CAP)
        .val("equal in 98 percent of the observations")
        .conf(Corroborated),
    Field::new("graphics.steer_degrees", G, 156, I32, 1)
        .unit("deg (integer)")
        .conv("+336.3 x physics.steer (r 0.99996); MoTeC STEERANGLE = -0.768 x this value")
        .prov(CAP)
        .val("linear to the physics field and to MoTeC with another factor")
        .unc("which of the two angles is the steering wheel angle; not used"),
    Field::new("graphics.current_lap_time_ms", G, 188, I32, 1)
        .unit("ms")
        .conv("restarts at one fixed place per layout")
        .prov(CAP)
        .val("on the GP layout the capture time between two restarts equals the following last-lap value within 5 ms (5 laps)")
        .unc("on Touristenfahrten the timer runs the whole loop while the last-lap value is shorter: not an official lap time; SPEC-005B"),
    Field::new("graphics.predicted_lap_time_ms", G, 192, I32, 1).unit("ms").prov(HDR).val("not examined"),
    Field::new("graphics.npos", G, 1244, F32, 1).unit("ratio 0..1").conv("normalized lap position").prov(HDR).val("covers 0..1; not examined further"),
    Field::new("graphics.car_location", G, 1388, I32, 1)
        .conv("4 on track, 1 in the pit box, 2 and 3 around the pit lane (observed)")
        .prov(CAP)
        .val("changes with the pit flags")
        .unc("exact enumeration"),
    Field::new("graphics.electronics_tc_level", G, 1872, U8, 1)
        .conv("setting (hypothesis)")
        .prov(CAP)
        .val("constant during driving captures, many values in the capture where settings were changed")
        .unc("needs the setup calibration capture with notes"),
    Field::new("graphics.electronics_abs_level", G, 1874, U8, 1)
        .conv("setting (hypothesis)")
        .prov(CAP)
        .val("as for the TC level")
        .unc("needs the setup calibration capture with notes"),
    Field::new("graphics.electronics_brake_bias", G, 1880, F32, 1)
        .unit("ratio, front fraction")
        .prov(CAP)
        .val("0.57 in every one of 153,000 observations, equal to physics.brake_bias while driving and without its respawn transients; equals the MoTeC front brake torque fraction (0.5707)")
        .unc("controlled change pending")
        .conf(Corroborated),
    Field::new("graphics.last_lap_time_ms", G, 2396, I32, 1)
        .unit("ms")
        .prov(CAP)
        .val("GP: equals the time between timer restarts within 5 ms; Touristenfahrten: 444,345 and 403,089 while the timer ran 492.6 and 450.1 s")
        .unc("not an official lap time until checked against the HUD; SPEC-005B"),
    Field::new("graphics.best_lap_time_ms", G, 2400, I32, 1)
        .unit("ms")
        .prov(CAP)
        .val("0 on GP (no lap stayed valid), 403,089 after the valid Touristenfahrten lap")
        .unc("SPEC-005B"),
    Field::new("graphics.driver_name", G, 3020, Char, 33).prov(HDR).val("not read").personal(),
    Field::new("graphics.driver_surname", G, 3053, Char, 33).prov(HDR).val("not read").personal(),
    Field::new("graphics.car_model", G, 3086, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(CAP)
        .val("reads as the car the owner drove in all four captures")
        .conf(Corroborated),
    Field::new("graphics.is_in_pit_box", G, 3119, Bool8, 1).prov(CAP).val("1 at the start in the box and after each respawn"),
    Field::new("graphics.is_in_pit_lane", G, 3120, Bool8, 1).prov(CAP).val("1 until the pit exit and after each respawn"),
    Field::new("graphics.is_valid_lap", G, 3121, Bool8, 1).prov(CAP).val("set at each timer restart, cleared during most laps; not examined against the HUD"),
    Field::new("graphics.car_coordinates", G, 3124, F32, 180)
        .unit("m")
        .conv("60 XYZ vectors; the first is the driven car")
        .sentinel("jumps of 3,537 m and 2,431 m at the two respawns")
        .prov(CAP)
        .val("first vector lies 0.38 to 0.40 m (median) from the mean of the contact points; its path length equals the speed integral within 0.003 percent over 34 km; the other slots are zero in single-car sessions")
        .unc("axes, other vehicles, absolute accuracy; diagnostic only, not a validated position (SPEC-005B)"),
    Field::new("graphics.active_cars", G, 3852, U8, 1).prov(CAP).val("1 in all single-car captures").unc("needs the multi-car capture"),
    Field::new("graphics.car_ids", G, 3940, U64Pair, 60).prov(HDR).val("not read").personal(),
    // ------------------------------------------------------------- static
    Field::new("static.sm_version", S, 0, Char, 15)
        .conv("NUL-padded ASCII")
        .prov(CAP)
        .val("reads \"1.0\" in all four captures")
        .conf(Corroborated),
    Field::new("static.game_version", S, 15, Char, 15)
        .conv("NUL-padded ASCII")
        .prov(CAP)
        .val("reads \"0.10.2\", the build the owner had installed")
        .conf(Corroborated),
    Field::new("static.session_type", S, 32, I32, 1).conv("enumeration (hypothesis)").prov(HDR).val("not examined"),
    Field::new("static.session_name", S, 36, Char, 33).prov(HDR).val("not examined"),
    Field::new("static.track", S, 136, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(CAP)
        .val("reads as the circuit driven in all four captures")
        .conf(Corroborated),
    Field::new("static.track_configuration", S, 169, Char, 33)
        .conv("NUL-padded ASCII")
        .prov(CAP)
        .val("reads as the layout driven (two layouts)")
        .conf(Corroborated),
    Field::new("static.track_length_m", S, 204, F32, 1).unit("m (hypothesis)").prov(HDR).val("not examined"),
];

/// Interface version 1.0, validated on the owner's captures of game build
/// 0.10.2 (one car, two layouts, single-car sessions).
pub static ACEVO_1_0: AbiProfile = AbiProfile {
    id: "acevo-shm-1.0/ledger-1",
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
            observed_view: "4096 bytes in all four captures",
        },
        RegionAbi {
            id: RegionId::Graphics,
            name: "graphics",
            extent: 3124,
            counter: Some(0),
            observed_view: "8192 bytes in all four captures",
        },
        RegionAbi {
            id: RegionId::Static,
            name: "static",
            extent: 208,
            counter: None,
            observed_view: "4096 bytes in all four captures",
        },
    ],
    fields: FIELDS_1_0,
    evidence: &[
        "four raw captures by the owner with the published v0.0.3 recorder (format version 1, 100 Hz polling, no counter checks), AC EVO 0.10.2, BMW M4 GT3 Evo: Nuerburgring GP 30 s, 180 s and 900 s, Touristenfahrten 1,500 s; every frame checksum verified, no truncation, 258,000 unique physics and 153,000 unique graphics observations",
        "one MoTeC export of the Touristenfahrten run (66 channels at 20 to 200 Hz, 1,271 s), aligned to the capture on throttle and brake events only; speed was never used for the alignment. The export's clock is the simulation step count (3 ms per step): on that clock the offset is constant between respawns (three plateaus, spread at most 12 ms over 123, 20 and 86 windows, pedal RMS below 1 percent); 19.9 minutes compared, 3 s around each respawn excluded",
        "internal consistency of the captures: speed against the velocity vectors and against the path of the contact points, acceleration against the speed derivative and the heading rate, gear index against the rpm/speed ratio, counters against the capture clock",
        "not covered: other cars, multi-car sessions, pause/replay/menu states, controlled changes of brake bias, TC and ABS settings, reverse and neutral against the HUD, polling above 100 Hz",
    ],
    references: &[
        "https://github.com/dSyncro/acevo-shared-memory @ 9d54c2fea714e407e0bd3b8f8192a733b2df900f (MIT): C header used as a layout hypothesis; nothing copied. Its offsets hold for every field validated here; its descriptions of offsets 204, 252 (settings) and 672, 676 (intervention flags) do not match the captures",
        "https://github.com/albertowd/live-telemetry-evo @ 0dd9992cde4d599d8f914300957eb16955b05804 (develop; no license file): docs/SHARED_MEMORY.md read as a description only; nothing copied",
        "vendor guide named by the second reference (Steam guide 3707421508): not retrievable at the time of writing (HTTP 429); not used",
    ],
    status: "evidence",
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
