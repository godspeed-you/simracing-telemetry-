//! Read-only memory region contract.

use serde::{Deserialize, Serialize};
use std::io;
use std::sync::{Arc, Mutex};

/// Location of a little-endian integer packet counter inside a region.
/// Whether a region has such a counter, and its semantics, must come from a
/// verified ABI; it is never assumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterSpec {
    pub offset: usize,
    /// 4 (i32) or 8 (i64) bytes.
    pub width: u8,
}

impl CounterSpec {
    pub fn read(&self, buf: &[u8]) -> Option<i64> {
        let b = buf.get(self.offset..self.offset.checked_add(usize::from(self.width))?)?;
        match self.width {
            4 => Some(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
            8 => Some(i64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ])),
            _ => None,
        }
    }
}

/// Caller-supplied region description (from a config file).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionSpec {
    /// Short identifier used in recordings, e.g. `physics`.
    pub id: String,
    /// OS object name of the mapping (Windows), e.g. as reported by a
    /// verified ABI document. Not validated against any game.
    pub mapping_name: String,
    #[serde(default)]
    pub counter: Option<CounterSpec>,
    /// Upper bound on bytes copied per snapshot (defensive limit).
    #[serde(default = "default_max_bytes")]
    pub max_bytes: usize,
}

fn default_max_bytes() -> usize {
    1 << 20
}

/// Recorder configuration file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderConfig {
    /// Free-text label of the ABI/schema the owner believes is in use.
    /// Stored verbatim; e.g. `unverified`.
    pub schema_label: String,
    /// Game build as observed by the owner, if known.
    #[serde(default)]
    pub game_build: Option<String>,
    pub regions: Vec<RegionSpec>,
}

impl RecorderConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.regions.is_empty() {
            return Err("no regions configured".into());
        }
        if self.regions.len() > 16 {
            return Err("at most 16 regions".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for r in &self.regions {
            if r.id.is_empty() || !ids.insert(&r.id) {
                return Err(format!("empty or duplicate region id {:?}", r.id));
            }
            if r.mapping_name.is_empty() || r.mapping_name.len() > 256 {
                return Err(format!("region {}: invalid mapping name", r.id));
            }
            if r.max_bytes == 0 || r.max_bytes > 64 << 20 {
                return Err(format!("region {}: max_bytes out of range", r.id));
            }
            if let Some(c) = r.counter
                && (!matches!(c.width, 4 | 8) || c.offset + usize::from(c.width) > r.max_bytes)
            {
                return Err(format!("region {}: invalid counter spec", r.id));
            }
        }
        Ok(())
    }
}

/// A readable, read-only memory region.
pub trait RegionSource: Send {
    /// Region size in bytes as observed (not assumed).
    fn size(&self) -> usize;
    /// Copy `buf.len()` bytes from the start of the region.
    fn copy_into(&self, buf: &mut [u8]) -> io::Result<()>;
    /// Read the counter directly from the live region.
    fn read_counter(&self, spec: &CounterSpec) -> Option<i64>;
}

/// In-memory region for synthetic tests and Linux development.
#[derive(Clone, Debug)]
pub struct MemRegion {
    data: Arc<Mutex<Vec<u8>>>,
}

impl MemRegion {
    pub fn new(size: usize) -> Self {
        MemRegion {
            data: Arc::new(Mutex::new(vec![0; size])),
        }
    }

    /// Mutate the region (simulates the producer).
    pub fn write(&self, f: impl FnOnce(&mut [u8])) {
        if let Ok(mut d) = self.data.lock() {
            f(&mut d);
        }
    }
}

impl RegionSource for MemRegion {
    fn size(&self) -> usize {
        self.data.lock().map(|d| d.len()).unwrap_or(0)
    }

    fn copy_into(&self, buf: &mut [u8]) -> io::Result<()> {
        let d = self
            .data
            .lock()
            .map_err(|_| io::Error::other("region lock poisoned"))?;
        let src = d.get(..buf.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "region smaller than buffer")
        })?;
        buf.copy_from_slice(src);
        Ok(())
    }

    fn read_counter(&self, spec: &CounterSpec) -> Option<i64> {
        self.data.lock().ok().and_then(|d| spec.read(&d))
    }
}

