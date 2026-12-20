//! FancyZones.
//!
//! A layout is a list of zones as **fractions of the work area**, not pixels, so
//! one saved layout fits every monitor it is assigned to. The built-in layouts
//! are cells of a `columns × rows` grid, which is just a tidy way of expressing
//! the same fractions; the editor writes fractions directly.
//!
//! `edit` opens a fullscreen editor over the monitor's current layout: drag an
//! edge to resize, drag inside to move, drag from empty space to add a zone.
//! Edges snap to the grid and to neighbouring zones, and a layout that would
//! overlap or leave the work area cannot be saved. The result is stored under
//! `[modules.fancy-zones.options.custom.<id>]` and assigned to the monitor, so
//! `pick` and the keybindings use it immediately.
//!
//! Applying a layout floats the window and moves it with Hyprland's own
//! `movewindowpixel`/`resizewindowpixel` dispatchers — no synthetic drag, no
//! window-rule mutation, nothing that survives after HTLX exits.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use htlx_core::config::Config;
use htlx_hypr::{Hypr, Monitor, Rect, Window};

use crate::scene::{Align, Rgba, Scene};
use crate::{capture, overlay, Ctx};

/// A built-in layout: zones in cells of a `columns × rows` grid.
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub id: &'static str,
    pub name: &'static str,
    pub columns: u32,
    pub rows: u32,
    /// `(x, y, w, h)` in cells.
    pub zones: &'static [(u32, u32, u32, u32)],
}

pub static LAYOUTS: &[Layout] = &[
    Layout {
        id: "columns-2",
        name: "Two columns",
        columns: 2,
        rows: 1,
        zones: &[(0, 0, 1, 1), (1, 0, 1, 1)],
    },
    Layout {
        id: "columns-3",
        name: "Three columns",
        columns: 3,
        rows: 1,
        zones: &[(0, 0, 1, 1), (1, 0, 1, 1), (2, 0, 1, 1)],
    },
    Layout {
        id: "rows-2",
        name: "Two rows",
        columns: 1,
        rows: 2,
        zones: &[(0, 0, 1, 1), (0, 1, 1, 1)],
    },
    Layout {
        id: "rows-3",
        name: "Three rows",
        columns: 1,
        rows: 3,
        zones: &[(0, 0, 1, 1), (0, 1, 1, 1), (0, 2, 1, 1)],
    },
    Layout {
        id: "grid-2x2",
        name: "Grid 2×2",
        columns: 2,
        rows: 2,
        zones: &[(0, 0, 1, 1), (1, 0, 1, 1), (0, 1, 1, 1), (1, 1, 1, 1)],
    },
    Layout {
        id: "grid-3x2",
        name: "Grid 3×2",
        columns: 3,
        rows: 2,
        zones: &[
            (0, 0, 1, 1),
            (1, 0, 1, 1),
            (2, 0, 1, 1),
            (0, 1, 1, 1),
            (1, 1, 1, 1),
            (2, 1, 1, 1),
        ],
    },
    Layout {
        id: "priority-left",
        name: "Main window left, two stacked right",
        columns: 5,
        rows: 2,
        zones: &[(0, 0, 3, 2), (3, 0, 2, 1), (3, 1, 2, 1)],
    },
    Layout {
        id: "focus-centre",
        name: "Wide centre",
        columns: 4,
        rows: 1,
        zones: &[(0, 0, 1, 1), (1, 0, 2, 1), (3, 0, 1, 1)],
    },
];

pub fn find(id: &str) -> Option<&'static Layout> {
    LAYOUTS.iter().find(|layout| layout.id == id)
}

// ---------------------------------------------------------------- zone geometry

/// The smallest zone the editor and the validator accept, as a fraction of the
/// work area on each axis.
pub const MIN_ZONE: f64 = 0.04;

/// Anything thinner than this is treated as "no overlap": zones that share an
/// edge are adjacent, not overlapping.
const EPSILON: f64 = 1e-6;

/// Number of columns the editor snaps to. Rows follow the monitor's shape so the
/// cells stay roughly square.
pub const GRID_COLUMNS: u32 = 12;

/// A zone in fractional coordinates: `0.0` is the left/top edge of the work
/// area, `1.0` the right/bottom edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoneRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl ZoneRect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// From two corners in any order, clamped to the area and grown to the
    /// minimum size.
    pub fn from_corners(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        let mut left = x0.min(x1).clamp(0.0, 1.0);
        let mut right = x0.max(x1).clamp(0.0, 1.0);
        let mut top = y0.min(y1).clamp(0.0, 1.0);
        let mut bottom = y0.max(y1).clamp(0.0, 1.0);

        grow_axis(&mut left, &mut right);
        grow_axis(&mut top, &mut bottom);

        Self {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, point: (f64, f64)) -> bool {
        point.0 >= self.x
            && point.0 <= self.right()
            && point.1 >= self.y
            && point.1 <= self.bottom()
    }

    /// Overlap in both axes by more than a hair. Zones sharing an edge are
    /// adjacent and this returns false, which is what a tiling layout needs.
    pub fn intersects(&self, other: &ZoneRect) -> bool {
        let width = self.right().min(other.right()) - self.x.max(other.x);
        let height = self.bottom().min(other.bottom()) - self.y.max(other.y);
        width > EPSILON && height > EPSILON
    }

    /// Pixel rectangle inside a monitor's work area.
    pub fn to_pixels(&self, area: Rect) -> Rect {
        Rect::new(
            area.x + self.x * area.w,
            area.y + self.y * area.h,
            self.w * area.w,
            self.h * area.h,
        )
    }
}

/// Widen a span to `MIN_ZONE` if it is thinner, without leaving `0.0..=1.0`.
fn grow_axis(start: &mut f64, end: &mut f64) {
    if *end - *start >= MIN_ZONE {
        return;
    }
    *end = (*start + MIN_ZONE).min(1.0);
    if *end - *start < MIN_ZONE {
        *start = (*end - MIN_ZONE).max(0.0);
    }
}

/// A layout ready to use: built-in layouts are converted, custom ones are read
/// from the configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLayout {
    pub id: String,
    pub name: String,
    pub zones: Vec<ZoneRect>,
}

impl ResolvedLayout {
    pub fn from_builtin(layout: &Layout) -> Self {
        let zones = layout
            .zones
            .iter()
            .map(|(x, y, w, h)| {
                ZoneRect::new(
                    *x as f64 / layout.columns as f64,
                    *y as f64 / layout.rows as f64,
                    *w as f64 / layout.columns as f64,
                    *h as f64 / layout.rows as f64,
                )
            })
            .collect();
        Self {
            id: layout.id.to_string(),
            name: layout.name.to_string(),
            zones,
        }
    }

    pub fn zone_count(&self) -> usize {
        self.zones.len()
    }
}

/// Why a set of zones cannot be saved. One message per problem, so the editor
/// can show all of them at once.
pub fn validate(zones: &[ZoneRect]) -> Vec<String> {
    let mut problems = Vec::new();

    if zones.is_empty() {
        problems.push("a layout needs at least one zone".to_string());
        return problems;
    }

    for (index, zone) in zones.iter().enumerate() {
        let number = index + 1;
        if !zone.x.is_finite()
            || !zone.y.is_finite()
            || !zone.w.is_finite()
            || !zone.h.is_finite()
        {
            problems.push(format!("zone {number} has a non-finite coordinate"));
            continue;
        }
        if zone.w < MIN_ZONE || zone.h < MIN_ZONE {
            problems.push(format!(
                "zone {number} is smaller than {:.0}% of the area",
                MIN_ZONE * 100.0
            ));
        }
        if zone.x < -EPSILON
            || zone.y < -EPSILON
            || zone.right() > 1.0 + EPSILON
            || zone.bottom() > 1.0 + EPSILON
        {
            problems.push(format!("zone {number} leaves the work area"));
        }
    }

    for first in 0..zones.len() {
        for second in (first + 1)..zones.len() {
            if zones[first].intersects(&zones[second]) {
                problems.push(format!(
                    "zones {} and {} overlap",
                    first + 1,
                    second + 1
                ));
            }
        }
    }

    problems
}

/// `My Wide Layout` → `my-wide-layout`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------- configuration

fn zone_value(zone: &ZoneRect) -> toml::Value {
    let round = |value: f64| (value * 10_000.0).round() / 10_000.0;
    let mut table = toml::Table::new();
    table.insert("x".into(), toml::Value::Float(round(zone.x)));
    table.insert("y".into(), toml::Value::Float(round(zone.y)));
    table.insert("w".into(), toml::Value::Float(round(zone.w)));
    table.insert("h".into(), toml::Value::Float(round(zone.h)));
    toml::Value::Table(table)
}

fn zone_from_value(value: &toml::Value) -> Option<ZoneRect> {
    let table = value.as_table()?;
    let number = |key: &str| -> Option<f64> {
        let value = table.get(key)?;
        value.as_float().or_else(|| value.as_integer().map(|i| i as f64))
    };
    let zone = ZoneRect {
        x: number("x")?,
        y: number("y")?,
        w: number("w")?,
        h: number("h")?,
    };
    (zone.x.is_finite() && zone.y.is_finite() && zone.w.is_finite() && zone.h.is_finite())
        .then_some(zone)
}

