//! Color Picker.
//!
//! Freeze the screen, magnify under the pointer, and read the pixel under the
//! crosshair in every notation people ask for. The magnifier is a grid of solid
//! squares painted from the capture, so it is exact at any zoom level and needs
//! no image blitting.

use anyhow::{Context, Result};

use htlx_core::util;

use crate::scene::Rgba;
use crate::{capture, clipboard, overlay, Ctx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Hex,
    Rgb,
    Hsl,
    Hsv,
    Cmyk,
}

impl Format {
    pub fn parse(text: &str) -> Option<Format> {
        match text.to_ascii_lowercase().as_str() {
            "hex" => Some(Format::Hex),
            "rgb" => Some(Format::Rgb),
            "hsl" => Some(Format::Hsl),
            "hsv" | "hsb" => Some(Format::Hsv),
            "cmyk" => Some(Format::Cmyk),
            _ => None,
        }
    }
}

/// Every representation, for the overlay panel.
pub fn all_formats(rgb: [u8; 3]) -> Vec<(Format, String)> {
    vec![
        (Format::Hex, format_hex(rgb)),
        (Format::Rgb, format_rgb(rgb)),
        (Format::Hsl, format_hsl(rgb)),
        (Format::Hsv, format_hsv(rgb)),
        (Format::Cmyk, format_cmyk(rgb)),
    ]
}

pub fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]).to_uppercase()
}

pub fn format_rgb(rgb: [u8; 3]) -> String {
    format!("rgb({}, {}, {})", rgb[0], rgb[1], rgb[2])
}

pub fn to_hsl(rgb: [u8; 3]) -> (f64, f64, f64) {
    let r = rgb[0] as f64 / 255.0;
    let g = rgb[1] as f64 / 255.0;
    let b = rgb[2] as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    if delta < f64::EPSILON {
        return (0.0, 0.0, lightness * 100.0);
    }
    let saturation = if lightness > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let hue = if (max - r).abs() < f64::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } * 60.0;
    (hue, saturation * 100.0, lightness * 100.0)
}

pub fn format_hsl(rgb: [u8; 3]) -> String {
    let (hue, saturation, lightness) = to_hsl(rgb);
    format!(
        "hsl({:.0}, {:.0}%, {:.0}%)",
        hue, saturation, lightness
    )
}

pub fn to_hsv(rgb: [u8; 3]) -> (f64, f64, f64) {
    let r = rgb[0] as f64 / 255.0;
    let g = rgb[1] as f64 / 255.0;
    let b = rgb[2] as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let value = max;
    let saturation = if max < f64::EPSILON { 0.0 } else { delta / max };
    let hue = if delta < f64::EPSILON {
        0.0
    } else if (max - r).abs() < f64::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } * 60.0;
    (hue, saturation * 100.0, value * 100.0)
}

pub fn format_hsv(rgb: [u8; 3]) -> String {
    let (hue, saturation, value) = to_hsv(rgb);
    format!("hsv({:.0}, {:.0}%, {:.0}%)", hue, saturation, value)
}

pub fn to_cmyk(rgb: [u8; 3]) -> (f64, f64, f64, f64) {
    let r = rgb[0] as f64 / 255.0;
    let g = rgb[1] as f64 / 255.0;
    let b = rgb[2] as f64 / 255.0;
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 - f64::EPSILON {
        return (0.0, 0.0, 0.0, 100.0);
    }
    (
        (1.0 - r - k) / (1.0 - k) * 100.0,
        (1.0 - g - k) / (1.0 - k) * 100.0,
        (1.0 - b - k) / (1.0 - k) * 100.0,
        k * 100.0,
    )
}

pub fn format_cmyk(rgb: [u8; 3]) -> String {
    let (c, m, y, k) = to_cmyk(rgb);
    format!("cmyk({:.0}%, {:.0}%, {:.0}%, {:.0}%)", c, m, y, k)
}

pub struct Options {
    pub format: Format,
    /// Skip the overlay and sample one point, for scripts.
    pub point: Option<(f64, f64)>,
    pub copy: bool,
}

