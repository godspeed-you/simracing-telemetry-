//! Reference-comparison service over the local store (SPEC-003B,
//! ADR-0005/0006/0007).
//!
//! Combines the pure algorithms of `telemetry-analysis` with catalog v2 of
//! `telemetry-storage`: session analysis (interval facts, relation index),
//! families with owner overrides, layout identity, interval
//! classification, references (identity, validation, cached arrays) and
//! offline comparison reports. The CLI and the server both use this crate;
//! neither re-implements any of it.
//!
//! Nothing here verifies timing or track position: classes are at most
//! `consistent (unverified)`, alignment quality `anchored` means matched
//! curvature features.

pub mod compare;
pub mod data;
pub mod index;
pub mod intervals;
pub mod refs;
pub mod synthld;

use std::fmt;
use telemetry_storage::v2::{CacheRead, DEFAULT_CACHE_BYTES};
use telemetry_storage::{Store, StoreError};

#[derive(Debug)]
pub enum ServiceError {
    Store(StoreError),
    NotFound(String),
    /// The request is not valid for the data (e.g. interval not consistent).
    Refused(String),
    Json(serde_json::Error),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceError::Store(e) => write!(f, "{e}"),
            ServiceError::NotFound(s) => write!(f, "not found: {s}"),
            ServiceError::Refused(s) => write!(f, "refused: {s}"),
            ServiceError::Json(e) => write!(f, "encoding error: {e}"),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<StoreError> for ServiceError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(s) => ServiceError::NotFound(s),
            e => ServiceError::Store(e),
        }
    }
}

impl From<serde_json::Error> for ServiceError {
    fn from(e: serde_json::Error) -> Self {
        ServiceError::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, ServiceError>;

/// A store handle plus the cache policy. Writable handles cache derived
/// results; read-only handles only read the cache.
#[derive(Debug)]
pub struct Library {
    pub store: Store,
    pub cache_limit: u64,
}

impl Library {
    pub fn new(store: Store) -> Library {
        Library {
            store,
            cache_limit: DEFAULT_CACHE_BYTES,
        }
    }

    pub fn writable(&self) -> bool {
        !self.store.is_read_only()
    }

    /// Cached JSON value or `compute()`; stores the result when writable.
    /// Cache failures never fail the request (the value is recomputed).
    pub(crate) fn cached<T, F>(
        &mut self,
        key: &str,
        kind: &str,
        version: &str,
        compute: F,
    ) -> Result<T>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
        F: FnOnce(&Store) -> Result<T>,
    {
        if self.store.layout_version() >= 2
            && let Ok(CacheRead::Hit(b)) = self.store.cache_get(key, kind, version)
            && let Ok(v) = serde_json::from_slice::<T>(&b)
        {
            if self.writable() {
                let _ = self.store.cache_touch(key);
            }
            return Ok(v);
        }
        let v = compute(&self.store)?;
        if self.writable()
            && let Ok(b) = serde_json::to_vec(&v)
        {
            let _ = self
                .store
                .cache_put(key, kind, version, &b, self.cache_limit);
        }
        Ok(v)
    }

    /// Binary variant of [`Library::cached`].
    pub(crate) fn cached_bytes<F>(
        &mut self,
        key: &str,
        kind: &str,
        version: &str,
        compute: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce(&Store) -> Result<Vec<u8>>,
    {
        if self.store.layout_version() >= 2
            && let Ok(CacheRead::Hit(b)) = self.store.cache_get(key, kind, version)
        {
            if self.writable() {
                let _ = self.store.cache_touch(key);
            }
            return Ok(b);
        }
        let v = compute(&self.store)?;
        if self.writable() {
            let _ = self
                .store
                .cache_put(key, kind, version, &v, self.cache_limit);
        }
        Ok(v)
    }
}