/// Every custom layout in the configuration. A layout that no longer validates —
/// hand-edited into overlapping zones, say — is skipped with a note rather than
/// silently producing windows on top of each other.
pub fn custom_layouts(config: &Config) -> Vec<ResolvedLayout> {
    let module = config.module("fancy-zones");
    let Some(custom) = module.options.get("custom").and_then(|value| value.as_table()) else {
        return Vec::new();
    };

    let mut layouts = Vec::new();
    for (id, value) in custom {
        let Some(entry) = value.as_table() else {
            continue;
        };
        let Some(raw) = entry.get("zones").and_then(|value| value.as_array()) else {
            continue;
        };
        let zones: Vec<ZoneRect> = raw.iter().filter_map(zone_from_value).collect();
        if zones.is_empty() {
            eprintln!("htlx: custom layout `{id}` has no usable zones; ignoring it");
            continue;
        }
        if !validate(&zones).is_empty() {
            eprintln!(
                "htlx: custom layout `{id}` is invalid (overlapping or outside the area); ignoring it"
            );
            continue;
        }
        let name = entry
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or(id)
            .to_string();
        layouts.push(ResolvedLayout {
            id: id.clone(),
            name,
            zones,
        });
    }
    layouts.sort_by(|a, b| a.id.cmp(&b.id));
    layouts
}

/// A layout by id, built-in or custom.
pub fn resolve(config: &Config, id: &str) -> Option<ResolvedLayout> {
    if let Some(builtin) = find(id) {
        return Some(ResolvedLayout::from_builtin(builtin));
    }
    custom_layouts(config)
        .into_iter()
        .find(|layout| layout.id == id)
}

/// The layout that applies to a monitor: its per-monitor choice if it has one,
/// otherwise the module's default.
pub fn active_layout(config: &Config, monitor: Option<&str>) -> ResolvedLayout {
    let module = config.module("fancy-zones");
    let per_monitor = monitor
        .and_then(|name| {
            module
                .options
                .get("layouts")
                .and_then(|value| value.as_table())
                .and_then(|table| table.get(name))
                .and_then(|value| value.as_str())
                .map(str::to_string)
        });
    let id = per_monitor.unwrap_or_else(|| module.str_or("layout", "columns-2"));
    resolve(config, &id).unwrap_or_else(|| ResolvedLayout::from_builtin(&LAYOUTS[0]))
}

/// Store a layout under `name` and make it the layout for `monitor`.
///
/// Refuses anything the validator rejects, and refuses to shadow a built-in id.
/// The caller saves the configuration; this only edits it in memory.
pub fn save_custom(
    config: &mut Config,
    name: &str,
    monitor: &str,
    zones: &[ZoneRect],
) -> Result<String> {
    let problems = validate(zones);
    if !problems.is_empty() {
        bail!(
            "this layout cannot be saved:\n  {}",
            problems.join("\n  ")
        );
    }

    let id = slug(name);
    if id.is_empty() {
        bail!("`{name}` has no letters or digits to build a layout name from");
    }
    if find(&id).is_some() {
        bail!("`{id}` is the name of a built-in layout; choose another name");
    }

    let mut entry = toml::Table::new();
    entry.insert("name".into(), toml::Value::String(name.trim().to_string()));
    entry.insert(
        "zones".into(),
        toml::Value::Array(zones.iter().map(zone_value).collect()),
    );

    let mut custom = config
        .module("fancy-zones")
        .options
        .get("custom")
        .and_then(|value| value.as_table())
        .cloned()
        .unwrap_or_default();
    custom.insert(id.clone(), toml::Value::Table(entry));
    config.set_option("fancy-zones", "custom", toml::Value::Table(custom));

    let mut layouts = config
        .module("fancy-zones")
        .options
        .get("layouts")
        .and_then(|value| value.as_table())
        .cloned()
        .unwrap_or_default();
    layouts.insert(monitor.to_string(), toml::Value::String(id.clone()));
    config.set_option("fancy-zones", "layouts", toml::Value::Table(layouts));

    Ok(id)
}

// ---------------------------------------------------------------- monitor maths

/// Zone rectangles for a monitor's work area, in logical pixels.
pub fn zone_rects(area: Rect, layout: &ResolvedLayout, gap: f64) -> Vec<Rect> {
    layout
        .zones
        .iter()
        .map(|zone| {
            let rect = zone.to_pixels(area);
            if gap > 0.0 {
                rect.inset(gap / 2.0)
            } else {
                rect
            }
        })
        .collect()
}

/// Index of the zone that contains a point, strictly: a drop outside every zone
/// has no target, unlike [`snap_target`] which falls back to the nearest centre.
pub fn zone_at(zones: &[Rect], point: (f64, f64)) -> Option<usize> {
    zones
        .iter()
        .position(|zone| zone.contains(point.0, point.1))
}

