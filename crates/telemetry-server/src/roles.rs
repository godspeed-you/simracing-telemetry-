//! Channel resolution by canonical role (`aliases-1`, ADR-0014 §8).
//!
//! Layouts and stored profiles name channels by the ids of the MoTeC
//! export (`motec.SPEED`, ...). A source with other channel ids (the
//! native AC EVO source) is shown by the same widgets when a channel
//! carries the corresponding canonical id. Nothing is renamed: the
//! resolved channel keeps its own id, unit and quality flags, and a
//! requested id that resolves to nothing stays unavailable.

/// Version of [`ALIASES`]; reported in capabilities.
pub const ALIASES_VERSION: &str = "aliases-1";

/// `(requested id, canonical id)`.
pub const ALIASES: &[(&str, &str)] = &[
    ("motec.SPEED", "vehicle.speed"),
    ("motec.RPMS", "engine.rpm"),
    ("motec.GEAR", "gearbox.gear"),
    ("motec.THROTTLE", "input.throttle"),
    ("motec.BRAKE", "input.brake"),
    ("motec.STEERANGLE", "input.steering"),
    ("motec.G_LAT", "accel.lateral"),
    ("motec.G_LON", "accel.longitudinal"),
    ("motec.ROTY", "pose.yaw_rate"),
    ("motec.FUEL", "fuel.remaining"),
    ("motec.TYRE_PRESS_LF", "wheel.fl.pressure"),
    ("motec.TYRE_PRESS_RF", "wheel.fr.pressure"),
    ("motec.TYRE_PRESS_LR", "wheel.rl.pressure"),
    ("motec.TYRE_PRESS_RR", "wheel.rr.pressure"),
    ("motec.SUS_TRAVEL_LF", "wheel.fl.travel"),
    ("motec.SUS_TRAVEL_RF", "wheel.fr.travel"),
    ("motec.SUS_TRAVEL_LR", "wheel.rl.travel"),
    ("motec.SUS_TRAVEL_RR", "wheel.rr.travel"),
    ("motec.TC", "assist.tc_active"),
    ("motec.ABS", "assist.abs_active"),
    ("motec.WHEEL_SR_LF", "wheel.fl.slip_ratio"),
    ("motec.WHEEL_SR_RF", "wheel.fr.slip_ratio"),
    ("motec.WHEEL_SR_LR", "wheel.rl.slip_ratio"),
    ("motec.WHEEL_SR_RR", "wheel.rr.slip_ratio"),
];

/// The canonical id a requested id stands for: itself if it is one of the
/// alias targets' namespace (no `motec.`/`acevo.` source prefix), or the
/// alias of a known export id.
pub fn canonical_for(requested: &str) -> Option<&str> {
    if let Some((_, c)) = ALIASES.iter().find(|(id, _)| *id == requested) {
        return Some(c);
    }
    let source_id = requested.starts_with("motec.") || requested.starts_with("acevo.");
    (!source_id && requested.contains('.')).then_some(requested)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_point_at_the_canonical_catalog() {
        let cat = telemetry_core::canonical::catalog();
        let mut seen = std::collections::BTreeSet::new();
        for (id, c) in ALIASES {
            assert!(seen.insert(id), "duplicate alias {id}");
            assert!(cat.iter().any(|x| x.id == *c), "{c} is not a canonical id");
        }
        assert_eq!(canonical_for("motec.SPEED"), Some("vehicle.speed"));
        assert_eq!(canonical_for("vehicle.speed"), Some("vehicle.speed"));
        assert_eq!(canonical_for("motec.UNKNOWN"), None);
        assert_eq!(canonical_for("acevo.speed"), None);
        assert_eq!(canonical_for("nodots"), None);
    }
}
