//! Screen capture through `grim`, and the pixel arithmetic that overlays need.
//!
//! `grim` is the reference screencopy client on wlroots-family compositors and
//! ships with every Hyprland setup. Using it instead of a screencopy protocol
//! client keeps one less FFI surface in the build.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::{Rgba, RgbaImage};

use htlx_core::paths;
use htlx_core::util;
use htlx_hypr::{Monitor, Rect};

use crate::scene::Rgba as SceneColour;

/// A captured monitor at its native resolution.
#[derive(Debug)]
pub struct Capture {
    pub path: PathBuf,
    pub image: RgbaImage,
    pub monitor_name: String,
    pub region: Rect,
    /// Physical pixels per logical pixel (2.0 on a HiDPI screen).
    pub scale: f64,
}

// The PNG is only needed while the overlay that shows it is open; without this
// every colour pick, ruler and guide left a full-screen capture in the cache.
// Only a file `capture_monitor` wrote is removed: a capture built any other way
// (the tests point theirs at /dev/null, and CI runs as root) is left alone.
impl Drop for Capture {
    fn drop(&mut self) {
        if is_own_capture_file(&self.path) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn is_own_capture_file(path: &Path) -> bool {
    let named_like_ours = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("capture-") && name.ends_with(".png"));
    named_like_ours && path.parent() == Some(paths::cache_dir().as_path())
}

impl Capture {
    pub fn width(&self) -> u32 {
        self.image.width()
    }

    pub fn height(&self) -> u32 {
        self.image.height()
    }

    /// Sample the pixel under a logical monitor coordinate.
    pub fn pixel_at(&self, x: f64, y: f64) -> Option<SceneColour> {
        let px = ((x - self.region.x) * self.scale).floor();
        let py = ((y - self.region.y) * self.scale).floor();
        if px < 0.0 || py < 0.0 || px >= self.image.width() as f64 || py >= self.image.height() as f64 {
            return None;
        }
        let pixel = self.image.get_pixel(px as u32, py as u32);
        Some(SceneColour::from_rgb8([pixel[0], pixel[1], pixel[2]]))
    }

    /// A `(2n+1)×(2n+1)` neighbourhood of pixels around a logical coordinate,
    /// for the colour picker's magnifier.
    pub fn neighbourhood(
        &self,
        x: f64,
        y: f64,
        radius: i32,
    ) -> Vec<(f64, f64, SceneColour)> {
        let mut out = Vec::new();
        let centre_x = ((x - self.region.x) * self.scale).floor() as i32;
        let centre_y = ((y - self.region.y) * self.scale).floor() as i32;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let px = centre_x + dx;
                let py = centre_y + dy;
                if px < 0 || py < 0 || px >= self.image.width() as i32 || py >= self.image.height() as i32
                {
                    continue;
                }
                let pixel = self.image.get_pixel(px as u32, py as u32);
                out.push((
                    dx as f64,
                    dy as f64,
                    SceneColour::from_rgb8([pixel[0], pixel[1], pixel[2]]),
                ));
            }
        }
        out
    }

    /// Crop a logical rectangle out of the capture.
    pub fn crop(&self, rect: Rect) -> RgbaImage {
        let left = ((rect.x - self.region.x) * self.scale).round().max(0.0) as u32;
        let top = ((rect.y - self.region.y) * self.scale).round().max(0.0) as u32;
        let width = (rect.w * self.scale).round().max(1.0) as u32;
        let height = (rect.h * self.scale).round().max(1.0) as u32;
        let width = width.min(self.image.width().saturating_sub(left)).max(1);
        let height = height.min(self.image.height().saturating_sub(top)).max(1);
        image::imageops::crop_imm(&self.image, left, top, width, height).to_image()
    }
}

