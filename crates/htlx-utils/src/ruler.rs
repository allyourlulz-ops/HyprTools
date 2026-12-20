//! Screen Ruler.
//!
//! Drag between two points and read the distance. Each end snaps to the
//! strongest luminance edge within a few pixels, which is what makes measuring
//! a gap or a border accurate instead of "close enough".

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Result;

use htlx_hypr::Rect;

use crate::capture::{self, Capture};
use crate::scene::Rgba;
use crate::{clipboard, overlay, Ctx};

/// Snap a logical point to the nearest strong edge, in the same coordinate
/// space the overlay uses.
pub fn snap_point(shot: &Capture, x: f64, y: f64, radius_px: i32, threshold: f64) -> (f64, f64) {
    let px = ((x - shot.region.x) * shot.scale).round() as i32;
    let py = ((y - shot.region.y) * shot.scale).round() as i32;
    let snapped_x = capture::snap_axis(&shot.image, px, py, 'x', radius_px, threshold)
        .map(|value| shot.region.x + value as f64 / shot.scale)
        .unwrap_or(x);
    let snapped_y = capture::snap_axis(&shot.image, px, py, 'y', radius_px, threshold)
        .map(|value| shot.region.y + value as f64 / shot.scale)
        .unwrap_or(y);
    (snapped_x, snapped_y)
}

/// Horizontal size, vertical size, distance and angle between two points.
pub fn measure(from: (f64, f64), to: (f64, f64)) -> (f64, f64, f64, f64) {
    let dx = (to.0 - from.0).abs();
    let dy = (to.1 - from.1).abs();
    let distance = (dx * dx + dy * dy).sqrt();
    let angle = (to.1 - from.1).atan2(to.0 - from.0).to_degrees();
    (dx, dy, distance, angle)
}

/// The rectangle a drag describes.
pub fn span(from: (f64, f64), to: (f64, f64)) -> Rect {
    Rect::new(
        from.0.min(to.0),
        from.1.min(to.1),
        (from.0 - to.0).abs(),
        (from.1 - to.1).abs(),
    )
}

pub struct Options {
    pub copy: bool,
    pub snap_radius: i32,
    pub snap_threshold: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            copy: false,
            snap_radius: 8,
            snap_threshold: 24.0,
        }
    }
}