/// Consistency of one snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Consistency {
    /// No counter configured: consistency cannot be judged.
    Unchecked = 0,
    /// Counter identical before, inside and after the copy. This is
    /// evidence of a consistent copy only if the producer updates the
    /// counter around each write — unverified for AC EVO.
    CounterStable = 1,
    /// Counter changed during every attempt; snapshot kept but flagged.
    Inconsistent = 2,
}

impl Consistency {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Consistency::Unchecked,
            1 => Consistency::CounterStable,
            2 => Consistency::Inconsistent,
            _ => return None,
        })
    }
}

/// Copy a snapshot, retrying up to `retries` times while the counter moves.
/// Returns consistency, counter value (if configured) and attempts used.
pub fn snapshot(
    src: &dyn RegionSource,
    counter: Option<&CounterSpec>,
    buf: &mut [u8],
    retries: u32,
) -> io::Result<(Consistency, Option<i64>, u32)> {
    let Some(spec) = counter else {
        src.copy_into(buf)?;
        return Ok((Consistency::Unchecked, None, 1));
    };
    let mut attempts = 0;
    loop {
        attempts += 1;
        let before = src.read_counter(spec);
        src.copy_into(buf)?;
        let inside = spec.read(buf);
        let after = src.read_counter(spec);
        if before.is_some() && before == inside && inside == after {
            return Ok((Consistency::CounterStable, inside, attempts));
        }
        if attempts > retries {
            return Ok((Consistency::Inconsistent, inside, attempts));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Source whose counter advances during the first `racy` copies.
    struct Racy {
        inner: MemRegion,
        spec: CounterSpec,
        racy: AtomicU32,
    }

    impl RegionSource for Racy {
        fn size(&self) -> usize {
            self.inner.size()
        }
        fn copy_into(&self, buf: &mut [u8]) -> io::Result<()> {
            self.inner.copy_into(buf)?;
            if self.racy.load(Ordering::SeqCst) > 0 {
                self.racy.fetch_sub(1, Ordering::SeqCst);
                let o = self.spec.offset;
                self.inner.write(|d| {
                    let c = i32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) + 1;
                    d[o..o + 4].copy_from_slice(&c.to_le_bytes());
                });
            }
            Ok(())
        }
        fn read_counter(&self, s: &CounterSpec) -> Option<i64> {
            self.inner.read_counter(s)
        }
    }

    #[test]
    fn counter_consistency_and_retries() {
        let spec = CounterSpec {
            offset: 4,
            width: 4,
        };
        let r = Racy {
            inner: MemRegion::new(32),
            spec,
            racy: AtomicU32::new(2),
        };
        let mut buf = vec![0; 32];
        let (c, v, a) = snapshot(&r, Some(&spec), &mut buf, 3).unwrap();
        assert_eq!((c, v, a), (Consistency::CounterStable, Some(2), 3));
        r.racy.store(100, Ordering::SeqCst);
        let (c, _, a) = snapshot(&r, Some(&spec), &mut buf, 3).unwrap();
        assert_eq!((c, a), (Consistency::Inconsistent, 4));
        let (c, v, _) = snapshot(&r.inner, None, &mut buf, 3).unwrap();
        assert_eq!((c, v), (Consistency::Unchecked, None));
    }

    #[test]
    fn config_validation() {
        let mut c = RecorderConfig {
            schema_label: "unverified".into(),
            game_build: None,
            regions: vec![RegionSpec {
                id: "a".into(),
                mapping_name: "Local\\test".into(),
                counter: Some(CounterSpec {
                    offset: 0,
                    width: 4,
                }),
                max_bytes: 64,
            }],
        };
        assert!(c.validate().is_ok());
        c.regions[0].counter = Some(CounterSpec {
            offset: 62,
            width: 4,
        });
        assert!(c.validate().is_err());
        c.regions[0].counter = Some(CounterSpec {
            offset: 0,
            width: 3,
        });
        assert!(c.validate().is_err());
        c.regions[0].counter = None;
        c.regions.push(c.regions[0].clone());
        assert!(c.validate().is_err());
        assert!(
            CounterSpec {
                offset: 30,
                width: 4
            }
            .read(&[0; 32])
            .is_none()
        );
    }
}