/// Capture the focused monitor, writing the PNG next to the other cache files.
pub fn capture_monitor(monitor: &Monitor) -> Result<Capture> {
    util::require_tool("grim", "grim")?;
    let path = paths::cache_file(&format!("capture-{}.png", util::timestamp()));
    let output = std::process::Command::new("grim")
        .arg("-o")
        .arg(&monitor.name)
        .arg(&path)
        .output()
        .context("running grim — is it installed?")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "grim could not capture {}: {}",
            monitor.name,
            stderr.trim()
        );
    }
    let image = image::open(&path)
        .with_context(|| format!("decoding the capture {}", path.display()))?
        .to_rgba8();
    let scale = if monitor.width > 0 {
        image.width() as f64 / monitor.width as f64
    } else {
        monitor.scale()
    };
    Ok(Capture {
        path,
        image,
        monitor_name: monitor.name.clone(),
        region: monitor.rect(),
        scale,
    })
}

/// Capture an arbitrary logical region to a PNG, for OCR and annotations.
pub fn capture_region(rect: Rect) -> Result<PathBuf> {
    util::require_tool("grim", "grim")?;
    let path = paths::cache_file(&format!("region-{}.png", util::timestamp()));
    let geometry = format!(
        "{},{} {}x{}",
        rect.x.round() as i64,
        rect.y.round() as i64,
        rect.w.round().max(1.0) as i64,
        rect.h.round().max(1.0) as i64
    );
    let output = std::process::Command::new("grim")
        .arg("-g")
        .arg(&geometry)
        .arg(&path)
        .output()
        .context("running grim — is it installed?")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("grim could not capture {geometry}: {}", stderr.trim());
    }
    Ok(path)
}

