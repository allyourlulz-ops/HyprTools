//! Reading `/dev/input/event*`.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use crate::keys::{KEY_A, KEY_ENTER, KEY_SPACE};

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const EV_ABS: u16 = 3;

/// One decoded input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

impl Event {
    pub fn is_press(&self) -> bool {
        self.kind == EV_KEY && self.value == 1
    }

    pub fn is_release(&self) -> bool {
        self.kind == EV_KEY && self.value == 0
    }

    pub fn is_autorepeat(&self) -> bool {
        self.kind == EV_KEY && self.value == 2
    }
}

/// `struct input_event` on 64-bit Linux: timeval (two i64) then type, code, value.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct RawInputEvent {
    seconds: i64,
    micros: i64,
    kind: u16,
    code: u16,
    value: i32,
}

const RAW_SIZE: usize = 24;

const fn ioc(dir: u64, kind: u8, number: u8, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | (number as u64)
}

const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;

/// `_IOW('E', 0x90, int)` — grab or release exclusive access.
const EVIOCGRAB: u64 = ioc(IOC_WRITE, b'E', 0x90, 4);

fn eviocgname(len: usize) -> u64 {
    ioc(IOC_READ, b'E', 0x06, len)
}

fn eviocgbit(event_type: u16, len: usize) -> u64 {
    ioc(IOC_READ, b'E', 0x20 + event_type as u8, len)
}

fn ioctl_int(fd: i32, request: u64, value: u64) -> io::Result<()> {
    // SAFETY: `request` is a constant from this module and `value` is an
    // integer the kernel's evdev/uinput ioctl handlers expect as the argument.
    let result = unsafe { libc::ioctl(fd, request as libc::c_ulong, value) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ioctl_buf(fd: i32, request: u64, buffer: &mut [u8]) -> io::Result<()> {
    // SAFETY: the buffer outlives the call and its length is encoded in the
    // request via `ioc(..., buffer.len())`.
    let result = unsafe {
        libc::ioctl(
            fd,
            request as libc::c_ulong,
            buffer.as_mut_ptr() as *mut libc::c_void,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Every `/dev/input/event*` node, sorted so the order is stable.
pub fn devices() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = match std::fs::read_dir("/dev/input") {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.starts_with("event"))
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    found.sort();
    found
}

/// Does this device look like a keyboard? Checks for the letter and space keys,
/// which distinguishes keyboards from power buttons and touchpads.
pub fn is_keyboard(path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    // KEY_MAX is 0x2ff on modern kernels; 96 bytes covers it.
    let mut bits = [0u8; 96];
    if ioctl_buf(fd, eviocgbit(EV_KEY, bits.len()), &mut bits).is_err() {
        return false;
    }
    let has = |code: u16| {
        let index = code as usize / 8;
        index < bits.len() && bits[index] & (1 << (code % 8)) != 0
    };
    has(KEY_A) && has(KEY_SPACE) && has(KEY_ENTER)
}

/// A blocking reader for one device node.
#[derive(Debug)]
pub struct Reader {
    file: File,
    path: PathBuf,
}

impl Reader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).open(path)?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The device's own name, as shown in `libinput list-devices`.
    pub fn name(&self) -> String {
        let mut buffer = [0u8; 256];
        match ioctl_buf(self.file.as_raw_fd(), eviocgname(buffer.len()), &mut buffer) {
            Ok(()) => {
                let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
                String::from_utf8_lossy(&buffer[..end]).to_string()
            }
            Err(_) => self
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
        }
    }

    /// Take exclusive ownership of the device, so nothing else sees its events.
    /// Used by Quick Accent's grab mode; requires no extra privilege beyond
    /// read access, but must be released before the process exits.
    pub fn grab(&self, enable: bool) -> io::Result<()> {
        ioctl_int(
            self.file.as_raw_fd(),
            EVIOCGRAB,
            if enable { 1 } else { 0 },
        )
    }

    /// Block until events arrive. Returns how many were decoded into `out`.
    pub fn read(&mut self, out: &mut Vec<Event>) -> io::Result<usize> {
        let mut buffer = [0u8; RAW_SIZE * 64];
        let read = self.file.read(&mut buffer)?;
        if read == 0 {
            return Ok(0);
        }
        let count = read / RAW_SIZE;
        for index in 0..count {
            // SAFETY: the offset stays inside `buffer`, which holds at least
            // `count * RAW_SIZE` initialised bytes, and `read_unaligned`
            // tolerates a buffer that is not 8-byte aligned.
            let raw = unsafe {
                std::ptr::read_unaligned(
                    buffer.as_ptr().add(index * RAW_SIZE) as *const RawInputEvent
                )
            };
            out.push(Event {
                kind: raw.kind,
                code: raw.code,
                value: raw.value,
            });
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_real_paths() {
        for path in devices() {
            assert!(path.exists(), "{} listed but missing", path.display());
            assert!(path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("event"))
                .unwrap_or(false));
        }
    }

    #[test]
    fn opening_a_missing_device_is_a_clean_error() {
        let err = Reader::open(Path::new("/dev/input/event-does-not-exist")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn event_predicates() {
        let press = Event {
            kind: EV_KEY,
            code: 30,
            value: 1,
        };
        assert!(press.is_press() && !press.is_release());
        let repeat = Event {
            kind: EV_KEY,
            code: 30,
            value: 2,
        };
        assert!(repeat.is_autorepeat());
    }

    #[test]
    fn ioctl_requests_match_the_kernel_abi() {
        // Values from <linux/input.h>; a mismatch means every read is garbage.
        assert_eq!(EVIOCGRAB, 0x4004_4590);
        assert_eq!(eviocgname(256), 0x8100_4506);
        assert_eq!(eviocgbit(EV_KEY, 96), 0x8060_4521);
    }
}