/// Index of the zone under a point, or the zone whose centre is nearest.
pub fn snap_target(zones: &[Rect], point: (f64, f64)) -> Option<usize> {
    if zones.is_empty() {
        return None;
    }
    if let Some(index) = zones
        .iter()
        .position(|zone| zone.contains(point.0, point.1))
    {
        return Some(index);
    }
    zones
        .iter()
        .enumerate()
        .map(|(index, zone)| {
            let (cx, cy) = zone.center();
            let distance = (cx - point.0).powi(2) + (cy - point.1).powi(2);
            (index, distance)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Screen pixels → fractions of the work area.
pub fn to_fraction(point: (f64, f64), area: Rect) -> (f64, f64) {
    let width = area.w.max(1.0);
    let height = area.h.max(1.0);
    (
        ((point.0 - area.x) / width).clamp(0.0, 1.0),
        ((point.1 - area.y) / height).clamp(0.0, 1.0),
    )
}

/// The editor's grid rows, following the monitor's shape so cells stay square.
pub fn grid_rows(area: Rect) -> u32 {
    let ratio = if area.w > 0.0 {
        area.h / area.w
    } else {
        0.625
    };
    ((GRID_COLUMNS as f64 * ratio).round() as i64).clamp(4, 24) as u32
}

/// Snap to the nearest value in `candidates` when it is within `tolerance`.
pub fn snap(value: f64, candidates: &[f64], tolerance: f64) -> f64 {
    let mut best = value;
    let mut best_distance = tolerance;
    for candidate in candidates {
        let distance = (value - candidate).abs();
        if distance < best_distance {
            best_distance = distance;
            best = *candidate;
        }
    }
    best.clamp(0.0, 1.0)
}

/// Which part of a zone the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// On an edge or corner: drag to resize.
    Edge { index: usize, edge: Edge },
    /// Inside a zone: drag to move it.
    Inside(usize),
    /// On empty space: drag to draw a new zone.
    Empty,
}

/// Hit-test in fractional space. `threshold` is the grab distance on each axis,
/// expressed in fractions (the caller converts from pixels).
pub fn hit_test(zones: &[ZoneRect], point: (f64, f64), threshold: (f64, f64)) -> Hit {
    for (index, zone) in zones.iter().enumerate().rev() {
        let within_x = point.0 >= zone.x - threshold.0 && point.0 <= zone.right() + threshold.0;
        let within_y = point.1 >= zone.y - threshold.1 && point.1 <= zone.bottom() + threshold.1;
        if !(within_x && within_y) {
            continue;
        }

        let near_left = (point.0 - zone.x).abs() <= threshold.0;
        let near_right = (point.0 - zone.right()).abs() <= threshold.0;
        let near_top = (point.1 - zone.y).abs() <= threshold.1;
        let near_bottom = (point.1 - zone.bottom()).abs() <= threshold.1;

        let edge = match (near_left, near_right, near_top, near_bottom) {
            (true, _, true, _) => Some(Edge::TopLeft),
            (_, true, true, _) => Some(Edge::TopRight),
            (true, _, _, true) => Some(Edge::BottomLeft),
            (_, true, _, true) => Some(Edge::BottomRight),
            (true, _, _, _) => Some(Edge::Left),
            (_, true, _, _) => Some(Edge::Right),
            (_, _, true, _) => Some(Edge::Top),
            (_, _, _, true) => Some(Edge::Bottom),
            _ => None,
        };
        if let Some(edge) = edge {
            return Hit::Edge { index, edge };
        }
        if zone.contains(point) {
            return Hit::Inside(index);
        }
    }
    Hit::Empty
}

/// Move a zone by a delta, keeping it inside the area.
pub fn move_zone(zone: &ZoneRect, delta: (f64, f64)) -> ZoneRect {
    ZoneRect {
        x: (zone.x + delta.0).clamp(0.0, (1.0 - zone.w).max(0.0)),
        y: (zone.y + delta.1).clamp(0.0, (1.0 - zone.h).max(0.0)),
        w: zone.w,
        h: zone.h,
    }
}

/// Drag one edge or corner to a point; the opposite side stays put.
pub fn resize_zone(zone: &ZoneRect, edge: Edge, point: (f64, f64)) -> ZoneRect {
    let mut left = zone.x;
    let mut top = zone.y;
    let mut right = zone.right();
    let mut bottom = zone.bottom();

    match edge {
        Edge::Left | Edge::TopLeft | Edge::BottomLeft => left = point.0,
        Edge::Right | Edge::TopRight | Edge::BottomRight => right = point.0,
        Edge::Top | Edge::Bottom => {}
    }
    match edge {
        Edge::Top | Edge::TopLeft | Edge::TopRight => top = point.1,
        Edge::Bottom | Edge::BottomLeft | Edge::BottomRight => bottom = point.1,
        Edge::Left | Edge::Right => {}
    }

    ZoneRect::from_corners(left, top, right, bottom)
}

/// The zone a press-and-drag describes.
pub fn zone_from_drag(from: (f64, f64), to: (f64, f64)) -> ZoneRect {
    ZoneRect::from_corners(from.0, from.1, to.0, to.1)
}

// ---------------------------------------------------------------- actions

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Show the layout over the focused monitor and snap on click.
    Pick,
    Send(usize),
    Next,
    Prev,
    List,
    /// Store a layout as the default for this monitor.
    Use(String),
    /// Open the editor and save the result as a named custom layout.
    Edit {
        /// Skip the name dialog when the caller already knows the name.
        name: Option<String>,
        /// Start from this layout instead of the monitor's current one.
        from: Option<String>,
    },
    /// Follow one window's drag, highlight the zone under the pointer and snap on
    /// drop. Started by the daemon when the modifier is held.
    DragSnap { address: String },
    /// Save the tiled windows on the focused monitor as a custom layout.
    Capture,
    /// Put one window in a zone for a window rule. Started by the daemon once
    /// the window is mapped.
    Place {
        address: String,
        /// 1-based, as `send N` counts.
        zone: usize,
        /// The layout the rule names; the monitor's own when absent.
        layout: Option<String>,
    },
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    let module = ctx.module("fancy-zones");
    let gap = module.i64_or("gap", 8).max(0) as f64;

    match action {
        Action::List => list(ctx),
        Action::Use(id) => {
            let Some(layout) = resolve(&ctx.config, &id) else {
                bail!(
                    "no layout `{id}`: use one of {}",
                    known_ids(ctx).join(", ")
                );
            };
            let mut config = ctx.config.clone();
            config.set_option("fancy-zones", "layout", toml::Value::String(layout.id.clone()));
            config.save()?;
            println!("FancyZones now uses `{}` ({})", layout.id, layout.name);
            Ok(())
        }
        Action::Send(index) => {
            let hypr = ctx.hypr()?;
            let window = hypr
                .active_window()?
                .context("there is no focused window to move")?;
            let monitor = monitor_for_window(hypr, &window)?;
            let layout = active_layout(&ctx.config, Some(&monitor.name));
            let zones = zone_rects(monitor.work_area(), &layout, gap);
            let zone = zones.get(index).copied().with_context(|| {
                format!(
                    "`{}` has {} zones, not {}",
                    layout.id,
                    zones.len(),
                    index + 1
                )
            })?;
            apply(hypr, &window.address, zone)?;
            println!(
                "Moved {} to zone {} of {}",
                window.app(),
                index + 1,
                layout.id
            );
            Ok(())
        }
        Action::Next | Action::Prev => {
            let hypr = ctx.hypr()?;
            let window = hypr
                .active_window()?
                .context("there is no focused window to move")?;
            let monitor = monitor_for_window(hypr, &window)?;
            let layout = active_layout(&ctx.config, Some(&monitor.name));
            let zones = zone_rects(monitor.work_area(), &layout, gap);
            let (cx, cy) = window.rect().center();
            let current = snap_target(&zones, (cx, cy)).unwrap_or(0);
            let count = zones.len();
            let next = match action {
                Action::Next => (current + 1) % count,
                _ => (current + count - 1) % count,
            };
            apply(hypr, &window.address, zones[next])?;
            println!("Zone {}/{} ({})", next + 1, count, layout.id);
            Ok(())
        }
        Action::Pick => pick(ctx, gap),
        Action::Edit { name, from } => edit(ctx, gap, name, from),
        Action::Capture => capture(ctx),
        Action::DragSnap { address } => drag_snap(ctx, gap, &address),
        Action::Place {
            address,
            zone,
            layout,
        } => place(ctx, gap, &address, zone, layout.as_deref()),
    }
}

fn known_ids(ctx: &Ctx) -> Vec<String> {
    let mut ids: Vec<String> = LAYOUTS.iter().map(|layout| layout.id.to_string()).collect();
    ids.extend(
        custom_layouts(&ctx.config)
            .into_iter()
            .map(|layout| layout.id),
    );
    ids
}

fn list(ctx: &Ctx) -> Result<()> {
    let module = ctx.module("fancy-zones");
    let active = module.str_or("layout", "columns-2");

    println!("Built-in layouts:");
    for layout in LAYOUTS {
        let marker = if layout.id == active.as_str() { "*" } else { " " };
        println!("{marker} {:<14} {}", layout.id, layout.name);
    }

    println!();
    let customs = custom_layouts(&ctx.config);
    if customs.is_empty() {
        println!("Custom layouts: none. Create one with `htlx fancy-zones edit`.");
    } else {
        println!("Custom layouts:");
        for layout in &customs {
            let marker = if layout.id == active.as_str() { "*" } else { " " };
            println!(
                "{marker} {:<14} {} ({} zone(s))",
                layout.id,
                layout.name,
                layout.zone_count()
            );
        }
    }

    if let Some(table) = module
        .options
        .get("layouts")
        .and_then(|value| value.as_table())
    {
        if !table.is_empty() {
            println!();
            println!("Per monitor:");
            for (monitor, value) in table {
                if let Some(id) = value.as_str() {
                    println!("  {monitor:<12} {id}");
                }
            }
        }
    }
    Ok(())
}

fn monitor_for_window(hypr: &Hypr, window: &Window) -> Result<Monitor> {
    let monitors = hypr.monitors()?;
    monitors
        .iter()
        .find(|monitor| monitor.id == window.monitor)
        .or_else(|| monitors.iter().find(|monitor| monitor.focused))
        .or_else(|| monitors.first())
        .cloned()
        .context("Hyprland reports no monitor")
}

/// Float the window and place it in `zone`.
pub fn apply(hypr: &Hypr, address: &str, zone: Rect) -> Result<()> {
    let (x, y, w, h) = zone.round();
    let selector = format!("address:{address}");
    hypr.dispatch(&format!("setfloating {selector}"))
        .context("floating the window")?;
    hypr.dispatch(&format!("movewindowpixel exact {x} {y},{selector}"))
        .context("moving the window")?;
    hypr.dispatch(&format!("resizewindowpixel exact {w} {h},{selector}"))
        .context("resizing the window")?;
    Ok(())
}

/// Put one window in a zone for a window rule.
///
/// The daemon starts this once the window is mapped. The zone is the same one
/// `send` would pick for that window's monitor; a rule that names a zone the
/// layout does not have, or a layout that does not exist, is skipped with a
/// note and the window stays where Hyprland put it.
fn place(ctx: &Ctx, gap: f64, address: &str, zone: usize, layout: Option<&str>) -> Result<()> {
    let hypr = ctx.hypr()?;
    let Some(window) = hypr.window(address)? else {
        eprintln!("fancy-zones: window {address} closed before its rule could place it");
        return Ok(());
    };
    let monitor = monitor_for_window(hypr, &window)?;

    let resolved = match layout {
        Some(id) => match resolve(&ctx.config, id) {
            Some(layout) => layout,
            None => {
                eprintln!(
                    "fancy-zones: rule names layout `{id}`, which does not exist; left {} where it was",
                    window.app()
                );
                return Ok(());
            }
        },
        None => active_layout(&ctx.config, Some(&monitor.name)),
    };

    let zones = zone_rects(monitor.work_area(), &resolved, gap);
    let Some(rect) = zone
        .checked_sub(1)
        .and_then(|index| zones.get(index))
        .copied()
    else {
        eprintln!(
            "fancy-zones: rule names zone {zone}, but `{}` has {} zone(s); left {} where it was",
            resolved.id,
            zones.len(),
            window.app()
        );
        return Ok(());
    };

    apply(hypr, &window.address, rect)?;
    println!("Placed {} in zone {zone} of {}", window.app(), resolved.id);
    Ok(())
}

/// One window's geometry as a zone in fractions of the work area.
pub fn zone_from_window(area: Rect, window: &Window) -> Option<ZoneRect> {
    if area.w <= 0.0 || area.h <= 0.0 {
        return None;
    }
    let rect = window.rect();
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    Some(ZoneRect::new(
        (rect.x - area.x) / area.w,
        (rect.y - area.y) / area.h,
        rect.w / area.w,
        rect.h / area.h,
    ))
}

/// The zones the tiled windows describe, in the order they were given, and the
/// notes about the windows left out.
pub fn zones_from_windows(area: Rect, windows: &[Window]) -> (Vec<ZoneRect>, Vec<String>) {
    let mut zones: Vec<ZoneRect> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for window in windows {
        if window.floating {
            notes.push(format!("skipped {} (floating)", window.label()));
            continue;
        }
        let Some(zone) = zone_from_window(area, window) else {
            notes.push(format!("skipped {} (no geometry)", window.label()));
            continue;
        };
        if zones.iter().any(|existing| existing.intersects(&zone)) {
            notes.push(format!(
                "skipped {} (overlaps another window)",
                window.label()
            ));
            continue;
        }
        zones.push(zone);
    }
    (zones, notes)
}

/// Save the tiled windows on the focused monitor as a custom layout.
fn capture(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let windows: Vec<Window> = hypr
        .clients()?
        .into_iter()
        .filter(|window| window.monitor == monitor.id && window.mapped && !window.hidden)
        .collect();
    let (zones, notes) = zones_from_windows(monitor.work_area(), &windows);
    for note in &notes {
        eprintln!("fancy-zones: {note}");
    }
    if zones.is_empty() {
        println!("No tiled windows to capture on {}.", monitor.name);
        return Ok(());
    }

    let problems = validate(&zones);
    if !problems.is_empty() {
        bail!(
            "these windows cannot be saved as a layout:\n  {}",
            problems.join("\n  ")
        );
    }

    let layout_name = match ask_name(&monitor.name)? {
        Some(name) => name,
        None => {
            println!("Cancelled.");
            return Ok(());
        }
    };

    let mut config = ctx.config.clone();
    let id = save_custom(&mut config, &layout_name, &monitor.name, &zones)?;
    config.save()?;
    println!(
        "Saved `{id}` with {} zone(s) and made it the layout for {}.",
        zones.len(),
        monitor.name
    );
    println!("Use it anywhere with `htlx fancy-zones use {id}`.");
    ctx.notify(&format!("FancyZones: saved `{id}`"));
    Ok(())
}

fn pick(ctx: &Ctx, gap: f64) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let window = hypr
        .active_window()?
        .context("there is no focused window to move")?;
    let layout = active_layout(&ctx.config, Some(&monitor.name));
    let area = monitor.work_area();
    let zones = zone_rects(area, &layout, gap);
    let screenshot = capture::capture_monitor(&monitor).ok();
    let backdrop = screenshot.as_ref().map(|shot| shot.path.clone());
    let address = window.address.clone();
    let app = window.app().to_string();
    let hypr: Hypr = (*hypr).clone();

    let config = overlay::OverlayConfig {
        title: "HTLX FancyZones".into(),
            origin: (monitor.x as f64, monitor.y as f64),
        backdrop,
        crosshair: true,
        escape_cancels: true,
    };

    overlay::Overlay::new(config).run(move |event, scene, control| match event {
        overlay::Event::Ready | overlay::Event::Motion { .. } => {
            scene.clear();
            // Dim everything, then show the zones.
            scene.filled(area.x, area.y, area.w, area.h, Rgba::BLACK.with_alpha(0.35));
            for (index, zone) in zones.iter().enumerate() {
                let hovered =
                    matches!(event, overlay::Event::Motion { x, y } if zone.contains(*x, *y));
                let fill = if hovered {
                    Rgba::ACCENT.with_alpha(0.28)
                } else {
                    Rgba::BLACK.with_alpha(0.25)
                };
                scene.filled(zone.x, zone.y, zone.w, zone.h, fill);
                scene.outlined(
                    zone.x,
                    zone.y,
                    zone.w,
                    zone.h,
                    if hovered {
                        Rgba::ACCENT
                    } else {
                        Rgba::WHITE.with_alpha(0.6)
                    },
                    2.0,
                );
                let (cx, cy) = zone.center();
                scene.text(
                    cx,
                    cy + 20.0,
                    (index + 1).to_string(),
                    Rgba::WHITE,
                    40.0,
                    Align::Center,
                );
            }
            overlay::hints(
                scene,
                area.w,
                area.y + area.h,
                &format!("click a zone to place {app} · esc to cancel"),
            );
        }
        overlay::Event::Press { x, y, .. } => {
            if let Some(index) = snap_target(&zones, (*x, *y)) {
                match apply(&hypr, &address, zones[index]) {
                    Ok(()) => control.quit_ok(),
                    Err(err) => {
                        eprintln!("htlx: {err}");
                        control.quit_with(70);
                    }
                }
            }
        }
        overlay::Event::Key(key) => {
            if let Ok(zone_number) = key.parse::<usize>() {
                if zone_number >= 1 && zone_number <= zones.len() {
                    let _ = apply(&hypr, &address, zones[zone_number - 1]);
                    control.quit_ok();
                }
            }
        }
        _ => {}
    })?;

    Ok(())
}