/// Write an image where the user can find it, returning the path.
pub fn save_to_pictures(image: &RgbaImage, stem: &str) -> Result<PathBuf> {
    let dir = paths::pictures_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{stem}-{}.png", util::timestamp()));
    image
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Luminance of a pixel, for edge detection.
pub fn luminance(pixel: &Rgba<u8>) -> f64 {
    0.2126 * pixel[0] as f64 + 0.7152 * pixel[1] as f64 + 0.0722 * pixel[2] as f64
}

/// Strongest gradient along one axis within `radius` of `(x, y)`, in logical
/// coordinates. The screen ruler uses this to snap to window borders and image
/// edges instead of stopping at an arbitrary pixel.
pub fn snap_axis(
    image: &RgbaImage,
    x: i32,
    y: i32,
    axis: char,
    radius: i32,
    threshold: f64,
) -> Option<i32> {
    let width = image.width() as i32;
    let height = image.height() as i32;
    let at = |px: i32, py: i32| -> f64 {
        if px < 0 || py < 0 || px >= width || py >= height {
            return 0.0;
        }
        luminance(image.get_pixel(px as u32, py as u32))
    };

    let mut best: Option<(f64, i32, i32)> = None;
    for offset in -radius..=radius {
        let delta = match axis {
            'x' => (at(x + offset + 1, y) - at(x + offset - 1, y)).abs(),
            _ => (at(x, y + offset + 1) - at(x, y + offset - 1)).abs(),
        };
        if delta < threshold {
            continue;
        }
        let position = match axis {
            'x' => x + offset,
            _ => y + offset,
        };
        let candidate = (delta, position, offset.abs());
        best = match best {
            // Strongest edge wins; on a tie the one nearest the pointer does.
            Some(current)
                if current.0 > delta || (current.0 == delta && current.2 <= offset.abs()) =>
            {
                Some(current)
            }
            _ => Some(candidate),
        };
    }
    best.map(|(_, position, _)| position)
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_capture_only_removes_its_own_cache_file() {
        assert!(!is_own_capture_file(Path::new("/dev/null")));
        assert!(!is_own_capture_file(&paths::cache_dir().join("notes.txt")));
        assert!(is_own_capture_file(&paths::cache_file("capture-20261220-120000.png")));
        let outside = std::env::temp_dir().join(format!("capture-{}.png", std::process::id()));
        std::fs::write(&outside, b"x").unwrap();
        drop(Capture {
            path: outside.clone(),
            image: RgbaImage::new(1, 1),
            monitor_name: "test".into(),
            region: Rect::new(0.0, 0.0, 1.0, 1.0),
            scale: 1.0,
        });
        assert!(outside.exists(), "a file outside the cache must survive");
        let _ = std::fs::remove_file(outside);
    }

    fn capture_from(image: RgbaImage, region: Rect, scale: f64) -> Capture {
        Capture {
            path: PathBuf::from("/dev/null"),
            image,
            monitor_name: "test".into(),
            region,
            scale,
        }
    }

    #[test]
    fn pixel_lookup_respects_the_monitor_origin_and_scale() {
        let mut image = RgbaImage::new(4, 4);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.put_pixel(3, 3, Rgba([0, 0, 255, 255]));
        let capture = capture_from(image, Rect::new(100.0, 50.0, 2.0, 2.0), 2.0);

        assert_eq!(
            capture.pixel_at(100.0, 50.0).unwrap().to_hex(),
            "#ff0000",
            "logical origin maps to the first pixel"
        );
        assert_eq!(capture.pixel_at(101.5, 51.5).unwrap().to_hex(), "#0000ff");
        assert!(capture.pixel_at(99.0, 50.0).is_none(), "outside the monitor");
        assert!(capture.pixel_at(102.0, 50.0).is_none());
    }

    #[test]
    fn neighbourhood_is_square_and_includes_the_centre() {
        let image = RgbaImage::from_fn(10, 10, |x, y| {
            Rgba([x as u8 * 20, y as u8 * 20, 0, 255])
        });
        let capture = capture_from(image, Rect::new(0.0, 0.0, 10.0, 10.0), 1.0);
        let pixels = capture.neighbourhood(5.5, 5.5, 1);
        assert_eq!(pixels.len(), 9);
        assert!(pixels.iter().any(|(dx, dy, _)| *dx == 0.0 && *dy == 0.0));

        // Clipped at the corner rather than panicking.
        let corner = capture.neighbourhood(0.0, 0.0, 1);
        assert_eq!(corner.len(), 4);
    }

    #[test]
    fn crop_maps_logical_rectangles_to_pixels() {
        let image = RgbaImage::from_fn(20, 20, |x, _| Rgba([x as u8, 0, 0, 255]));
        let capture = capture_from(image, Rect::new(0.0, 0.0, 20.0, 20.0), 1.0);
        let cropped = capture.crop(Rect::new(5.0, 5.0, 4.0, 4.0));
        assert_eq!(cropped.width(), 4);
        assert_eq!(cropped.height(), 4);
        assert_eq!(cropped.get_pixel(0, 0)[0], 5);
    }

    #[test]
    fn crop_clamps_to_the_image() {
        let image = RgbaImage::new(20, 20);
        let capture = capture_from(image, Rect::new(0.0, 0.0, 20.0, 20.0), 1.0);
        let cropped = capture.crop(Rect::new(18.0, 18.0, 50.0, 50.0));
        assert!(cropped.width() <= 2 && cropped.height() <= 2);
    }

    #[test]
    fn snapping_finds_a_strong_vertical_edge() {
        let mut image = RgbaImage::new(40, 20);
        for (x, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = if x < 20 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255, 255, 255, 255])
            };
        }
        // Pointer four pixels to the left of a strong black-to-white edge.
        let found = snap_axis(&image, 18, 10, 'x', 6, 20.0).unwrap();
        assert!((19..=20).contains(&found), "snapped to {found}");
    }

    #[test]
    fn snapping_returns_none_on_a_flat_image() {
        let image = RgbaImage::from_pixel(20, 20, Rgba([128, 128, 128, 255]));
        assert!(snap_axis(&image, 10, 10, 'x', 4, 20.0).is_none());
    }

    #[test]
    fn capture_reports_the_missing_tool() {
        if util::which("grim") {
            return;
        }
        let monitor = Monitor::default();
        let err = capture_monitor(&monitor).unwrap_err();
        assert!(err.to_string().contains("grim"), "{err}");
    }
}