pub fn run(ctx: &Ctx, options: Options) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor)?;
    let area: Rect = monitor.rect();
    let backdrop = shot.path.clone();
    let radius = options.snap_radius;
    let threshold = options.snap_threshold;

    let state = Rc::new(RefCell::new((None::<(f64, f64)>, area.center())));
    let measurement = Rc::new(RefCell::new(String::new()));

    {
        let state = state.clone();
        let measurement = measurement.clone();

        let code = overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX Screen Ruler".into(),
            origin: (monitor.x as f64, monitor.y as f64),
            backdrop: Some(backdrop),
            crosshair: true,
            ..Default::default()
        })
        .run(move |event, scene, control| {
            match event {
                overlay::Event::Press { x, y, .. } => {
                    let snapped = snap_point(&shot, *x, *y, radius, threshold);
                    *state.borrow_mut() = (Some(snapped), snapped);
                }
                overlay::Event::Motion { x, y } => {
                    let snapped = snap_point(&shot, *x, *y, radius, threshold);
                    state.borrow_mut().1 = snapped;
                }
                overlay::Event::Key(key) => {
                    let text = measurement.borrow().clone();
                    if key == "c" && !text.is_empty() {
                        let _ = clipboard::copy(&text);
                        control.quit_ok();
                        return;
                    }
                }
                _ => {}
            }

            let (start, current) = *state.borrow();
            scene.clear();
            scene.filled(area.x, area.y, area.w, area.h, Rgba::BLACK.with_alpha(0.32));

            let Some(start) = start else {
                overlay::hints(
                    scene,
                    area.w,
                    area.bottom(),
                    "drag to measure · edges snap · esc to cancel",
                );
                return;
            };

            let rect = span(start, current);
            let (width, height, distance, angle) = measure(start, current);

            // The measured rectangle, left clear so the content inside it reads.
            scene.filled(rect.x, rect.y, rect.w, rect.h, Rgba::CLEAR);
            scene.outlined(rect.x, rect.y, rect.w, rect.h, Rgba::ACCENT, 1.5);
            scene.line(
                vec![(area.x, rect.y), (area.right(), rect.y)],
                Rgba::ACCENT.with_alpha(0.25),
                1.0,
            );
            scene.line(
                vec![(area.x, rect.bottom()), (area.right(), rect.bottom())],
                Rgba::ACCENT.with_alpha(0.25),
                1.0,
            );
            scene.line(
                vec![(rect.x, area.y), (rect.x, area.bottom())],
                Rgba::ACCENT.with_alpha(0.25),
                1.0,
            );
            scene.line(
                vec![(rect.right(), area.y), (rect.right(), area.bottom())],
                Rgba::ACCENT.with_alpha(0.25),
                1.0,
            );

            // The diagonal, and the readout pinned to the drag origin.
            scene.line(
                vec![start, current],
                Rgba::WHITE.with_alpha(0.7),
                1.0,
            );
            let summary = format!(
                "{width:.0} × {height:.0} px    diagonal {distance:.1} px    {angle:.1}°"
            );
            *measurement.borrow_mut() = format!(
                "{width:.0}x{height:.0} ({distance:.1}px diagonal, {angle:.1}°)"
            );

            let badge_x = (rect.x + 12.0).min(area.right() - 420.0).max(area.x + 8.0);
            let badge_y = if rect.y > 40.0 {
                rect.y - 30.0
            } else {
                rect.bottom() + 8.0
            };
            scene.badge(badge_x, badge_y, summary, 14.0);

            overlay::hints(
                scene,
                area.w,
                area.bottom(),
                "drag to measure · c to copy the size · esc to cancel",
            );
        })?;

        if code != 0 {
            return Ok(());
        }
    }

    let text = measurement.borrow().clone();
    if text.is_empty() {
        return Ok(());
    }
    if options.copy {
        clipboard::copy(&text)?;
        ctx.notify(&format!("Copied {text}"));
    }
    println!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_reports_width_height_distance_and_angle() {
        let (width, height, distance, angle) = measure((0.0, 0.0), (3.0, 4.0));
        assert!((width - 3.0).abs() < 0.001);
        assert!((height - 4.0).abs() < 0.001);
        assert!((distance - 5.0).abs() < 0.001);
        assert!((angle - 53.130102).abs() < 0.01);
    }

    #[test]
    fn measure_handles_negative_directions() {
        let (_, height, distance, angle) = measure((10.0, 10.0), (10.0, 5.0));
        assert!((height - 5.0).abs() < 0.001);
        assert!((distance - 5.0).abs() < 0.001);
        assert!((angle + 90.0).abs() < 0.001);
    }

    #[test]
    fn span_is_normalised_from_any_drag_direction() {
        assert_eq!(span((100.0, 50.0), (40.0, 90.0)), Rect::new(40.0, 50.0, 60.0, 40.0));
    }

    #[test]
    fn snap_point_uses_the_monitor_origin() {
        let mut image = image::RgbaImage::new(20, 20);
        for (x, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = if x < 10 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            };
        }
        let shot = Capture {
            path: std::path::PathBuf::from("/dev/null"),
            image,
            monitor_name: "test".into(),
            region: Rect::new(100.0, 100.0, 20.0, 20.0),
            scale: 1.0,
        };
        let (x, _) = snap_point(&shot, 107.0, 105.0, 5, 20.0);
        assert!((x - 109.0_f64).abs() < 2.0, "snapped x was {x}");
    }
}
