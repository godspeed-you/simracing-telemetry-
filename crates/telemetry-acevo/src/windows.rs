//! Windows named file-mapping reader (read-only).
//!
//! This is the only `unsafe` code in the project besides `statvfs` in
//! storage. Safety invariants:
//!
//! 1. The view is mapped with `FILE_MAP_READ` only; we never write to it.
//! 2. `base` is the non-null address returned by `MapViewOfFile` and stays
//!    valid until `UnmapViewOfFile` in `Drop`; `size` is the committed
//!    region size reported by `VirtualQuery` for that address, so every
//!    read in `[base, base + size)` is inside the mapped view.
//! 3. The producer (another process) may write concurrently. Reads use
//!    `read_volatile` so the compiler makes no assumption about the
//!    contents; torn reads are possible by design and are detected (as far
//!    as the configured counter allows) by `region::snapshot`.
//! 4. The address is stored as `usize`, so the type is `Send` without an
//!    `unsafe impl`; it is only dereferenced inside the reads below.
#![allow(unsafe_code)]

use crate::region::{CounterSpec, RegionSource};
use std::io;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A read-only view of an existing named file mapping.
#[derive(Debug)]
pub struct NamedMapping {
    handle: usize,
    base: usize,
    size: usize,
}

impl NamedMapping {
    /// Open an existing mapping by name. Fails if it does not exist; never
    /// creates one.
    pub fn open(name: &str) -> io::Result<Self> {
        let w = wide(name);
        // SAFETY: `w` is a NUL-terminated UTF-16 string that outlives the call.
        let h: HANDLE = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, w.as_ptr()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `h` is a valid mapping handle; offset 0, length 0 maps the
        // whole object read-only.
        let view = unsafe { MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            let e = io::Error::last_os_error();
            // SAFETY: `h` is a valid handle owned by us.
            unsafe { CloseHandle(h) };
            return Err(e);
        }
        let mut mbi = std::mem::MaybeUninit::<MEMORY_BASIC_INFORMATION>::zeroed();
        // SAFETY: `view.Value` is a valid address in our process; `mbi` is
        // writable memory of the size passed.
        let n = unsafe {
            VirtualQuery(
                view.Value,
                mbi.as_mut_ptr(),
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if n == 0 {
            let e = io::Error::last_os_error();
            // SAFETY: unmapping the view we mapped and closing our handle.
            unsafe {
                UnmapViewOfFile(view);
                CloseHandle(h);
            }
            return Err(e);
        }
        // SAFETY: VirtualQuery returned non-zero, so `mbi` is initialized.
        let mbi = unsafe { mbi.assume_init() };
        Ok(NamedMapping {
            handle: h as usize,
            base: view.Value as usize,
            size: mbi.RegionSize,
        })
    }

    fn read_bytes(&self, offset: usize, buf: &mut [u8]) -> io::Result<()> {
        offset
            .checked_add(buf.len())
            .filter(|e| *e <= self.size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "read beyond mapping"))?;
        let p = (self.base + offset) as *const u8;
        let mut i = 0;
        // Word-wise volatile reads where aligned, bytes otherwise.
        while i < buf.len() && !(p as usize + i).is_multiple_of(8) {
            // SAFETY: invariant 2: `offset + i < size`.
            buf[i] = unsafe { p.add(i).read_volatile() };
            i += 1;
        }
        while i + 8 <= buf.len() {
            // SAFETY: invariant 2; the address is 8-byte aligned here.
            let w = unsafe { (p.add(i) as *const u64).read_volatile() };
            buf[i..i + 8].copy_from_slice(&w.to_ne_bytes());
            i += 8;
        }
        while i < buf.len() {
            // SAFETY: invariant 2.
            buf[i] = unsafe { p.add(i).read_volatile() };
            i += 1;
        }
        Ok(())
    }
}

impl RegionSource for NamedMapping {
    fn size(&self) -> usize {
        self.size
    }

    fn copy_into(&self, buf: &mut [u8]) -> io::Result<()> {
        self.read_bytes(0, buf)
    }

    fn read_counter(&self, spec: &CounterSpec) -> Option<i64> {
        let mut b = [0u8; 8];
        let w = usize::from(spec.width);
        if w > 8 {
            return None;
        }
        self.read_bytes(spec.offset, &mut b[..w]).ok()?;
        CounterSpec {
            offset: 0,
            width: spec.width,
        }
        .read(&b[..w])
    }
}

/// Free bytes available to the caller on the volume that contains `dir`
/// (the recorder's free-space floor). `None` if the query fails.
pub fn free_space(dir: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let w: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut avail: u64 = 0;
    // SAFETY: `w` is a NUL-terminated UTF-16 path that outlives the call;
    // `avail` is a valid, writable u64; the two unused outputs may be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            w.as_ptr(),
            &mut avail,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(avail)
}

/// Opens existing named mappings read-only; never creates one.
#[derive(Debug, Default)]
pub struct NamedMappingProvider;

impl crate::acquire::RegionProvider for NamedMappingProvider {
    fn open(&mut self, mapping_name: &str) -> io::Result<Box<dyn RegionSource>> {
        Ok(Box::new(NamedMapping::open(mapping_name)?))
    }
}

impl Drop for NamedMapping {
    fn drop(&mut self) {
        // SAFETY: base/handle were obtained in `open` and are released once.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.base as *mut core::ffi::c_void,
            });
            CloseHandle(self.handle as HANDLE);
        }
    }
}

/// Test support: create a writable named mapping (synthetic producer).
#[doc(hidden)]
pub mod test_support {
    #![allow(unsafe_code)]
    use super::wide;
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
        PAGE_READWRITE, UnmapViewOfFile,
    };

    #[derive(Debug)]
    pub struct OwnedMapping {
        handle: usize,
        base: usize,
        size: usize,
    }

    impl OwnedMapping {
        pub fn create(name: &str, size: usize) -> io::Result<Self> {
            let w = wide(name);
            // SAFETY: pagefile-backed mapping; name is NUL-terminated UTF-16.
            let h: HANDLE = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    w.as_ptr(),
                )
            };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: valid handle; map `size` bytes for writing.
            let v = unsafe { MapViewOfFile(h, FILE_MAP_WRITE, 0, 0, size) };
            if v.Value.is_null() {
                let e = io::Error::last_os_error();
                // SAFETY: closing our own handle.
                unsafe { CloseHandle(h) };
                return Err(e);
            }
            Ok(OwnedMapping {
                handle: h as usize,
                base: v.Value as usize,
                size,
            })
        }

        pub fn write(&self, offset: usize, data: &[u8]) {
            assert!(offset + data.len() <= self.size);
            for (i, b) in data.iter().enumerate() {
                // SAFETY: within the writable view (asserted above).
                unsafe { ((self.base + offset + i) as *mut u8).write_volatile(*b) };
            }
        }
    }

    impl Drop for OwnedMapping {
        fn drop(&mut self) {
            // SAFETY: release the view and handle created in `create`.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.base as *mut core::ffi::c_void,
                });
                CloseHandle(self.handle as HANDLE);
            }
        }
    }
}
