//! Text Extractor.
//!
//! Select a region, run OCR on it, put the text on the clipboard. The capture
//! comes from the frozen screenshot the overlay already holds, so the result
//! matches exactly what the user framed.

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use htlx_hypr::Rect;

use htlx_core::util;

use crate::scene::Rgba;
use crate::{capture, clipboard, overlay, Ctx};

pub struct Options {
    /// Tesseract language pack, e.g. `eng`, `deu`, `eng+deu`.
    pub language: String,
    pub copy: bool,
    /// Print as well as copy.
    pub stdout: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            language: "eng".into(),
            copy: true,
            stdout: true,
        }
    }
}

/// Run tesseract over a PNG and return the text.
pub fn ocr_file(path: &std::path::Path, language: &str) -> Result<String> {
    util::require_tool("tesseract", "tesseract")?;
    let text = util::run(
        "tesseract",
        &[
            &path.to_string_lossy(),
            "stdout",
            "-l",
            language,
            "--psm",
            "6",
        ],
    )
    .context("running tesseract")?;
    Ok(text.trim_end().to_string())
}

/// The rectangle between two points, in any drag direction.
pub fn rect_from(a: (f64, f64), b: (f64, f64)) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

pub fn run(ctx: &Ctx, options: Options) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor)?;
    let area = monitor.rect();
    let backdrop = shot.path.clone();

    let state = Rc::new(RefCell::new((None::<(f64, f64)>, area.center())));
    let selection = Rc::new(RefCell::new(None::<Rect>));

    {
        let state = state.clone();
        let selection = selection.clone();

        overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX Text Extractor".into(),
            origin: (monitor.x as f64, monitor.y as f64),
            backdrop: Some(backdrop),
            crosshair: true,
            ..Default::default()
        })
        .run(move |event, scene, control| {
            match event {
                overlay::Event::Press { x, y, .. } => {
                    *state.borrow_mut() = (Some((*x, *y)), (*x, *y));
                }
                overlay::Event::Motion { x, y } => {
                    state.borrow_mut().1 = (*x, *y);
                }
                overlay::Event::Release { .. } => {
                    let (start, end) = *state.borrow();
                    if let Some(start) = start {
                        let rect = rect_from(start, end);
                        if rect.w >= 8.0 && rect.h >= 8.0 {
                            *selection.borrow_mut() = Some(rect);
                            control.quit_ok();
                            return;
                        }
                    }
                }
                _ => {}
            }

            let (start, current) = *state.borrow();
            scene.clear();
            scene.filled(area.x, area.y, area.w, area.h, Rgba::BLACK.with_alpha(0.35));
            if let Some(start) = start {
                let rect = rect_from(start, current);
                draw_selection(scene, rect);
            }
            overlay::hints(
                scene,
                area.w,
                area.bottom(),
                "drag over text · esc to cancel",
            );
        })?;
    }

    let Some(rect) = *selection.borrow() else {
        return Ok(());
    };

    // Crop from the frozen capture: exactly the pixels the user framed.
    let cropped = shot.crop(rect);
    let path = htlx_core::paths::cache_file(&format!("ocr-{}.png", util::timestamp()));
    cropped
        .save(&path)
        .with_context(|| format!("writing {}", path.display()))?;

    let text = ocr_file(&path, &options.language)?;
    if text.trim().is_empty() {
        bail!("no text was recognised in that region");
    }

    if options.copy {
        clipboard::copy(&text)?;
        ctx.notify(&format!("Copied {} characters", text.chars().count()));
    }
    if options.stdout {
        println!("{text}");
    }
    Ok(())
}

/// Draw a selection rectangle with its size, shared with ZoomIt's region mode.
pub fn draw_selection(scene: &mut crate::scene::Scene, rect: Rect) {
    scene.outlined(rect.x, rect.y, rect.w, rect.h, Rgba::ACCENT, 2.0);
    let label = format!("{} × {}", rect.w.round(), rect.h.round());
    let badge_y = if rect.y > 30.0 {
        rect.y - 28.0
    } else {
        rect.y + 4.0
    };
    scene.badge(rect.x, badge_y, label, 12.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_are_normalised_from_any_direction() {
        assert_eq!(
            rect_from((100.0, 50.0), (40.0, 90.0)),
            Rect::new(40.0, 50.0, 60.0, 40.0)
        );
        assert_eq!(
            rect_from((4.0, 4.0), (10.0, 2.0)),
            Rect::new(4.0, 2.0, 6.0, 2.0)
        );
    }

    #[test]
    fn a_click_without_drag_is_not_a_selection() {
        let rect = rect_from((10.0, 10.0), (12.0, 11.0));
        assert!(rect.w < 8.0 || rect.h < 8.0);
    }

    #[test]
    fn missing_tesseract_is_reported_by_name() {
        if util::which("tesseract") {
            return;
        }
        let err = ocr_file(std::path::Path::new("/dev/null"), "eng").unwrap_err();
        assert!(err.to_string().contains("tesseract"), "{err}");
    }
}