// ---------------------------------------------------------------- drag to snap

/// How long the pointer must rest before a drag counts as finished.
///
/// Hyprland reports no mouse-button release to clients, so the drop is the
/// moment the window stops moving. Short enough to feel like a drop, long enough
/// that a pause to think does not trigger it.
const DROP_QUIET: Duration = Duration::from_millis(300);

/// No drag lasts longer than this; a session that does is abandoned so a stray
/// event cannot leave a highlight on screen.
const SESSION_LIMIT: Duration = Duration::from_secs(12);

struct DropState {
    zone: Option<usize>,
    /// When the last movement arrived.
    last_move: Instant,
    /// No move has arrived yet: the drag has started but the first event is
    /// still on its way, which must not look like a finished drag.
    moves: usize,
    started: Instant,
}

/// Follow a window while it is dragged: highlight the zone under the pointer and
/// snap the window into it when the drag comes to rest.
///
/// The daemon starts this because it is the process that can see the modifier
/// being held. Everything here is event-driven: a thread reads Hyprland's
/// `movewindow` events and reads the cursor position when one arrives, and the
/// overlay repaints from a timer that only drains what that thread produced.
fn drag_snap(ctx: &Ctx, gap: f64, address: &str) -> Result<()> {
    let module = ctx.module("fancy-zones");
    if !module.bool_or("snap_on_drag", false) {
        return Ok(());
    }

    let hypr = ctx.hypr()?;
    let Some(window) = hypr.window(address)? else {
        // The window closed between the daemon deciding to start and this
        // process running.
        return Ok(());
    };
    let monitor = monitor_for_window(hypr, &window)?;
    let layout = active_layout(&ctx.config, Some(&monitor.name));
    let area = monitor.work_area();
    let zones = zone_rects(area, &layout, gap);

    // The watcher thread blocks on the event socket; the overlay drains its
    // messages on a timer because a GTK callback must never block.
    let (sender, receiver) = std::sync::mpsc::channel::<Option<usize>>();
    {
        let hypr: Hypr = (*hypr).clone();
        let address = window.address.clone();
        let zones = zones.clone();
        std::thread::spawn(move || watch_drag(&hypr, &address, &zones, sender));
    }

    let state = Rc::new(RefCell::new(DropState {
        zone: None,
        last_move: Instant::now(),
        moves: 0,
        started: Instant::now(),
    }));
    let applied: Rc<std::cell::Cell<Option<usize>>> = Rc::new(std::cell::Cell::new(None));

    {
        let state = state.clone();
        let applied = applied.clone();
        let paint_zones = zones.clone();
        let paint_layout = layout.clone();

        overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX FancyZones drop".into(),
            origin: (monitor.x as f64, monitor.y as f64),
            // No backdrop: the dragged window must stay visible under the
            // highlight, so the overlay is transparent apart from the target.
            backdrop: None,
            crosshair: false,
            escape_cancels: true,
        })
        .tick_every(50, move |scene, control| {
            let mut state = state.borrow_mut();

            while let Ok(zone) = receiver.try_recv() {
                state.zone = zone;
                state.last_move = Instant::now();
                state.moves += 1;
            }

            // Only a drag that has actually moved can be dropped; otherwise the
            // first tick would end the session before it began.
            let rested = state.moves > 0 && state.last_move.elapsed() >= DROP_QUIET;
            let expired = state.started.elapsed() >= SESSION_LIMIT;
            if rested || expired {
                applied.set(if expired { None } else { state.zone });
                control.quit_ok();
            }

            draw_drop(scene, &paint_zones, &paint_layout, state.zone);
        })
        .run(|event, _scene, control| {
            if let overlay::Event::Key(key) = event {
                if key == "Escape" {
                    control.quit_with(1);
                }
            }
        })?;
    }

    let chosen = applied.get();
    match chosen.and_then(|index| zones.get(index).copied()) {
        Some(zone) => {
            apply(hypr, &window.address, zone)?;
            // Mapping the overlay took focus; give it back to the window the
            // user was dragging.
            let _ = hypr.dispatch(&format!("focuswindow address:{}", window.address));
            println!(
                "Snapped to zone {} of {}",
                chosen.unwrap_or(0) + 1,
                layout.id
            );
        }
        None => {
            let _ = hypr.dispatch(&format!("focuswindow address:{}", window.address));
        }
    }

    Ok(())
}

/// Read Hyprland's window-move events and report the zone under the pointer.
fn watch_drag(
    hypr: &Hypr,
    address: &str,
    zones: &[Rect],
    sender: std::sync::mpsc::Sender<Option<usize>>,
) {
    let Ok(mut stream) = htlx_hypr::EventStream::connect(hypr) else {
        return;
    };

    loop {
        let Some(event) = stream.next_event() else {
            return;
        };
        if !matches!(event.name.as_str(), "movewindow" | "movewindowv2") {
            continue;
        }
        // `movewindowv2` carries the address; the older `movewindow` does not,
        // so an unaddressed move is taken to belong to the window being dragged.
        let ours = event
            .address()
            .map(|candidate| htlx_hypr::client::addresses_equal(candidate, address))
            .unwrap_or(true);
        if !ours {
            continue;
        }

        let Ok(point) = hypr.cursor_pos() else {
            continue;
        };
        if sender.send(zone_at(zones, point)).is_err() {
            return;
        }
    }
}

