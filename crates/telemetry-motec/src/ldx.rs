//! Optional `.ldx` sidecar (XML) parsing.
//!
//! The LDX schema is not publicly specified and differs between producers.
//! This parser therefore does not assume a schema: it preserves every
//! `Id`/`Value` detail pair and every marker-like element verbatim, and
//! derives lap boundaries only through [`derive_laps`], which labels every
//! resulting lap as uncertain.
//!
//! Hardening: size limit, element/depth limits, DTDs rejected (no entity
//! expansion), malformed XML is an error, never a partial guess.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::BTreeMap;
use std::fmt;
use telemetry_core::session::{Lap, LapCertainty, Tristate};

#[derive(Clone, Copy, Debug)]
pub struct LdxLimits {
    pub max_bytes: usize,
    pub max_elements: usize,
    pub max_depth: usize,
    pub max_markers: usize,
}

impl Default for LdxLimits {
    fn default() -> Self {
        LdxLimits {
            max_bytes: 16 << 20,
            max_elements: 200_000,
            max_depth: 64,
            max_markers: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LdxError {
    TooLarge { len: usize, max: usize },
    NotUtf8,
    DtdNotAllowed,
    TooManyElements,
    TooDeep,
    TooManyMarkers,
    Xml(String),
    NotLdx { root: String },
}

impl fmt::Display for LdxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LdxError::TooLarge { len, max } => write!(f, "LDX too large ({len} > {max} bytes)"),
            LdxError::NotUtf8 => f.write_str("LDX is not valid UTF-8"),
            LdxError::DtdNotAllowed => f.write_str("LDX contains a DTD; rejected"),
            LdxError::TooManyElements => f.write_str("LDX element limit exceeded"),
            LdxError::TooDeep => f.write_str("LDX nesting limit exceeded"),
            LdxError::TooManyMarkers => f.write_str("LDX marker limit exceeded"),
            LdxError::Xml(e) => write!(f, "LDX XML error: {e}"),
            LdxError::NotLdx { root } => write!(f, "root element {root:?} is not LDXFile"),
        }
    }
}

impl std::error::Error for LdxError {}

/// A marker-like element (`Marker`, `MarkerPair`, ...) with all attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdxMarker {
    pub element: String,
    /// Element path from root, e.g. `LDXFile/Layers/Layer/MarkerBlock/MarkerGroup`.
    pub parent_path: String,
    /// Attribute `Name` of the enclosing `MarkerGroup`, if any.
    pub group: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

impl LdxMarker {
    pub fn time_raw(&self) -> Option<f64> {
        self.attributes.get("Time")?.trim().parse::<f64>().ok()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LdxFile {
    pub root_attributes: BTreeMap<String, String>,
    /// `Id` -> `Value` (+ ` [Unit]` when a unit attribute is present).
    pub details: BTreeMap<String, String>,
    pub markers: Vec<LdxMarker>,
    pub element_count: usize,
}

fn attrs(e: &BytesStart<'_>) -> Result<BTreeMap<String, String>, LdxError> {
    let mut m = BTreeMap::new();
    for a in e.attributes() {
        let a = a.map_err(|e| LdxError::Xml(e.to_string()))?;
        let k = a.key.as_ref().to_string();
        let v = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| LdxError::Xml(e.to_string()))?
            .into_owned();
        m.insert(k, v);
    }
    Ok(m)
}

impl LdxFile {
    pub fn parse(bytes: &[u8], limits: &LdxLimits) -> Result<LdxFile, LdxError> {
        if bytes.len() > limits.max_bytes {
            return Err(LdxError::TooLarge {
                len: bytes.len(),
                max: limits.max_bytes,
            });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| LdxError::NotUtf8)?;
        let mut r = Reader::from_str(text);
        r.config_mut().check_end_names = true;
        let mut out = LdxFile::default();
        let mut stack: Vec<(String, Option<String>)> = Vec::new();
        let mut root_seen = false;
        loop {
            let ev = r.read_event().map_err(|e| LdxError::Xml(e.to_string()))?;
            let (e, is_empty) = match &ev {
                Event::Start(e) => (e, false),
                Event::Empty(e) => (e, true),
                Event::End(_) => {
                    stack.pop();
                    continue;
                }
                Event::DocType(_) => return Err(LdxError::DtdNotAllowed),
                Event::Eof => break,
                _ => continue,
            };
            out.element_count += 1;
            if out.element_count > limits.max_elements {
                return Err(LdxError::TooManyElements);
            }
            let name = e.name().as_ref().to_string();
            let a = attrs(e)?;
            if !root_seen {
                root_seen = true;
                if name != "LDXFile" {
                    return Err(LdxError::NotLdx { root: name });
                }
                out.root_attributes = a.clone();
            }
            if let (Some(id), Some(v)) = (a.get("Id"), a.get("Value")) {
                let val = match a.get("Unit") {
                    Some(u) if !u.is_empty() => format!("{v} [{u}]"),
                    _ => v.clone(),
                };
                out.details.insert(id.clone(), val);
            }
            if name.contains("Marker") && a.contains_key("Time") {
                if out.markers.len() >= limits.max_markers {
                    return Err(LdxError::TooManyMarkers);
                }
                let group = stack
                    .iter()
                    .rev()
                    .find(|(n, _)| n == "MarkerGroup")
                    .and_then(|(_, g)| g.clone());
                out.markers.push(LdxMarker {
                    element: name.clone(),
                    parent_path: stack
                        .iter()
                        .map(|(n, _)| n.as_str())
                        .collect::<Vec<_>>()
                        .join("/"),
                    group,
                    attributes: a.clone(),
                });
            }
            if !is_empty {
                if stack.len() >= limits.max_depth {
                    return Err(LdxError::TooDeep);
                }
                stack.push((name, a.get("Name").cloned()));
            }
        }
        if !root_seen {
            return Err(LdxError::NotLdx {
                root: String::new(),
            });
        }
        if !stack.is_empty() {
            return Err(LdxError::Xml("unexpected end of document".into()));
        }
        Ok(out)
    }
}

/// Outcome of lap derivation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LapDerivation {
    pub laps: Vec<Lap>,
    pub notes: Vec<String>,
}

