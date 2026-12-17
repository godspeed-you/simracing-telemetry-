//! Source channel roles (`roles-1`).
//!
//! The canonical mapping table of `telemetry-core` is empty (no verified
//! mapping exists). The comparison engine therefore names the MoTeC export
//! channels it uses directly, with the source units it accepts. Every
//! semantic statement is inferred (docs/research/TELEMETRY-SEMANTICS.md)
//! and listed in [`Role::semantics`].

use serde::{Deserialize, Serialize};
use telemetry_core::session::SessionMeta;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Speed,
    YawRate,
    Fuel,
    Rpm,
    Gear,
    Brake,
    Throttle,
    Steer,
    GLat,
    GLon,
}

impl Role {
    pub const ALL: [Role; 10] = [
        Role::Speed,
        Role::YawRate,
        Role::Fuel,
        Role::Rpm,
        Role::Gear,
        Role::Brake,
        Role::Throttle,
        Role::Steer,
        Role::GLat,
        Role::GLon,
    ];

    /// Channel ID of the MoTeC export.
    pub fn channel_id(self) -> &'static str {
        match self {
            Role::Speed => "motec.SPEED",
            Role::YawRate => "motec.ROTY",
            Role::Fuel => "motec.FUEL",
            Role::Rpm => "motec.RPMS",
            Role::Gear => "motec.GEAR",
            Role::Brake => "motec.BRAKE",
            Role::Throttle => "motec.THROTTLE",
            Role::Steer => "motec.STEERANGLE",
            Role::GLat => "motec.G_LAT",
            Role::GLon => "motec.G_LON",
        }
    }

    /// Accepted source unit strings (verbatim). Anything else is refused,
    /// never guessed.
    pub fn units(self) -> &'static [&'static str] {
        match self {
            Role::Speed => &["m/s"],
            Role::YawRate => &["rad/s"],
            Role::Fuel => &["L", "l"],
            Role::Rpm => &["1/min", "rpm"],
            Role::Gear => &["no", ""],
            Role::Brake | Role::Throttle => &["%"],
            Role::Steer => &["deg"],
            Role::GLat | Role::GLon => &["m/s2", "g"],
        }
    }

    /// Short key used in reports and the API.
    pub fn key(self) -> &'static str {
        match self {
            Role::Speed => "speed",
            Role::YawRate => "yaw_rate",
            Role::Fuel => "fuel",
            Role::Rpm => "rpm",
            Role::Gear => "gear",
            Role::Brake => "brake",
            Role::Throttle => "throttle",
            Role::Steer => "steer",
            Role::GLat => "g_lat",
            Role::GLon => "g_lon",
        }
    }

    pub fn from_key(k: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == k)
    }

    /// Display unit of the values the engine uses for this role.
    pub fn unit(self) -> &'static str {
        match self {
            Role::Speed => "m/s",
            Role::YawRate => "rad/s",
            Role::Fuel => "L",
            Role::Rpm => "rpm",
            Role::Gear => "",
            Role::Brake | Role::Throttle => "%",
            Role::Steer => "deg (source)",
            Role::GLat | Role::GLon => "source unit (unverified)",
        }
    }

    /// Inferred semantics, as documented in TELEMETRY-SEMANTICS.
    pub fn semantics(self) -> &'static str {
        match self {
            Role::Speed => "ground speed magnitude (inferred; never negative)",
            Role::YawRate => "yaw rate, positive counter-clockwise (inferred)",
            Role::Fuel => "fuel in litres; upward jumps mark resets (inferred)",
            Role::Rpm => "engine speed",
            Role::Gear => "gear; -1 reverse, 0 neutral (inferred)",
            Role::Brake | Role::Throttle => "pedal position in percent",
            Role::Steer => "steering-wheel angle, positive left (inferred)",
            Role::GLat | Role::GLon => {
                "acceleration; export label m/s2, values consistent with g (inferred, unverified)"
            }
        }
    }
}

/// Where each role's channel is in a session, or why it is missing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleMap {
    pub found: Vec<(Role, u32)>,
    pub missing: Vec<(Role, String)>,
}

impl RoleMap {
    pub fn index(&self, r: Role) -> Option<usize> {
        self.found
            .iter()
            .find(|(x, _)| *x == r)
            .map(|(_, i)| *i as usize)
    }
}

/// Resolve the roles of a session by channel ID and source unit.
pub fn resolve(meta: &SessionMeta) -> RoleMap {
    let mut m = RoleMap::default();
    for r in Role::ALL {
        match meta.channels.iter().find(|c| c.id == r.channel_id()) {
            None => m.missing.push((r, "channel not in session".into())),
            Some(c) if !c.is_available() => m.missing.push((r, "channel unsupported".into())),
            Some(c) if c.sample_count == 0 => m.missing.push((r, "channel empty".into())),
            Some(c) if !r.units().contains(&c.source_unit.as_str()) => m.missing.push((
                r,
                format!("source unit {:?} not accepted for this role", c.source_unit),
            )),
            Some(c) => m.found.push((r, c.index)),
        }
    }
    m
}