/// The highlight: the target zone lit up, everything else left alone.
fn draw_drop(
    scene: &mut Scene,
    zones: &[Rect],
    layout: &ResolvedLayout,
    zone: Option<usize>,
) {
    scene.clear();
    let Some(rect) = zone.and_then(|index| zones.get(index)) else {
        return;
    };
    scene.filled(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        Rgba::ACCENT.with_alpha(0.16),
    );
    scene.outlined(rect.x, rect.y, rect.w, rect.h, Rgba::ACCENT, 3.0);
    scene.badge(
        rect.x + 14.0,
        rect.y + 14.0,
        format!("zone {} · {}", zone.unwrap_or(0) + 1, layout.name),
        14.0,
    );
}

// ---------------------------------------------------------------- the editor

/// What the pointer is doing in the editor.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// Drawing a new zone from a press point.
    Draw { index: usize, origin: (f64, f64) },
    /// Moving an existing zone.
    Move {
        index: usize,
        origin: (f64, f64),
        original: ZoneRect,
    },
    /// Dragging one edge or corner of an existing zone.
    Resize {
        index: usize,
        edge: Edge,
        original: ZoneRect,
    },
}

struct EditorState {
    zones: Vec<ZoneRect>,
    selected: Option<usize>,
    drag: Option<Drag>,
    cursor: (f64, f64),
    grid: bool,
    problems: Vec<String>,
}

impl EditorState {
    fn new(zones: Vec<ZoneRect>) -> Self {
        let problems = validate(&zones);
        Self {
            selected: if zones.is_empty() { None } else { Some(0) },
            zones,
            drag: None,
            cursor: (0.0, 0.0),
            grid: true,
            problems,
        }
    }

    fn refresh(&mut self) {
        self.problems = validate(&self.zones);
    }
}

fn edit(
    ctx: &Ctx,
    gap: f64,
    name: Option<String>,
    from: Option<String>,
) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let area = monitor.work_area();

    let starting = match &from {
        Some(id) => resolve(&ctx.config, id)
            .with_context(|| format!("no layout `{id}` to edit"))?
            .zones,
        None => active_layout(&ctx.config, Some(&monitor.name)).zones,
    };

    let Some(zones) = run_editor(&monitor, area, &starting, gap)? else {
        println!("Cancelled.");
        return Ok(());
    };

    let layout_name = match name {
        Some(name) => name,
        None => match ask_name(&monitor.name)? {
            Some(name) => name,
            None => {
                println!("Cancelled.");
                return Ok(());
            }
        },
    };

    let mut config = ctx.config.clone();
    let id = save_custom(&mut config, &layout_name, &monitor.name, &zones)?;
    config.save()?;

    println!(
        "Saved `{id}` and made it the layout for {}.",
        monitor.name
    );
    println!("Use it anywhere with `htlx fancy-zones use {id}`.");
    ctx.notify(&format!("FancyZones: saved `{id}`"));
    Ok(())
}

/// Fullscreen editor. Returns the zones when the user saves, `None` when they
/// cancel.
fn run_editor(
    monitor: &Monitor,
    area: Rect,
    initial: &[ZoneRect],
    gap: f64,
) -> Result<Option<Vec<ZoneRect>>> {
    let screenshot = capture::capture_monitor(monitor).ok();
    let backdrop = screenshot.as_ref().map(|shot| shot.path.clone());
    let columns = GRID_COLUMNS;
    let rows = grid_rows(area);

    let state = Rc::new(RefCell::new(EditorState::new(initial.to_vec())));
    let saved: Rc<RefCell<Option<Vec<ZoneRect>>>> = Rc::new(RefCell::new(None));
    let original = initial.to_vec();
    // A 10 px grab distance, expressed in the two axes' fractions.
    let threshold = (10.0 / area.w.max(1.0), 10.0 / area.h.max(1.0));

    let saved_for_editor = saved.clone();
    let code = overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX FancyZones editor".into(),
            origin: (monitor.x as f64, monitor.y as f64),
        backdrop,
        crosshair: true,
        escape_cancels: true,
    })
    .run(move |event, scene, control| {
        let mut editor = state.borrow_mut();

        match event {
            overlay::Event::Ready => {
                editor.cursor = area.center();
            }
            overlay::Event::Motion { x, y } => {
                editor.cursor = (*x, *y);
                apply_drag(&mut editor, area, columns, rows);
            }
            overlay::Event::Press { button, x, y } => {
                if *button != 1 {
                    return;
                }
                editor.cursor = (*x, *y);
                begin_drag(&mut editor, area, threshold);
            }
            overlay::Event::Release { button, .. } => {
                if *button != 1 {
                    return;
                }
                finish_drag(&mut editor);
            }
            overlay::Event::Key(key) => match key.as_str() {
                "s" | "Return" => {
                    editor.refresh();
                    if editor.problems.is_empty() {
                        *saved_for_editor.borrow_mut() = Some(editor.zones.clone());
                        control.quit_ok();
                    }
                }
                "d" | "Delete" | "BackSpace" => {
                    if let Some(index) = editor.selected {
                        if index < editor.zones.len() {
                            editor.zones.remove(index);
                            editor.selected = if editor.zones.is_empty() {
                                None
                            } else {
                                Some(index.min(editor.zones.len() - 1))
                            };
                            editor.refresh();
                        }
                    }
                }
                "Tab" => {
                    if !editor.zones.is_empty() {
                        let next = match editor.selected {
                            Some(index) => (index + 1) % editor.zones.len(),
                            None => 0,
                        };
                        editor.selected = Some(next);
                    }
                }
                "g" => editor.grid = !editor.grid,
                "r" => {
                    editor.zones = original.clone();
                    editor.selected = if original.is_empty() {
                        None
                    } else {
                        Some(0)
                    };
                    editor.refresh();
                }
                _ => {}
            },
            _ => {}
        }

        draw_editor(&editor, scene, area, gap, columns, rows);
    })?;

    if code != 0 {
        return Ok(None);
    }
    let result = saved.borrow().clone();
    Ok(result)
}

fn begin_drag(editor: &mut EditorState, area: Rect, threshold: (f64, f64)) {
    let point = to_fraction(editor.cursor, area);
    match hit_test(&editor.zones, point, threshold) {
        Hit::Edge { index, edge } => {
            editor.selected = Some(index);
            editor.drag = Some(Drag::Resize {
                index,
                edge,
                original: editor.zones[index],
            });
        }
        Hit::Inside(index) => {
            editor.selected = Some(index);
            editor.drag = Some(Drag::Move {
                index,
                origin: point,
                original: editor.zones[index],
            });
        }
        Hit::Empty => {
            // Draw from here. A zone is created immediately so the drag has
            // something to resize; `finish_drag` removes it if the user only
            // clicked.
            let zone = zone_from_drag(point, point);
            editor.zones.push(zone);
            let index = editor.zones.len() - 1;
            editor.selected = Some(index);
            editor.drag = Some(Drag::Draw {
                index,
                origin: point,
            });
        }
    }
    editor.refresh();
}

fn apply_drag(editor: &mut EditorState, area: Rect, columns: u32, rows: u32) {
    let Some(drag) = editor.drag else {
        return;
    };
    let cursor = to_fraction(editor.cursor, area);
    // Snap when the pointer is within about half a cell of a line.
    let tolerance_x = 0.6 / columns.max(1) as f64;
    let tolerance_y = 0.6 / rows.max(1) as f64;

    match drag {
        Drag::Draw { index, origin } => {
            let target = (
                snap(
                    cursor.0,
                    &axis_candidates(editor, columns, true, Some(index)),
                    tolerance_x,
                ),
                snap(
                    cursor.1,
                    &axis_candidates(editor, rows, false, Some(index)),
                    tolerance_y,
                ),
            );
            if let Some(zone) = editor.zones.get_mut(index) {
                *zone = zone_from_drag(origin, target);
            }
        }
        Drag::Move {
            index,
            origin,
            original,
        } => {
            let wanted = (
                original.x + (cursor.0 - origin.0),
                original.y + (cursor.1 - origin.1),
            );
            let snapped = (
                snap(
                    wanted.0,
                    &axis_candidates(editor, columns, true, Some(index)),
                    tolerance_x,
                ),
                snap(
                    wanted.1,
                    &axis_candidates(editor, rows, false, Some(index)),
                    tolerance_y,
                ),
            );
            let moved = move_zone(&original, (snapped.0 - original.x, snapped.1 - original.y));
            if let Some(zone) = editor.zones.get_mut(index) {
                *zone = moved;
            }
        }
        Drag::Resize {
            index,
            edge,
            original,
        } => {
            let target = (
                snap(
                    cursor.0,
                    &axis_candidates(editor, columns, true, Some(index)),
                    tolerance_x,
                ),
                snap(
                    cursor.1,
                    &axis_candidates(editor, rows, false, Some(index)),
                    tolerance_y,
                ),
            );
            if let Some(zone) = editor.zones.get_mut(index) {
                *zone = resize_zone(&original, edge, target);
            }
        }
    }
    editor.refresh();
}