pub fn run(ctx: &Ctx, options: Options) -> Result<()> {
    let hypr = ctx.hypr()?;

    if let Some((x, y)) = options.point {
        let monitor = hypr
            .monitors()?
            .into_iter()
            .find(|monitor| monitor.rect().contains(x, y))
            .context("that point is not on any monitor")?;
        let shot = capture::capture_monitor(&monitor)?;
        let colour = shot
            .pixel_at(x, y)
            .context("that point could not be sampled")?;
        return emit(ctx, &options, [to_u8(colour.r), to_u8(colour.g), to_u8(colour.b)]);
    }

    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor)?;
    let area = monitor.rect();
    let module = ctx.module("color-picker");
    let magnifier = module.bool_or("magnifier", true);
    let zoom = module.i64_or("magnifier_zoom", 12).clamp(4, 32) as f64;
    let hover: std::rc::Rc<std::cell::Cell<(f64, f64)>> =
        std::rc::Rc::new(std::cell::Cell::new(area.center()));
    let result: std::rc::Rc<std::cell::Cell<Option<[u8; 3]>>> =
        std::rc::Rc::new(std::cell::Cell::new(None));

    {
        let hover = hover.clone();
        let result = result.clone();
        let backdrop = shot.path.clone();

        let code = overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX Color Picker".into(),
            origin: (monitor.x as f64, monitor.y as f64),
            backdrop: Some(backdrop),
            crosshair: true,
            ..Default::default()
        })
        .run(move |event, scene, control| {
            match event {
                overlay::Event::Motion { x, y } => hover.set((*x, *y)),
                overlay::Event::Press { x, y, .. } => {
                    if let Some(colour) = shot.pixel_at(*x, *y) {
                        result.set(Some([to_u8(colour.r), to_u8(colour.g), to_u8(colour.b)]));
                    }
                    control.quit_ok();
                    return;
                }
                overlay::Event::Key(key) => {
                    if matches!(key.as_str(), "Return" | "c" | "space") {
                        let (x, y) = hover.get();
                        if let Some(colour) = shot.pixel_at(x, y) {
                            result.set(Some([to_u8(colour.r), to_u8(colour.g), to_u8(colour.b)]));
                            control.quit_ok();
                        }
                    }
                    return;
                }
                _ => {}
            }

            let (x, y) = hover.get();
            let sample = shot.pixel_at(x, y).unwrap_or(Rgba::BLACK);
            let rgb = [to_u8(sample.r), to_u8(sample.g), to_u8(sample.b)];

            scene.clear();
            // Panel with every notation, kept on the side away from the pointer.
            let panel_w = 330.0;
            let panel_x = if x > area.x + area.w / 2.0 {
                area.x + 24.0
            } else {
                area.x + area.w - panel_w - 24.0
            };
            let panel_y = area.y + 24.0;
            scene.filled(panel_x, panel_y, panel_w, 208.0, Rgba::PANEL);
            scene.filled(panel_x, panel_y, panel_w, 56.0, sample);
            scene.text(
                panel_x + 16.0,
                panel_y + 36.0,
                format_hex(rgb),
                if is_dark(rgb) { Rgba::WHITE } else { Rgba::BLACK },
                24.0,
                crate::scene::Align::Left,
            );
            let mut cursor = panel_y + 84.0;
            for (format, text) in all_formats(rgb) {
                if format == Format::Hex {
                    continue;
                }
                scene.text(
                    panel_x + 16.0,
                    cursor,
                    text,
                    Rgba::WHITE.with_alpha(0.9),
                    16.0,
                    crate::scene::Align::Left,
                );
                cursor += 24.0;
            }
            scene.text(
                panel_x + panel_w - 16.0,
                panel_y + 150.0,
                format!("{}, {}", x.round(), y.round()),
                Rgba::WHITE.with_alpha(0.45),
                13.0,
                crate::scene::Align::Right,
            );

            if magnifier {
                let radius = 9;
                let pixels = shot.neighbourhood(x, y, radius);
                let side = (radius as f64 * 2.0 + 1.0) * zoom;
                let mx = if panel_x > area.x + area.w / 2.0 {
                    panel_x - side - 24.0
                } else {
                    panel_x + panel_w + 24.0
                };
                let my = panel_y;
                scene.filled(
                    mx - 6.0,
                    my - 6.0,
                    side + 12.0,
                    side + 12.0,
                    Rgba::BLACK.with_alpha(0.75),
                );
                scene.pixel_magnifier(&pixels, mx + side / 2.0, my + side / 2.0, zoom, (0.0, 0.0));
                scene.outlined(
                    mx + side / 2.0 - zoom / 2.0 - 1.0,
                    my + side / 2.0 - zoom / 2.0 - 1.0,
                    zoom + 2.0,
                    zoom + 2.0,
                    Rgba::ACCENT,
                    2.0,
                );
            }

            overlay::hints(
                scene,
                area.w,
                area.y + area.h,
                "click or Enter to copy · esc to cancel",
            );
        })?;

        if code != 0 {
            println!("Cancelled.");
            return Ok(());
        }
    }

    match result.get() {
        Some(rgb) => emit(ctx, &options, rgb),
        None => Ok(()),
    }
}

