//! Direct I/O and page-cache warming for SSD-streamed models.
//!
//! Two distinct jobs:
//!
//! * [`open_direct`] opens a file bypassing the page cache (`FILE_FLAG_NO_BUFFERING`
//!   on Windows, `O_DIRECT` on Linux). Used for the cold calibration pass over the
//!   expert tensors: we want the *bytes* without evicting the hot expert set the
//!   page cache is already serving.
//! * [`warm_range`] is the opposite: a buffered, throttled read that deliberately
//!   seeds the page cache with experts the router is likely to need next.
//!
//! Neither path is in the hot loop. llama.cpp owns the actual mmap; these helpers
//! exist so Nexus can prepare and measure the file the way the brief requires.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Direct I/O requires offset and length to be multiples of the device block size.
pub const ALIGN: usize = 4096;

#[cfg(windows)]
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
#[cfg(windows)]
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;

/// Open a file with direct I/O where the platform allows it.
pub fn open_direct(path: &Path) -> io::Result<File> {
    direct_open(path).or_else(|err| {
        // Filesystems that reject O_DIRECT (network mounts, some FUSE, macOS) still
        // have to work: fall back to buffered reads rather than failing the load.
        tracing::debug!(path = %path.display(), error = %err, "direct I/O unavailable, using buffered reads");
        File::open(path)
    })
}

#[cfg(windows)]
fn direct_open(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn direct_open(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(path)
}

#[cfg(target_os = "macos")]
fn direct_open(_path: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "macOS has no O_DIRECT equivalent",
    ))
}

/// A buffer whose start address is aligned to [`ALIGN`], as direct I/O demands.
pub struct AlignedBuf {
    buf: Vec<u8>,
    offset: usize,
    len: usize,
}

impl AlignedBuf {
    pub fn new(len: usize) -> Self {
        let buf = vec![0u8; len + ALIGN];
        let base = buf.as_ptr() as usize;
        let offset = (ALIGN - (base % ALIGN)) % ALIGN;
        AlignedBuf { buf, offset, len }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.buf[self.offset..self.offset + self.len]
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf[self.offset..self.offset + self.len]
    }
}

/// Read up to `len` bytes at `offset` with direct I/O.
pub fn read_range_direct(path: &Path, offset: u64, len: usize) -> io::Result<usize> {
    let mut file = open_direct(path)?;
    read_direct(&mut file, offset, len)
}

fn read_direct(file: &mut File, offset: u64, len: usize) -> io::Result<usize> {
    let aligned_offset = (offset / ALIGN as u64) * ALIGN as u64;
    let align_slack = (offset - aligned_offset) as usize;
    let aligned_len = (len + align_slack).div_ceil(ALIGN) * ALIGN;
    let mut buf = AlignedBuf::new(aligned_len);
    file.seek(SeekFrom::Start(aligned_offset))?;
    let read = file.read(buf.as_mut_slice())?;
    Ok(read.saturating_sub(align_slack).min(len))
}

/// Buffered, throttled read that seeds the page cache. Returns bytes warmed.
///
/// The throttle (`sleep_ms` per 8 MiB) keeps the warm-up from starving the UI or
/// the engine's own expert fetches: prefetching that causes a stall is worse than
/// no prefetching.
pub fn warm_range(path: &Path, offset: u64, len: u64, sleep_ms: u64) -> io::Result<u64> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut remaining = len;
    let mut total = 0u64;
    let mut since_pause = 0u64;
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        total += n as u64;
        remaining -= n as u64;
        since_pause += n as u64;
        if sleep_ms > 0 && since_pause >= 8 * 1024 * 1024 {
            since_pause = 0;
            std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
        }
    }
    Ok(total)
}

/// True when direct I/O actually works for this path. `nexus doctor` reports this
/// so the user knows when their model volume ignores O_DIRECT.
pub fn supports_direct_io(path: &Path) -> bool {
    match direct_open(path) {
        Ok(mut file) => read_direct(&mut file, 0, ALIGN).is_ok(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, bytes: usize) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus-ssd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut f = File::create(&path).unwrap();
        let data: Vec<u8> = (0..bytes).map(|i| (i % 251) as u8).collect();
        f.write_all(&data).unwrap();
        path
    }

    #[test]
    fn aligned_buffer_is_aligned() {
        for len in [1usize, 4096, 10_000] {
            let mut buf = AlignedBuf::new(len);
            assert_eq!(buf.as_slice().len(), len);
            assert_eq!(buf.as_mut_slice().as_ptr() as usize % ALIGN, 0);
        }
    }

    #[test]
    fn warms_a_range() {
        let path = temp_file("warm.bin", 64 * 1024);
        let warmed = warm_range(&path, 0, 32 * 1024, 0).unwrap();
        assert_eq!(warmed, 32 * 1024);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn direct_read_never_fails_hard() {
        let path = temp_file("direct.bin", 16 * 1024);
        let read = read_range_direct(&path, 0, 4096);
        assert!(read.is_ok(), "direct read must never be fatal: {read:?}");
        assert_eq!(read.unwrap(), 4096);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