fn finish_drag(editor: &mut EditorState) {
    if let Some(Drag::Draw { index, .. }) = editor.drag {
        // A click with no drag leaves a minimum-size zone; treat it as a
        // mis-click rather than a zone the user meant to create.
        let too_small = editor
            .zones
            .get(index)
            .map(|zone| zone.w <= MIN_ZONE + EPSILON && zone.h <= MIN_ZONE + EPSILON)
            .unwrap_or(false);
        if too_small {
            editor.zones.remove(index);
            editor.selected = if editor.zones.is_empty() {
                None
            } else {
                Some(index.saturating_sub(1).min(editor.zones.len() - 1))
            };
        }
    }
    editor.drag = None;
    editor.refresh();
}

/// Values an edge can snap to on one axis: the grid lines, and the edges of the
/// other zones.
fn axis_candidates(
    editor: &EditorState,
    divisions: u32,
    horizontal: bool,
    exclude: Option<usize>,
) -> Vec<f64> {
    let mut candidates = Vec::new();
    if editor.grid {
        let divisions = divisions.max(1);
        for step in 0..=divisions {
            candidates.push(step as f64 / divisions as f64);
        }
    }
    for (index, zone) in editor.zones.iter().enumerate() {
        if Some(index) == exclude {
            continue;
        }
        if horizontal {
            candidates.push(zone.x);
            candidates.push(zone.right());
        } else {
            candidates.push(zone.y);
            candidates.push(zone.bottom());
        }
    }
    candidates.push(0.0);
    candidates.push(1.0);
    candidates
}

fn draw_editor(
    editor: &EditorState,
    scene: &mut Scene,
    area: Rect,
    gap: f64,
    columns: u32,
    rows: u32,
) {
    scene.clear();
    scene.filled(area.x, area.y, area.w, area.h, Rgba::BLACK.with_alpha(0.45));

    if editor.grid {
        for step in 1..columns {
            let x = area.x + area.w * step as f64 / columns as f64;
            scene.line(
                vec![(x, area.y), (x, area.bottom())],
                Rgba::WHITE.with_alpha(0.10),
                1.0,
            );
        }
        for step in 1..rows {
            let y = area.y + area.h * step as f64 / rows as f64;
            scene.line(
                vec![(area.x, y), (area.right(), y)],
                Rgba::WHITE.with_alpha(0.10),
                1.0,
            );
        }
    }

    for (index, zone) in editor.zones.iter().enumerate() {
        let rect = zone.to_pixels(area);
        let rect = if gap > 0.0 { rect.inset(gap / 2.0) } else { rect };
        let selected = editor.selected == Some(index);

        scene.filled(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            if selected {
                Rgba::ACCENT.with_alpha(0.30)
            } else {
                Rgba::ACCENT.with_alpha(0.16)
            },
        );
        scene.outlined(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            if selected {
                Rgba::ACCENT
            } else {
                Rgba::WHITE.with_alpha(0.7)
            },
            if selected { 2.5 } else { 1.5 },
        );

        if selected {
            for (hx, hy) in [
                (rect.x, rect.y),
                (rect.right(), rect.y),
                (rect.x, rect.bottom()),
                (rect.right(), rect.bottom()),
            ] {
                scene.filled(hx - 5.0, hy - 5.0, 10.0, 10.0, Rgba::WHITE);
            }
            // A halo around the zone being dragged, so it reads as "moving".
            let dragging = match editor.drag {
                Some(Drag::Move { index: dragged, .. })
                | Some(Drag::Resize { index: dragged, .. })
                | Some(Drag::Draw { index: dragged, .. }) => dragged == index,
                None => false,
            };
            if dragging {
                scene.outlined(
                    rect.x - 2.0,
                    rect.y - 2.0,
                    rect.w + 4.0,
                    rect.h + 4.0,
                    Rgba::WHITE.with_alpha(0.5),
                    1.0,
                );
            }
        }

        scene.text(
            rect.x + 10.0,
            rect.y + 22.0,
            format!(
                "{}   {:.0}% × {:.0}%",
                index + 1,
                zone.w * 100.0,
                zone.h * 100.0
            ),
            Rgba::WHITE.with_alpha(0.88),
            13.0,
            Align::Left,
        );
    }

    if editor.problems.is_empty() {
        overlay::hints(
            scene,
            area.w,
            area.bottom(),
            "drag edges · tab · d delete · g grid · s save · esc cancel",
        );
    } else {
        let message = editor
            .problems
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        scene.badge(
            area.x + 16.0,
            area.bottom() - 88.0,
            message,
            14.0,
        );
        overlay::hints(
            scene,
            area.w,
            area.bottom(),
            "fix the highlighted problem to save · esc cancel",
        );
    }
}

/// Ask for the layout's name. `None` means the user cancelled.
fn ask_name(default: &str) -> Result<Option<String>> {
    use gtk::prelude::*;

    gtk::init().context("GTK could not open a display")?;

    let window = gtk::Window::builder()
        .title("Save layout")
        .default_width(420)
        .resizable(false)
        .build();

    let container = gtk::Box::new(gtk::Orientation::Vertical, 10);
    container.set_margin_top(16);
    container.set_margin_bottom(16);
    container.set_margin_start(16);
    container.set_margin_end(16);

    let label = gtk::Label::new(Some("Name this layout"));
    label.set_xalign(0.0);

    let entry = gtk::Entry::builder()
        .text(&default_suggestion(default))
        .placeholder_text("My layout")
        .build();

    let hint = gtk::Label::new(Some(
        "Saved to your configuration and made the layout for this monitor.",
    ));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.add_css_class("dim-label");

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let save = gtk::Button::with_label("Save");
    save.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&save);

    container.append(&label);
    container.append(&entry);
    container.append(&hint);
    container.append(&buttons);
    window.set_child(Some(&container));

    let result: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let main_loop = gtk::glib::MainLoop::new(None, false);

    let accept = {
        let entry = entry.clone();
        let result = result.clone();
        let window = window.clone();
        let main_loop = main_loop.clone();
        move || {
            let text = entry.text().to_string();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            *result.borrow_mut() = Some(trimmed.to_string());
            window.close();
            main_loop.quit();
        }
    };

    {
        let accept = accept.clone();
        save.connect_clicked(move |_| accept());
    }
    {
        let accept = accept.clone();
        entry.connect_activate(move |_| accept());
    }
    {
        let window = window.clone();
        let main_loop = main_loop.clone();
        cancel.connect_clicked(move |_| {
            window.close();
            main_loop.quit();
        });
    }

    let quitter = main_loop.clone();
    // close-request, not just destroy: the handlers above keep clones of the
    // window, so its destroy signal never fired and the process stayed running
    // after the window closed.
    {
        let quitter = quitter.clone();
        window.connect_close_request(move |_| {
            quitter.quit();
            gtk::glib::Propagation::Proceed
        });
    }
    window.connect_destroy(move |_| quitter.quit());

    window.present();
    entry.grab_focus();
    entry.select_region(0, -1);
    main_loop.run();

    let chosen = result.borrow().clone();
    Ok(chosen)
}