/// Candidate units for LDX marker `Time` attributes (ns per unit).
const TIME_UNIT_HYPOTHESES: [(&str, f64); 2] = [("seconds", 1e9), ("microseconds", 1e3)];

/// Derive lap segments from LDX markers.
///
/// The marker time unit is not specified anywhere authoritative. A unit
/// hypothesis is accepted only if it is the *only* one under which all
/// marker times fall within the recording (`0..=duration`). Laps are the
/// segments between consecutive boundaries, including the leading and
/// trailing partial segments, and are all labelled
/// [`LapCertainty::Uncertain`] with the reasons. `valid` and `complete`
/// stay unknown; the first and last segments are marked incomplete
/// (`complete = No`) because they are bounded by the recording, not markers.
pub fn derive_laps(ldx: &LdxFile, duration_ns: i64) -> LapDerivation {
    let mut notes = Vec::new();
    let mut times: Vec<f64> = Vec::new();
    for m in &ldx.markers {
        match m.time_raw() {
            Some(t) if t.is_finite() => times.push(t),
            _ => notes.push(format!(
                "marker {} has unparseable Time {:?}; ignored",
                m.element,
                m.attributes.get("Time")
            )),
        }
    }
    if times.is_empty() {
        notes.push("no LDX markers with Time; no lap boundaries derived".into());
        return LapDerivation {
            laps: Vec::new(),
            notes,
        };
    }
    times.sort_by(f64::total_cmp);
    times.dedup();
    let tolerance_ns = 1e9_f64;
    let fits: Vec<(&str, f64)> = TIME_UNIT_HYPOTHESES
        .iter()
        .copied()
        .filter(|(_, k)| {
            times
                .iter()
                .all(|t| *t * k >= 0.0 && *t * k <= duration_ns as f64 + tolerance_ns)
        })
        .collect();
    let (unit, k) = match fits.as_slice() {
        [one] => *one,
        [] => {
            notes.push(format!(
                "LDX marker times fit no unit hypothesis within recording duration {:.3} s; no laps derived",
                duration_ns as f64 / 1e9
            ));
            return LapDerivation {
                laps: Vec::new(),
                notes,
            };
        }
        _ => {
            notes.push(
                "LDX marker time unit ambiguous (several hypotheses fit); no laps derived".into(),
            );
            return LapDerivation {
                laps: Vec::new(),
                notes,
            };
        }
    };
    notes.push(format!(
        "LDX marker time unit inferred as {unit} by range check (unverified)"
    ));
    let mut bounds: Vec<i64> = vec![0];
    for t in &times {
        let ns = (*t * k).round() as i64;
        let ns = ns.clamp(0, duration_ns);
        if ns > *bounds.last().unwrap_or(&0) {
            bounds.push(ns);
        }
    }
    if duration_ns > *bounds.last().unwrap_or(&0) {
        bounds.push(duration_ns);
    }
    let n = bounds.len().saturating_sub(1);
    let laps = bounds
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let edge = i == 0 || i + 1 == n;
            let mut reasons = vec![
                "boundaries from LDX markers whose semantics are unverified for this source"
                    .to_string(),
                format!("marker time unit inferred as {unit}"),
            ];
            if edge {
                reasons.push("segment bounded by start/end of recording".into());
            }
            Lap {
                index: i as u32,
                start_ns: w[0],
                end_ns: w[1],
                boundary_source: "ldx.marker".into(),
                certainty: LapCertainty::Uncertain { reasons },
                valid: Tristate::Unknown,
                complete: if edge {
                    Tristate::No
                } else {
                    Tristate::Unknown
                },
            }
        })
        .collect();
    LapDerivation { laps, notes }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0"?>
