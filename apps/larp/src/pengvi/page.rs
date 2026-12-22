//! Memory of the tests' own that stands in for the title's image or holds code to run.

use std::ops::Range;

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    ReadWrite,
    ReadExecute,
}

impl Access {
    fn flags(self) -> u32 {
        match self {
            Self::Read => PAGE_READONLY,
            Self::ReadWrite => PAGE_READWRITE,
            Self::ReadExecute => PAGE_EXECUTE_READ,
        }
    }
}

pub struct Mapping {
    at: usize,
    len: usize,
    writable: bool,
}

impl Mapping {
    pub fn anonymous(len: usize, access: Access) -> std::io::Result<Self> {
        // SAFETY: a fresh allocation wherever the host likes.
        let at = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_COMMIT | MEM_RESERVE, access.flags()) };
        if at.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { at: at as usize, len: len.next_multiple_of(0x1000), writable: access == Access::ReadWrite })
    }

    pub fn addr(&self) -> usize {
        self.at
    }

    pub fn as_slice(&self) -> Option<&[u8]> {
        // SAFETY: our own committed pages, readable in every `Access`.
        Some(unsafe { std::slice::from_raw_parts(self.at as *const u8, self.len) })
    }

    pub fn as_mut_slice(&mut self) -> Option<&mut [u8]> {
        // SAFETY: our own committed, writable pages, borrowed mutably with `self`.
        self.writable.then(|| unsafe { std::slice::from_raw_parts_mut(self.at as *mut u8, self.len) })
    }

    pub fn protect(&mut self, range: Range<usize>, access: Access) -> std::io::Result<()> {
        let mut old = 0;
        // SAFETY: pages of our own allocation.
        let done = unsafe { VirtualProtect((self.at + range.start) as *const _, range.len(), access.flags(), &mut old) };
        if done == 0 {
            return Err(std::io::Error::last_os_error());
        }
        self.writable = access == Access::ReadWrite;
        Ok(())
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: our own allocation, whole; nothing refers to it any more.
        unsafe { VirtualFree(self.at as *mut _, 0, MEM_RELEASE) };
    }
}
