//! A virtual keyboard and pointer through `/dev/uinput`.
//!
//! Used by Mouse Without Borders (inject the peer's motion) and Quick Accent
//! (emit the chosen accented character). Needs membership of the `input`
//! group; without it, the modules that need this say so and the rest of the
//! suite is unaffected.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::io::AsRawFd;
use std::thread::sleep;
use std::time::Duration;

use crate::evdev::{EV_KEY, EV_REL, EV_SYN};
use crate::keys::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, KEY_LEFTALT, KEY_LEFTCTRL, KEY_LEFTMETA, KEY_LEFTSHIFT,
    KEY_RIGHTCTRL, KEY_RIGHTMETA, KEY_RIGHTSHIFT, REL_WHEEL, REL_X, REL_Y,
};

const fn ioc(dir: u64, kind: u8, number: u8, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | (number as u64)
}

const IOC_WRITE: u64 = 1;

const UI_DEV_CREATE: u64 = ioc(0, b'U', 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, b'U', 2, 0);
const UI_SET_EVBIT: u64 = ioc(IOC_WRITE, b'U', 100, 4);
const UI_SET_KEYBIT: u64 = ioc(IOC_WRITE, b'U', 101, 4);
const UI_SET_RELBIT: u64 = ioc(IOC_WRITE, b'U', 102, 4);
const UI_DEV_SETUP: u64 = ioc(IOC_WRITE, b'U', 3, std::mem::size_of::<UinputSetup>());

#[repr(C)]
struct UinputSetup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

impl UinputSetup {
    fn new(name: &str) -> Self {
        let mut buffer = [0u8; 80];
        for (slot, byte) in buffer.iter_mut().zip(name.as_bytes()) {
            *slot = *byte;
        }
        Self {
            // BUS_USB, so libinput treats it like any other USB device.
            bustype: 0x03,
            vendor: 0x5054,
            product: 0x4c58,
            version: 1,
            name: buffer,
            ff_effects_max: 0,
        }
    }
}