<LDXFile Locale="C" DefaultLocale="C" Version="1.6">
 <Layers>
  <Layer>
   <MarkerBlock>
    <MarkerGroup Name="Beacons" Index="3">
     <Marker Version="100" ClassName="BCN" Name="Manual.1" Flags="77" Time="60000000.000"/>
     <Marker Version="100" ClassName="BCN" Name="Manual.2" Flags="77" Time="125000000.000"/>
    </MarkerGroup>
   </MarkerBlock>
  </Layer>
  <Details>
   <String Id="Total Laps" Value="2"/>
   <Numeric Id="Fuel" Value="12.5" Unit="l"/>
  </Details>
 </Layers>
</LDXFile>"#;

    #[test]
    fn parses_details_and_markers() {
        let l = LdxFile::parse(SAMPLE.as_bytes(), &LdxLimits::default()).unwrap();
        assert_eq!(l.details["Total Laps"], "2");
        assert_eq!(l.details["Fuel"], "12.5 [l]");
        assert_eq!(l.markers.len(), 2);
        assert_eq!(l.markers[0].group.as_deref(), Some("Beacons"));
        assert_eq!(l.root_attributes["Version"], "1.6");
    }

    #[test]
    fn laps_are_uncertain_and_unit_inferred() {
        let l = LdxFile::parse(SAMPLE.as_bytes(), &LdxLimits::default()).unwrap();
        let d = derive_laps(&l, 180_000_000_000);
        assert_eq!(d.laps.len(), 3);
        assert_eq!(d.laps[0].end_ns, 60_000_000_000);
        assert_eq!(d.laps[1].duration_ns(), 65_000_000_000);
        assert_eq!(d.laps[2].end_ns, 180_000_000_000);
        assert!(d.laps.iter().all(|l| !l.is_pb_candidate()));
        assert_eq!(d.laps[0].complete, Tristate::No);
        assert_eq!(d.laps[1].complete, Tristate::Unknown);
        assert!(d.notes.iter().any(|n| n.contains("microseconds")));
    }

    #[test]
    fn ambiguous_or_misfit_units_yield_no_laps() {
        let xml = r#"<LDXFile><M><Marker Time="1"/></M></LDXFile>"#;
        let l = LdxFile::parse(xml.as_bytes(), &LdxLimits::default()).unwrap();
        // 1 s and 1 us both inside a 10 s recording -> ambiguous.
        assert!(derive_laps(&l, 10_000_000_000).laps.is_empty());
        let xml = r#"<LDXFile><Marker Time="1e15"/></LDXFile>"#;
        let l = LdxFile::parse(xml.as_bytes(), &LdxLimits::default()).unwrap();
        let d = derive_laps(&l, 10_000_000_000);
        assert!(d.laps.is_empty());
        assert!(d.notes[0].contains("fit no unit"));
    }

    #[test]
    fn hostile_inputs_rejected() {
        let lim = LdxLimits::default();
        let dtd = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY a "aaaa">]><LDXFile>&a;</LDXFile>"#;
        assert_eq!(
            LdxFile::parse(dtd.as_bytes(), &lim),
            Err(LdxError::DtdNotAllowed)
        );
        assert!(matches!(
            LdxFile::parse(b"<LDXFile><a></b></LDXFile>", &lim),
            Err(LdxError::Xml(_))
        ));
        assert!(matches!(
            LdxFile::parse(b"<LDXFile><a>", &lim),
            Err(LdxError::Xml(_))
        ));
        assert!(matches!(
            LdxFile::parse(b"<Other/>", &lim),
            Err(LdxError::NotLdx { .. })
        ));
        assert_eq!(LdxFile::parse(b"\xff\xfe", &lim), Err(LdxError::NotUtf8));
        let deep = format!(
            "<LDXFile>{}{}</LDXFile>",
            "<a>".repeat(100),
            "</a>".repeat(100)
        );
        assert_eq!(
            LdxFile::parse(deep.as_bytes(), &lim),
            Err(LdxError::TooDeep)
        );
        let small = LdxLimits {
            max_bytes: 4,
            ..lim
        };
        assert!(matches!(
            LdxFile::parse(b"<LDXFile/>", &small),
            Err(LdxError::TooLarge { .. })
        ));
    }
}
