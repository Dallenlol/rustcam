//! [INPUT]: depends on Win32 file mappings
//! [OUTPUT]: provides Mapped: the bytes of a file without a copy of them
//! [POS]: how theme.rs reads the Windows fonts, which other programs have in memory already
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY,
};

/// A file in the address space. Windows loads the pages that are read and shares them between
/// all programs. It also refuses to shorten the file while this exists.
pub struct Mapped {
    start: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// Read-only memory that stays in place until drop.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    /// None if the file is missing or empty.
    pub fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        unsafe {
            let mapping = CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok()?;
            let start = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
            // The view keeps the mapping alive.
            let _ = CloseHandle(mapping);
            (!start.Value.is_null()).then(|| Self { start, len })
        }
    }
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.start.Value.cast(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        let _ = unsafe { UnmapViewOfFile(self.start) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mapped_file_has_the_same_bytes() {
        let path = std::env::current_exe().unwrap();
        assert!(Mapped::open(&path).unwrap().as_ref() == std::fs::read(&path).unwrap());
        assert!(Mapped::open(Path::new("no such file")).is_none());
    }
}