/// A starting name that will not collide with the layout the user just edited.
fn default_suggestion(monitor: &str) -> String {
    format!("{monitor} layout")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(x: f64, y: f64, w: f64, h: f64) -> ZoneRect {
        ZoneRect::new(x, y, w, h)
    }

    fn config_with_custom() -> Config {
        let mut config = Config::with_defaults();
        let zones = vec![zone(0.0, 0.0, 0.5, 1.0), zone(0.5, 0.0, 0.5, 1.0)];
        save_custom(&mut config, "Work", "eDP-1", &zones).unwrap();
        config
    }

    #[test]
    fn builtin_layouts_convert_to_the_same_pixels_as_before() {
        let area = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let columns = ResolvedLayout::from_builtin(find("columns-2").unwrap());
        assert_eq!(columns.zones[0], zone(0.0, 0.0, 0.5, 1.0));
        assert_eq!(columns.zones[1], zone(0.5, 0.0, 0.5, 1.0));

        let rects = zone_rects(area, &columns, 0.0);
        assert_eq!(rects[0], Rect::new(0.0, 0.0, 600.0, 800.0));
        assert_eq!(rects[1], Rect::new(600.0, 0.0, 600.0, 800.0));

        let grid = ResolvedLayout::from_builtin(find("grid-3x2").unwrap());
        let rects = zone_rects(area, &grid, 0.0);
        assert_eq!(rects.len(), 6);
        assert!((rects[5].w - 400.0).abs() < 0.001);
        assert!((rects[5].h - 400.0).abs() < 0.001);
    }

    #[test]
    fn every_builtin_is_well_formed_and_valid() {
        for layout in LAYOUTS {
            assert!(!layout.zones.is_empty(), "{} has no zones", layout.id);
            for (x, y, w, h) in layout.zones {
                assert!(*w > 0 && *h > 0, "{} has an empty zone", layout.id);
                assert!(
                    x + w <= layout.columns && y + h <= layout.rows,
                    "{} zone ({}, {}, {}, {}) leaves the {}x{} grid",
                    layout.id,
                    x,
                    y,
                    w,
                    h,
                    layout.columns,
                    layout.rows
                );
            }
            let resolved = ResolvedLayout::from_builtin(layout);
            assert!(
                validate(&resolved.zones).is_empty(),
                "{} does not validate: {:?}",
                layout.id,
                validate(&resolved.zones)
            );
        }
    }

    #[test]
    fn validation_accepts_a_tiling_layout_and_rejects_overlap() {
        let tiling = vec![zone(0.0, 0.0, 0.5, 1.0), zone(0.5, 0.0, 0.5, 1.0)];
        assert!(validate(&tiling).is_empty());

        let overlapping = vec![zone(0.0, 0.0, 0.6, 1.0), zone(0.5, 0.0, 0.5, 1.0)];
        let problems = validate(&overlapping);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("overlap"), "{problems:?}");
    }

    #[test]
    fn adjacent_zones_are_not_an_overlap() {
        // Sharing an edge exactly is what every tiling layout does.
        let grid = vec![
            zone(0.0, 0.0, 0.5, 0.5),
            zone(0.5, 0.0, 0.5, 0.5),
            zone(0.0, 0.5, 0.5, 0.5),
            zone(0.5, 0.5, 0.5, 0.5),
        ];
        assert!(validate(&grid).is_empty());
        assert!(!grid[0].intersects(&grid[1]));
    }

    #[test]
    fn validation_rejects_zones_outside_the_area() {
        let outside = vec![zone(0.8, 0.0, 0.5, 1.0)];
        let problems = validate(&outside);
        assert!(problems.iter().any(|p| p.contains("leaves the work area")), "{problems:?}");

        let negative = vec![zone(-0.1, 0.0, 0.5, 1.0)];
        assert!(!validate(&negative).is_empty());
    }

    #[test]
    fn validation_rejects_empty_and_tiny_zones() {
        assert!(validate(&[]).iter().any(|p| p.contains("at least one zone")));

        let tiny = vec![zone(0.0, 0.0, MIN_ZONE / 2.0, 1.0)];
        assert!(validate(&tiny).iter().any(|p| p.contains("smaller than")));
    }

    #[test]
    fn hit_test_separates_edges_insides_and_empty_space() {
        let zones = vec![zone(0.0, 0.0, 0.5, 1.0), zone(0.5, 0.0, 0.5, 1.0)];
        let threshold = (0.01, 0.01);

        assert_eq!(
            hit_test(&zones, (0.25, 0.5), threshold),
            Hit::Inside(0)
        );
        assert_eq!(hit_test(&zones, (0.75, 0.5), threshold), Hit::Inside(1));
        assert_eq!(
            hit_test(&zones, (0.0, 0.5), threshold),
            Hit::Edge {
                index: 0,
                edge: Edge::Left
            }
        );
        assert_eq!(
            hit_test(&zones, (1.0, 0.5), threshold),
            Hit::Edge {
                index: 1,
                edge: Edge::Right
            }
        );
        assert_eq!(
            hit_test(&zones, (0.0, 0.0), threshold),
            Hit::Edge {
                index: 0,
                edge: Edge::TopLeft
            }
        );
        // Outside every zone and away from any edge.
        assert_eq!(hit_test(&zones, (0.5, 1.5), threshold), Hit::Empty);
    }

    #[test]
    fn resizing_moves_only_the_dragged_edge() {
        let base = zone(0.2, 0.2, 0.4, 0.4);

        let right = resize_zone(&base, Edge::Right, (0.9, 0.5));
        assert!((right.x - 0.2).abs() < 1e-9, "left edge moved");
        assert!((right.w - 0.7).abs() < 1e-9);

        let top = resize_zone(&base, Edge::Top, (0.5, 0.05));
        assert!((top.y - 0.05).abs() < 1e-9);
        assert!((top.bottom() - 0.6).abs() < 1e-9, "bottom edge moved");
        assert!((top.h - 0.55).abs() < 1e-9);
    }

    #[test]
    fn dragging_an_edge_past_the_other_side_flips_rather_than_inverting() {
        let base = zone(0.2, 0.2, 0.4, 0.4);
        let flipped = resize_zone(&base, Edge::Left, (0.9, 0.4));
        assert!(flipped.x < flipped.right());
        // The old right edge became the new left one instead of inverting.
        assert!((flipped.x - 0.6).abs() < 1e-9, "x was {}", flipped.x);
        assert!((flipped.right() - 0.9).abs() < 1e-9);
        assert!(flipped.w >= MIN_ZONE);
    }

    #[test]
    fn moving_keeps_a_zone_inside_the_area() {
        let base = zone(0.1, 0.1, 0.3, 0.3);
        let moved = move_zone(&base, (0.2, 0.2));
        assert!((moved.x - 0.3).abs() < 1e-9);

        let clamped = move_zone(&base, (5.0, 5.0));
        assert!((clamped.right() - 1.0).abs() < 1e-9);
        assert!((clamped.bottom() - 1.0).abs() < 1e-9);

        let negative = move_zone(&base, (-5.0, -5.0));
        assert!((negative.x).abs() < 1e-9);
        assert!((negative.y).abs() < 1e-9);
    }

    #[test]
    fn dragging_creates_a_zone_in_any_direction() {
        let forwards = zone_from_drag((0.1, 0.1), (0.6, 0.5));
        let backwards = zone_from_drag((0.6, 0.5), (0.1, 0.1));
        assert_eq!(forwards, backwards);
        assert!((forwards.x - 0.1).abs() < 1e-9);
        assert!((forwards.w - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_tiny_zone_is_grown_to_the_minimum() {
        let zone = zone_from_drag((0.5, 0.5), (0.5, 0.5));
        assert!(zone.w >= MIN_ZONE - 1e-9);
        assert!(zone.h >= MIN_ZONE - 1e-9);
        assert!(zone.right() <= 1.0 + 1e-9);
    }

    #[test]
    fn snapping_prefers_grid_then_nearby_edges() {
        let candidates = vec![0.0, 0.25, 0.5, 0.75, 1.0];
        assert!((snap(0.26, &candidates, 0.05) - 0.25).abs() < 1e-9);
        // Too far away: left alone.
        assert!((snap(0.35, &candidates, 0.05) - 0.35).abs() < 1e-9);
        // Never escapes the area.
        assert!((snap(1.4, &candidates, 0.05) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn grid_rows_follow_the_monitor_shape() {
        assert_eq!(grid_rows(Rect::new(0.0, 0.0, 1200.0, 675.0)), 7);
        assert_eq!(grid_rows(Rect::new(0.0, 0.0, 100.0, 1000.0)), 24, "clamped");
        assert_eq!(grid_rows(Rect::new(0.0, 0.0, 0.0, 0.0)), 8, "a square fallback");
    }

    #[test]
    fn slugs_are_stable_and_safe() {
        assert_eq!(slug("My Wide Layout"), "my-wide-layout");
        assert_eq!(slug("  two/three  "), "two-three");
        assert_eq!(slug("A&B"), "a-b");
        assert_eq!(slug("???"), "");
        assert_eq!(slug("eDP-1"), "edp-1");
    }

    #[test]
    fn saving_stores_fractions_and_assigns_the_monitor() {
        let config = config_with_custom();
        let module = config.module("fancy-zones");

        let custom = module
            .options
            .get("custom")
            .and_then(|value| value.as_table())
            .expect("custom table");
        let entry = custom
            .get("work")
            .and_then(|value| value.as_table())
            .expect("work entry");
        assert_eq!(
            entry.get("name").and_then(|value| value.as_str()),
            Some("Work")
        );
        let zones = entry
            .get("zones")
            .and_then(|value| value.as_array())
            .expect("zones array");
        assert_eq!(zones.len(), 2);
        assert_eq!(
            zones[0]
                .get("w")
                .and_then(|value| value.as_float()),
            Some(0.5)
        );

        let layouts = module
            .options
            .get("layouts")
            .and_then(|value| value.as_table())
            .expect("layouts table");
        assert_eq!(
            layouts.get("eDP-1").and_then(|value| value.as_str()),
            Some("work")
        );
    }

    #[test]
    fn a_saved_layout_is_used_by_pick_and_by_name() {
        let config = config_with_custom();

        // The monitor the user edited uses it…
        let active = active_layout(&config, Some("eDP-1"));
        assert_eq!(active.id, "work");
        assert_eq!(active.zone_count(), 2);

        // …another monitor keeps the module default.
        let other = active_layout(&config, Some("HDMI-A-1"));
        assert_eq!(other.id, "columns-2");

        // …and an explicit `use` finds it too.
        let resolved = resolve(&config, "work").expect("custom layout resolves");
        assert_eq!(resolved.name, "Work");
        assert!(resolve(&config, "nope").is_none());
        assert!(resolve(&config, "columns-2").is_some(), "built-ins still resolve");
    }

    #[test]
    fn saving_twice_over_the_same_name_overwrites_it() {
        let mut config = config_with_custom();
        let wider = vec![zone(0.0, 0.0, 0.7, 1.0), zone(0.7, 0.0, 0.3, 1.0)];
        save_custom(&mut config, "Work", "eDP-1", &wider).unwrap();

        let layouts = custom_layouts(&config);
        assert_eq!(layouts.len(), 1);
        assert!((layouts[0].zones[0].w - 0.7).abs() < 1e-9);
    }

    #[test]
    fn saving_refuses_overlap_and_builtin_names() {
        let mut config = Config::with_defaults();
        let overlapping = vec![zone(0.0, 0.0, 0.6, 1.0), zone(0.5, 0.0, 0.5, 1.0)];
        let err = save_custom(&mut config, "Bad", "eDP-1", &overlapping)
            .unwrap_err()
            .to_string();
        assert!(err.contains("overlap"), "{err}");

        let inside = vec![zone(0.0, 0.0, 0.5, 1.0)];
        let err = save_custom(&mut config, "columns-2", "eDP-1", &inside)
            .unwrap_err()
            .to_string();
        assert!(err.contains("built-in"), "{err}");

        let err = save_custom(&mut config, "???", "eDP-1", &inside)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no letters or digits"), "{err}");
    }

    #[test]
    fn an_invalid_custom_layout_in_the_file_is_ignored() {
        let mut config = Config::with_defaults();
        let mut custom = toml::Table::new();
        let mut entry = toml::Table::new();
        entry.insert("name".into(), toml::Value::String("Broken".into()));
        entry.insert(
            "zones".into(),
            toml::Value::Array(vec![
                zone_value(&zone(0.0, 0.0, 0.8, 1.0)),
                zone_value(&zone(0.4, 0.0, 0.8, 1.0)),
            ]),
        );
        custom.insert("broken".into(), toml::Value::Table(entry));
        config.set_option("fancy-zones", "custom", toml::Value::Table(custom));

        assert!(custom_layouts(&config).is_empty());
        assert!(resolve(&config, "broken").is_none());
        // Falling back rather than handing Hyprland overlapping windows.
        assert_eq!(active_layout(&config, None).id, "columns-2");
    }

    #[test]
    fn zone_tables_round_trip_through_toml() {
        let original = zone(0.125, 0.25, 0.375, 0.5);
        let value = zone_value(&original);
        let back = zone_from_value(&value).unwrap();
        for (a, b) in [
            (original.x, back.x),
            (original.y, back.y),
            (original.w, back.w),
            (original.h, back.h),
        ] {
            assert!((a - b).abs() < 1e-9, "{original:?} != {back:?}");
        }
        // Integers in a hand-edited file still work.
        let mut table = toml::Table::new();
        table.insert("x".into(), toml::Value::Integer(0));
        table.insert("y".into(), toml::Value::Integer(0));
        table.insert("w".into(), toml::Value::Integer(1));
        table.insert("h".into(), toml::Value::Integer(1));
        assert!(zone_from_value(&toml::Value::Table(table)).is_some());
    }

    #[test]
    fn fractions_are_portable_across_monitors() {
        // The point of storing fractions: one saved layout fits a laptop panel
        // and an external display without being re-edited per resolution.
        let config = config_with_custom();
        let layout = active_layout(&config, Some("eDP-1"));

        let laptop = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let external = Rect::new(1920.0, 0.0, 2560.0, 1600.0);

        let small = zone_rects(laptop, &layout, 0.0);
        let large = zone_rects(external, &layout, 0.0);
        assert_eq!(small.len(), large.len());

        for (a, b) in small.iter().zip(large.iter()) {
            // Same position and size as a fraction of each work area.
            assert!(((a.x - laptop.x) / laptop.w - (b.x - external.x) / external.w).abs() < 1e-9);
            assert!((a.w / laptop.w - b.w / external.w).abs() < 1e-9);
        }
    }

    #[test]
    fn a_drop_targets_only_a_zone_that_contains_the_pointer() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let layout = ResolvedLayout::from_builtin(find("columns-2").unwrap());
        // The gap between the zones belongs to neither of them.
        let rects = zone_rects(area, &layout, 40.0);

        assert_eq!(zone_at(&rects, (100.0, 400.0)), Some(0));
        assert_eq!(zone_at(&rects, (900.0, 400.0)), Some(1));
        // In the gap: no target, where `snap_target` would pick the nearest.
        assert_eq!(zone_at(&rects, (500.0, 400.0)), None);
        assert!(snap_target(&rects, (500.0, 400.0)).is_some());
        // Outside the monitor entirely.
        assert_eq!(zone_at(&rects, (-20.0, 400.0)), None);
    }

    #[test]
    fn the_highlight_marks_the_target_zone_and_nothing_else() {
        let area = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let layout = ResolvedLayout::from_builtin(find("columns-3").unwrap());
        let rects = zone_rects(area, &layout, 0.0);

        let mut scene = Scene::new();
        draw_drop(&mut scene, &rects, &layout, Some(1));
        // One fill, one outline and one badge (fill + text).
        assert_eq!(scene.shapes.len(), 4, "{:?}", scene.shapes);

        let expected = rects[1];
        match &scene.shapes[0] {
            crate::scene::Shape::Rect { x, y, w, h, .. } => {
                assert!((x - expected.x).abs() < 1e-9);
                assert!((w - expected.w).abs() < 1e-9);
                assert!((y - expected.y).abs() < 1e-9);
                assert!((h - expected.h).abs() < 1e-9);
            }
            other => panic!("expected the zone fill, got {other:?}"),
        }

        // Outside every zone there is nothing to show.
        let mut empty = Scene::new();
        draw_drop(&mut empty, &rects, &layout, None);
        assert!(empty.is_empty());
    }

    #[test]
    fn snapping_a_layout_targets_the_zone_under_the_pointer() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let layout = ResolvedLayout::from_builtin(find("columns-2").unwrap());
        let rects = zone_rects(area, &layout, 0.0);
        assert_eq!(snap_target(&rects, (150.0, 50.0)), Some(0));
        assert_eq!(snap_target(&rects, (850.0, 50.0)), Some(1));
        assert_eq!(snap_target(&[], (0.0, 0.0)), None);
    }

    fn capture_window(name: &str, x: i64, y: i64, w: i64, h: i64) -> Window {
        Window {
            class: name.to_string(),
            at: [x, y],
            size: [w, h],
            mapped: true,
            ..Window::default()
        }
    }

    #[test]
    fn captured_windows_become_fractions_of_the_work_area() {
        // The work area starts below a 32 px bar: the bar is not part of a zone.
        let area = Rect::new(0.0, 32.0, 1200.0, 768.0);
        let left = capture_window("kitty", 0, 32, 600, 768);
        let zone = zone_from_window(area, &left).unwrap();
        assert!((zone.x).abs() < 1e-9);
        assert!((zone.y).abs() < 1e-9);
        assert!((zone.w - 0.5).abs() < 1e-9);
        assert!((zone.h - 1.0).abs() < 1e-9);

        let bottom_right = capture_window("firefox", 600, 416, 600, 384);
        let zone = zone_from_window(area, &bottom_right).unwrap();
        assert!((zone.x - 0.5).abs() < 1e-9);
        assert!((zone.y - 0.5).abs() < 1e-9);
        assert!((zone.w - 0.5).abs() < 1e-9);
        assert!((zone.h - 0.5).abs() < 1e-9);
    }

    #[test]
    fn capture_skips_floating_and_overlapping_windows_with_a_note() {
        let area = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let windows = vec![
            capture_window("left", 0, 0, 600, 800),
            capture_window("right", 600, 0, 600, 800),
            Window {
                floating: true,
                ..capture_window("float", 100, 100, 300, 200)
            },
            capture_window("overlap", 300, 0, 600, 800),
        ];
        let (zones, notes) = zones_from_windows(area, &windows);
        assert_eq!(zones.len(), 2, "{zones:?}");
        assert!((zones[0].w - 0.5).abs() < 1e-9);
        assert!((zones[1].x - 0.5).abs() < 1e-9);

        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("float"), "{notes:?}");
        assert!(notes[0].contains("floating"), "{notes:?}");
        assert!(notes[1].contains("overlap"), "{notes:?}");
        assert!(notes[1].contains("overlaps"), "{notes:?}");
    }

    #[test]
    fn captured_zones_validate_or_say_what_is_wrong() {
        let area = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let tiled = vec![
            capture_window("left", 0, 0, 600, 800),
            capture_window("right", 600, 0, 600, 800),
        ];
        let (zones, notes) = zones_from_windows(area, &tiled);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(validate(&zones).is_empty(), "{:?}", validate(&zones));

        // A window that pokes out of the work area fails validation, so the
        // capture refuses it rather than saving a broken layout.
        let outside = vec![capture_window("wide", 900, 0, 600, 800)];
        let (zones, _) = zones_from_windows(area, &outside);
        let problems = validate(&zones);
        assert!(!problems.is_empty());
        assert!(problems[0].contains("leaves the work area"), "{problems:?}");

        // Only floating windows leaves nothing to capture.
        let floating = vec![Window {
            floating: true,
            ..capture_window("float", 0, 0, 600, 800)
        }];
        let (zones, notes) = zones_from_windows(area, &floating);
        assert!(zones.is_empty());
        assert_eq!(notes.len(), 1);
    }
}
