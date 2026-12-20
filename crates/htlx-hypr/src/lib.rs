//! Hyprland integration: command socket, event stream, window geometry and the
//! generated keybind fragment.
//!
//! HTLX never grabs the keyboard. It generates `bind = ...` lines into a file
//! Hyprland sources, which is the only way to get global shortcuts on Wayland
//! without a privileged input grab.

pub mod binds;
pub mod client;
pub mod events;
pub mod windows;

pub use client::Hypr;
pub use events::{Event, EventStream};
pub use windows::{Monitor, Rect, Window};

#[cfg(test)]
mod fuzz_tests;
