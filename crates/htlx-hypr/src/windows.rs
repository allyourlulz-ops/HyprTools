//! Window and monitor geometry as Hyprland reports it.

use serde::{Deserialize, Deserializer};

/// A rectangle in the compositor's logical coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 1.0 || self.h <= 1.0
    }

    /// Shrink on all sides, never below one pixel.
    pub fn inset(&self, distance: f64) -> Rect {
        let d = distance.max(0.0);
        Rect {
            x: self.x + d,
            y: self.y + d,
            w: (self.w - d * 2.0).max(1.0),
            h: (self.h - d * 2.0).max(1.0),
        }
    }

    /// Integer pixels, as `hyprctl dispatch movewindowpixel` wants them.
    pub fn round(&self) -> (i64, i64, i64, i64) {
        (
            self.x.round() as i64,
            self.y.round() as i64,
            self.w.round().max(1.0) as i64,
            self.h.round().max(1.0) as i64,
        )
    }

    pub fn intersection(&self, other: &Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        Rect {
            x,
            y,
            w: (right - x).max(0.0),
            h: (bottom - y).max(0.0),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Window {
    pub address: String,
    pub mapped: bool,
    pub hidden: bool,
    /// `[x, y]` in logical pixels.
    pub at: [i64; 2],
    /// `[width, height]` in logical pixels.
    pub size: [i64; 2],
    pub workspace: Workspace,
    pub floating: bool,
    pub pinned: bool,
    pub fullscreen: i64,
    pub monitor: i64,
    pub class: String,
    #[serde(rename = "initialClass")]
    pub initial_class: String,
    pub title: String,
    pub pid: i64,
}

impl Window {
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.at[0] as f64,
            self.at[1] as f64,
            self.size[0] as f64,
            self.size[1] as f64,
        )
    }

    /// The application name to show a human.
    pub fn app(&self) -> &str {
        if self.class.is_empty() {
            &self.initial_class
        } else {
            &self.class
        }
    }

    pub fn label(&self) -> String {
        let title = self.title.trim();
        if title.is_empty() {
            self.app().to_string()
        } else {
            format!("{} — {}", self.app(), title)
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen > 0
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Monitor {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    #[serde(deserialize_with = "number", default = "unit_scale")]
    pub scale: f64,
    pub focused: bool,
    pub disabled: bool,
    pub transform: i64,
    /// Logical pixels reserved at the edges: left, top, right, bottom.
    pub reserved: [i64; 4],
}

fn unit_scale() -> f64 {
    1.0
}

/// Accept `2` and `2.0` alike: Hyprland has emitted both.
fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Float(f64),
        Integer(i64),
    }
    Ok(match Number::deserialize(deserializer)? {
        Number::Float(f) => f,
        Number::Integer(i) => i as f64,
    })
}

impl Monitor {
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.x as f64,
            self.y as f64,
            self.width as f64,
            self.height as f64,
        )
    }

    /// The area left over by bars and reserved edges.
    pub fn work_area(&self) -> Rect {
        let [left, top, right, bottom] = self.reserved;
        Rect::new(
            self.x as f64 + left as f64,
            self.y as f64 + top as f64,
            self.width.saturating_sub(left).saturating_sub(right).max(1) as f64,
            self.height
                .saturating_sub(top)
                .saturating_sub(bottom)
                .max(1) as f64,
        )
    }

    pub fn scale(&self) -> f64 {
        if self.scale > 0.05 {
            self.scale
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_geometry() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert!(r.contains(10.0, 20.0));
        assert!(!r.contains(110.0, 20.0), "right edge is exclusive");
        assert_eq!(r.center(), (60.0, 45.0));
        assert_eq!(r.round(), (10, 20, 100, 50));
        let inner = r.inset(5.0);
        assert_eq!((inner.x, inner.w), (15.0, 90.0));
        assert_eq!(r.inset(1000.0).w, 1.0, "never collapses below a pixel");
    }

    #[test]
    fn parses_a_real_client_object() {
        let json = r#"{
            "address": "0x55d0a1b2c3d4",
            "mapped": true,
            "hidden": false,
            "at": [100, 200],
            "size": [800, 600],
            "workspace": {"id": 2, "name": "2"},
            "floating": true,
            "pseudo": false,
            "monitor": 1,
            "class": "kitty",
            "title": "~/src — nvim",
            "initialClass": "kitty",
            "initialTitle": "kitty",
            "pid": 4242,
            "xwayland": false,
            "pinned": true,
            "fullscreen": 0,
            "grouped": [],
            "tags": [],
            "swallowing": "0x0",
            "focusHistoryID": 3
        }"#;
        let window: Window = serde_json::from_str(json).unwrap();
        assert_eq!(window.app(), "kitty");
        assert_eq!(window.rect(), Rect::new(100.0, 200.0, 800.0, 600.0));
        assert!(window.pinned && window.floating);
        assert!(!window.is_fullscreen());
        assert!(window.label().contains("kitty"));
    }

    #[test]
    fn parses_a_monitor_with_reserved_edges_and_integer_scale() {
        let json = r#"{
            "id": 0, "name": "eDP-1", "description": "BOE 0x0A1F",
            "x": 0, "y": 0, "width": 2880, "height": 1800,
            "refreshRate": 120.0, "scale": 2,
            "reserved": [0, 32, 0, 0], "transform": 0,
            "focused": true, "disabled": false
        }"#;
        let monitor: Monitor = serde_json::from_str(json).unwrap();
        assert_eq!(monitor.scale(), 2.0);
        assert_eq!(monitor.work_area().y, 32.0);
        assert_eq!(monitor.work_area().h, 1768.0);
        assert_eq!(monitor.rect().w, 2880.0);
    }

    #[test]
    fn missing_fields_do_not_explode() {
        let window: Window = serde_json::from_str("{}").unwrap();
        assert_eq!(window.address, "");
        assert_eq!(window.rect(), Rect::default());
        let monitor: Monitor = serde_json::from_str("{}").unwrap();
        assert_eq!(monitor.scale(), 1.0);
    }
}
