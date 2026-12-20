//! Raw input access for the modules that genuinely need it: click highlighter,
//! Quick Accent's long-press, and Mouse Without Borders' injection.
//!
//! This crate talks to `/dev/input/event*` and `/dev/uinput` through `libc`
//! ioctls directly. That is deliberate: the kernel ABI (`struct input_event`)
//! is frozen, while every wrapper crate churns. The unsafe code is confined
//! here and to three ioctls.
//!
//! Nothing in here is required for the suite to work — a session without
//! permission to read input devices loses only the two modules that say so.

pub mod evdev;
pub mod keys;
pub mod uinput;

pub use evdev::{Event, Reader, devices};
pub use keys::{code_name, is_modifier, name_to_code};
pub use uinput::{Injector, InjectorKind};