fn emit(ctx: &Ctx, options: &Options, rgb: [u8; 3]) -> Result<()> {
    let text = match options.format {
        Format::Hex => format_hex(rgb),
        Format::Rgb => format_rgb(rgb),
        Format::Hsl => format_hsl(rgb),
        Format::Hsv => format_hsv(rgb),
        Format::Cmyk => format_cmyk(rgb),
    };
    if options.copy {
        clipboard::copy(&text)?;
        ctx.notify(&format!("Copied {text}"));
    }
    println!("{text}");
    append_history(&text)?;
    Ok(())
}

fn append_history(text: &str) -> Result<()> {
    use std::io::Write;
    let path = htlx_core::paths::cache_file("color-history.txt");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    writeln!(file, "{} {text}", util::human_time())?;
    Ok(())
}

pub fn to_u8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn is_dark(rgb: [u8; 3]) -> bool {
    // Rec. 709 luma; 0.45 keeps white text on mid grey.
    let luma = (0.2126 * rgb[0] as f64 + 0.7152 * rgb[1] as f64 + 0.0722 * rgb[2] as f64) / 255.0;
    luma < 0.45
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_rgb_formats() {
        assert_eq!(format_hex([255, 128, 0]), "#FF8000");
        assert_eq!(format_rgb([255, 128, 0]), "rgb(255, 128, 0)");
    }

    #[test]
    fn hsl_matches_known_values() {
        assert_eq!(format_hsl([255, 0, 0]), "hsl(0, 100%, 50%)");
        assert_eq!(format_hsl([0, 255, 0]), "hsl(120, 100%, 50%)");
        assert_eq!(format_hsl([0, 0, 255]), "hsl(240, 100%, 50%)");
        assert_eq!(format_hsl([255, 255, 255]), "hsl(0, 0%, 100%)");
        assert_eq!(format_hsl([0, 0, 0]), "hsl(0, 0%, 0%)");
    }

    #[test]
    fn hsv_matches_known_values() {
        assert_eq!(format_hsv([255, 0, 0]), "hsv(0, 100%, 100%)");
        assert_eq!(format_hsv([0, 0, 0]), "hsv(0, 0%, 0%)");
        assert_eq!(format_hsv([128, 128, 128]), "hsv(0, 0%, 50%)");
    }

    #[test]
    fn cmyk_matches_known_values() {
        assert_eq!(format_cmyk([0, 0, 0]), "cmyk(0%, 0%, 0%, 100%)");
        assert_eq!(format_cmyk([255, 255, 255]), "cmyk(0%, 0%, 0%, 0%)");
        assert_eq!(format_cmyk([255, 0, 0]), "cmyk(0%, 100%, 100%, 0%)");
    }

    #[test]
    fn all_formats_lists_five_notations() {
        let formats = all_formats([18, 52, 86]);
        assert_eq!(formats.len(), 5);
        assert_eq!(formats[0].1, "#123456");
    }

    #[test]
    fn format_parsing_accepts_aliases() {
        assert_eq!(Format::parse("HEX"), Some(Format::Hex));
        assert_eq!(Format::parse("hsb"), Some(Format::Hsv));
        assert_eq!(Format::parse("nope"), None);
    }

    #[test]
    fn darkness_heuristic() {
        assert!(is_dark([0, 0, 0]));
        assert!(!is_dark([255, 255, 255]));
        assert!(is_dark([18, 52, 86]), "a navy panel takes white text");
    }
}
