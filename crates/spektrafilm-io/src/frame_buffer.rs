//! How a frame's pixels get from the helper to the app. The app names a
//! buffer ([`FrameBuffer::new`]) in its request, the helper fills it
//! ([`write`]) before it replies, and the app reads it once
//! ([`FrameBuffer::take`]).
//!
//! On the Mac it is shared memory. A file there is written to the SSD in
//! full, even one deleted straight after it was read: 98 MB for every
//! develop of a 24 MP photograph (measured 2027-01-02). Elsewhere it is a
//! file in the app's scratch folder.

use std::io;
use std::path::{Path, PathBuf};

/// A buffer the app asked for. Dropping it frees what wasn't read.
#[derive(Debug)]
pub struct FrameBuffer(PathBuf);

impl FrameBuffer {
    /// A new buffer; `name` is its file's in `folder`, where it is one.
    pub fn new(folder: &Path, name: &str) -> Self {
        #[cfg(target_os = "macos")]
        {
            let _ = (folder, name);
            Self(shared::name())
        }
        #[cfg(not(target_os = "macos"))]
        Self(folder.join(name))
    }

    /// What the request calls it.
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The bytes the helper left, which are then gone.
    pub fn take(&self) -> io::Result<Vec<u8>> {
        let bytes = read(&self.0);
        remove(&self.0);
        bytes
    }
}

impl Drop for FrameBuffer {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Fills the buffer a request named: shared memory, or a file.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if let Some(name) = shared::of(path) {
        return shared::write(&name, bytes);
    }
    std::fs::write(path, bytes)
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    #[cfg(target_os = "macos")]
    if let Some(name) = shared::of(path) {
        return shared::read(&name);
    }
    std::fs::read(path)
}

fn remove(path: &Path) {
    #[cfg(target_os = "macos")]
    if let Some(name) = shared::of(path) {
        return shared::remove(&name);
    }
    let _ = std::fs::remove_file(path);
}

/// Frees what this process wrote and nobody read. The helper calls it as it
/// ends: shared memory outlives both processes, and an app that crashed
/// can't free it.
pub fn remove_written() {
    #[cfg(target_os = "macos")]
    shared::remove_written();
}

#[cfg(target_os = "macos")]
mod shared {
    use std::collections::VecDeque;
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    unsafe extern "C" {
        // Variadic in C, which Apple silicon passes differently.
        fn shm_open(name: *const c_char, flags: c_int, ...) -> c_int;
        fn shm_unlink(name: *const c_char) -> c_int;
        fn mmap(address: *mut c_void, length: usize, protection: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
        fn munmap(address: *mut c_void, length: usize) -> c_int;
    }

    const O_RDONLY: c_int = 0;
    const O_RDWR: c_int = 2;
    const O_CREAT: c_int = 0x200;
    const O_EXCL: c_int = 0x800;
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_SHARED: c_int = 1;

    const PREFIX: &str = "shm:";
    /// The bytes' count comes first: the system rounds the size up to pages.
    const HEADER: usize = 16;

    static WRITTEN: Mutex<VecDeque<CString>> = Mutex::new(VecDeque::new());
    /// More than can ever wait to be read at once.
    const REMEMBERED: usize = 64;

    pub fn name() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // At most 31 characters after the prefix.
        PathBuf::from(format!("{PREFIX}/negs-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
    }

    pub fn of(path: &Path) -> Option<CString> {
        CString::new(path.to_str()?.strip_prefix(PREFIX)?).ok()
    }

    struct Mapping(*mut c_void, usize);

    impl Mapping {
        fn new(file: &File, length: usize, protection: c_int) -> io::Result<Self> {
            let address = unsafe { mmap(std::ptr::null_mut(), length, protection, MAP_SHARED, file.as_raw_fd(), 0) };
            if address as isize == -1 { Err(io::Error::last_os_error()) } else { Ok(Self(address, length)) }
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            unsafe { munmap(self.0, self.1) };
        }
    }

    fn open(name: &CStr, flags: c_int) -> io::Result<File> {
        let fd = unsafe { shm_open(name.as_ptr(), flags, 0o600 as c_uint) };
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { File::from_raw_fd(fd) }) }
    }

    pub fn write(name: &CStr, bytes: &[u8]) -> io::Result<()> {
        // A size can be set only once, so a second frame of a name is new.
        remove(name);
        let file = open(name, O_RDWR | O_CREAT | O_EXCL)?;
        {
            let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
            if written.len() == REMEMBERED {
                written.pop_front();
            }
            written.push_back(name.to_owned());
        }
        let filled = (|| {
            let length = HEADER + bytes.len();
            file.set_len(length as u64)?;
            let mapping = Mapping::new(&file, length, PROT_READ | PROT_WRITE)?;
            // SAFETY: the mapping is `length` bytes long and page-aligned.
            unsafe {
                mapping.0.cast::<u64>().write(bytes.len() as u64);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapping.0.cast::<u8>().add(HEADER), bytes.len());
            }
            Ok(())
        })();
        if filled.is_err() {
            remove(name);
        }
        filled
    }

    pub fn read(name: &CStr) -> io::Result<Vec<u8>> {
        let file = open(name, O_RDONLY)?;
        let size = file.metadata()?.len() as usize;
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid frame buffer");
        if size < HEADER {
            return Err(invalid());
        }
        let mapping = Mapping::new(&file, size, PROT_READ)?;
        // SAFETY: as above; the helper wrote it before it replied, and
        // nothing writes to it again.
        unsafe {
            let length = mapping.0.cast::<u64>().read() as usize;
            if length > size - HEADER {
                return Err(invalid());
            }
            Ok(std::slice::from_raw_parts(mapping.0.cast::<u8>().add(HEADER), length).to_vec())
        }
    }

    pub fn remove(name: &CStr) {
        unsafe { shm_unlink(name.as_ptr()) };
    }

    pub fn remove_written() {
        for name in WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            remove(&name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_read_once_and_then_gone() {
        let buffer = FrameBuffer::new(&std::env::temp_dir(), &format!("negs-frame-{}.rgba", std::process::id()));
        assert!(buffer.take().is_err(), "nothing was written");
        // Odd sizes: the system rounds shared memory up to whole pages.
        for length in [0usize, 1, 16_383, 16_384, 1_000_003] {
            let bytes: Vec<u8> = (0..length).map(|i| (i * 31 + length) as u8).collect();
            write(buffer.path(), &[7; 99]).unwrap();
            write(buffer.path(), &bytes).unwrap();
            assert_eq!(buffer.take().unwrap(), bytes, "the last frame written, exactly");
            assert!(buffer.take().is_err(), "{length}: it is gone");
        }
    }

    #[test]
    fn a_dropped_buffer_frees_an_unread_frame() {
        let buffer = FrameBuffer::new(&std::env::temp_dir(), &format!("negs-dropped-{}.rgba", std::process::id()));
        let path = buffer.path().to_path_buf();
        write(&path, b"unread").unwrap();
        assert_eq!(read(&path).unwrap(), b"unread");
        drop(buffer);
        assert!(read(&path).is_err());
    }

    #[test]
    fn a_plain_path_is_a_file() {
        let path = std::env::temp_dir().join(format!("negs-plain-{}.rgba", std::process::id()));
        write(&path, b"file").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"file");
        std::fs::remove_file(path).unwrap();
    }
}