fn ioctl_value(fd: i32, request: u64, value: u64) -> io::Result<()> {
    // SAFETY: `request` is one of this module's constants and the kernel's
    // uinput handler expects the bit number as the plain argument.
    let result = unsafe { libc::ioctl(fd, request as libc::c_ulong, value) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ioctl_ptr<T>(fd: i32, request: u64, value: &T) -> io::Result<()> {
    // SAFETY: `value` outlives the call and the request's size field was built
    // from `T`'s size.
    let result = unsafe {
        libc::ioctl(
            fd,
            request as libc::c_ulong,
            value as *const T as *mut libc::c_void,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectorKind {
    Keyboard,
    Pointer,
}

/// A virtual device that is destroyed when dropped.
pub struct Injector {
    file: File,
    name: String,
}

impl Injector {
    pub fn new(kind: InjectorKind) -> io::Result<Self> {
        let path = "/dev/uinput";
        if !std::path::Path::new(path).exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "/dev/uinput is missing: load the module with `sudo modprobe uinput` \
                 (add `uinput` to /etc/modules-load.d/ to keep it across reboots)",
            ));
        }

        let file = OpenOptions::new().write(true).open(path).map_err(|err| {
            if err.kind() == io::ErrorKind::PermissionDenied {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "cannot open /dev/uinput: add your user to the `input` group \
                     (`sudo usermod -aG input $USER`) and log in again",
                )
            } else {
                err
            }
        })?;

        let fd = file.as_raw_fd();
        let (name, setup) = match kind {
            InjectorKind::Keyboard => {
                ioctl_value(fd, UI_SET_EVBIT, EV_KEY as u64)?;
                for code in keyboard_codes() {
                    // Some codes are rejected on old kernels; a missing bit only
                    // means that key cannot be injected.
                    let _ = ioctl_value(fd, UI_SET_KEYBIT, code as u64);
                }
                ("htlx virtual keyboard", UinputSetup::new("htlx virtual keyboard"))
            }
            InjectorKind::Pointer => {
                ioctl_value(fd, UI_SET_EVBIT, EV_KEY as u64)?;
                ioctl_value(fd, UI_SET_EVBIT, EV_REL as u64)?;
                for rel in [REL_X, REL_Y, REL_WHEEL] {
                    ioctl_value(fd, UI_SET_RELBIT, rel as u64)?;
                }
                for button in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
                    ioctl_value(fd, UI_SET_KEYBIT, button as u64)?;
                }
                ("htlx virtual pointer", UinputSetup::new("htlx virtual pointer"))
            }
        };

        ioctl_ptr(fd, UI_DEV_SETUP, &setup)?;
        ioctl_value(fd, UI_DEV_CREATE, 0)?;
        // udev/libinput need a moment before the node appears in the seat.
        sleep(Duration::from_millis(300));
        Ok(Self {
            file,
            name: name.to_string(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn write_event(&self, kind: u16, code: u16, value: i32) -> io::Result<()> {
        let mut buffer = [0u8; 24];
        // The kernel fills the timestamp; the layout is timeval, type, code, value.
        buffer[16..18].copy_from_slice(&kind.to_ne_bytes());
        buffer[18..20].copy_from_slice(&code.to_ne_bytes());
        buffer[20..24].copy_from_slice(&value.to_ne_bytes());
        (&self.file).write_all(&buffer)
    }

    pub fn key(&self, code: u16, pressed: bool) -> io::Result<()> {
        self.write_event(EV_KEY, code, i32::from(pressed))
    }

    pub fn button(&self, code: u16, pressed: bool) -> io::Result<()> {
        self.write_event(EV_KEY, code, i32::from(pressed))
    }

    pub fn rel(&self, code: u16, amount: i32) -> io::Result<()> {
        self.write_event(EV_REL, code, amount)
    }

    pub fn sync(&self) -> io::Result<()> {
        self.write_event(EV_SYN, 0, 0)
    }

    pub fn tap(&self, code: u16) -> io::Result<()> {
        self.key(code, true)?;
        self.sync()?;
        sleep(Duration::from_millis(12));
        self.key(code, false)?;
        self.sync()
    }

    /// Press `code` with `modifiers` held, then release everything.
    pub fn chord(&self, modifiers: &[u16], code: u16) -> io::Result<()> {
        for modifier in modifiers {
            self.key(*modifier, true)?;
        }
        self.key(code, true)?;
        self.sync()?;
        sleep(Duration::from_millis(12));
        self.key(code, false)?;
        for modifier in modifiers.iter().rev() {
            self.key(*modifier, false)?;
        }
        self.sync()
    }

    /// Relative pointer motion. Named `move_by` because `move` is a keyword.
    pub fn move_by(&self, dx: i32, dy: i32) -> io::Result<()> {
        self.rel(REL_X, dx)?;
        self.rel(REL_Y, dy)?;
        self.sync()
    }

    pub fn click(&self, button: u16) -> io::Result<()> {
        self.button(button, true)?;
        self.sync()?;
        sleep(Duration::from_millis(8));
        self.button(button, false)?;
        self.sync()
    }

    pub fn scroll(&self, clicks: i32) -> io::Result<()> {
        self.rel(REL_WHEEL, clicks)?;
        self.sync()
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        let _ = ioctl_value(self.file.as_raw_fd(), UI_DEV_DESTROY, 0);
    }
}

/// Modifier bits Quick Accent needs to hold while emitting a character.
pub fn modifier_codes() -> Vec<u16> {
    vec![
        KEY_LEFTCTRL,
        KEY_RIGHTCTRL,
        KEY_LEFTSHIFT,
        KEY_RIGHTSHIFT,
        KEY_LEFTALT,
        KEY_LEFTMETA,
        KEY_RIGHTMETA,
    ]
}

fn keyboard_codes() -> Vec<u16> {
    let mut codes = Vec::new();
    codes.extend(1u16..=13);
    codes.extend(14u16..=29);
    codes.extend(30u16..=53);
    codes.extend(54u16..=68);
    codes.extend(87u16..=88);
    codes.extend(96u16..=111);
    codes.push(119);
    codes.extend(125u16..=127);
    codes.push(210);
    codes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uinput_ioctls_match_the_kernel_abi() {
        assert_eq!(UI_DEV_CREATE, 0x5501);
        assert_eq!(UI_DEV_DESTROY, 0x5502);
        assert_eq!(UI_SET_EVBIT, 0x4004_5564);
        assert_eq!(UI_SET_KEYBIT, 0x4004_5565);
        assert_eq!(UI_SET_RELBIT, 0x4004_5566);
        assert_eq!(UI_DEV_SETUP, 0x405c_5503);
    }

    #[test]
    fn setup_struct_is_92_bytes() {
        assert_eq!(std::mem::size_of::<UinputSetup>(), 92);
    }

    #[test]
    fn setup_name_is_bounded_and_nul_padded() {
        let setup = UinputSetup::new("htlx virtual keyboard");
        assert_eq!(&setup.name[..21], b"htlx virtual keyboard");
        assert_eq!(setup.name[21], 0);
        assert_eq!(setup.bustype, 0x03);
    }

    #[test]
    fn missing_uinput_is_explained_not_panicked() {
        match Injector::new(InjectorKind::Keyboard) {
            Ok(injector) => {
                // A privileged CI host may allow this; nothing to assert then.
                assert!(injector.name().contains("htlx"));
            }
            Err(err) => {
                assert!(
                    matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ),
                    "unexpected error kind: {err:?}"
                );
                let text = err.to_string();
                assert!(
                    text.contains("uinput") || text.contains("input"),
                    "unhelpful message: {text}"
                );
            }
        }
    }

    #[test]
    fn keyboard_bit_list_covers_letters_and_modifiers() {
        let codes = keyboard_codes();
        assert!(codes.contains(&crate::keys::KEY_A));
        assert!(codes.contains(&crate::keys::KEY_ENTER));
        assert!(codes.contains(&crate::keys::KEY_LEFTMETA));
    }
}
