//! ZoomIt: zoom, annotate, record.
//!
//! Zoom and annotations work on a frozen capture, which is both faster and more
//! predictable than a live magnifier, and means the saved image is exactly what
//! was on screen. Annotations are rasterised into the PNG with a small
//! Bresenham-based painter so the output needs nothing else installed.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use image::{Rgba, RgbaImage};

use htlx_core::{paths, util};
use htlx_hypr::Rect;

use crate::scene::Rgba as Colour;
use crate::{capture, clipboard, overlay, Ctx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Zoom,
    Draw,
    Record,
    Stop,
    Status,
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    match action {
        Action::Zoom => zoom(ctx),
        Action::Draw => draw(ctx),
        Action::Record => record(ctx),
        Action::Stop => stop(),
        Action::Status => status(),
    }
}

fn pid_file() -> PathBuf {
    paths::runtime_dir().join("zoomit-record.pid")
}

fn status() -> Result<()> {
    let text = std::fs::read_to_string(pid_file()).ok();
    match text.and_then(|pid| pid.trim().parse::<i32>().ok()) {
        Some(pid) if unsafe { libc::kill(pid, 0) } == 0 => {
            println!("Recording (pid {pid}).");
        }
        _ => println!("Not recording."),
    }
    Ok(())
}

fn stop() -> Result<()> {
    let Some(pid) = std::fs::read_to_string(pid_file())
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
    else {
        println!("Not recording.");
        return Ok(());
    };
    // SIGINT lets wf-recorder finish the file instead of leaving it truncated.
    unsafe { libc::kill(pid, libc::SIGINT) };
    let _ = std::fs::remove_file(pid_file());
    println!("Recording stopped.");
    Ok(())
}

fn record(ctx: &Ctx) -> Result<()> {
    if util::read_pid_alive(&pid_file()) {
        bail!("already recording; `htlx zoomit stop` first");
    }
    util::require_tool("wf-recorder", "wf-recorder")?;
    let dir = paths::pictures_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let output = dir.join(format!("recording-{}.mp4", util::timestamp()));

    let child = std::process::Command::new("wf-recorder")
        .arg("-f")
        .arg(&output)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("starting wf-recorder")?;
    std::fs::write(pid_file(), child.id().to_string())?;
    println!("Recording to {}", output.display());
    println!("Stop with `htlx zoomit stop`.");
    ctx.notify("ZoomIt: recording");
    Ok(())
}

fn zoom(ctx: &Ctx) -> Result<()> {
    use gtk::prelude::*;

    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor)?;
    let area = monitor.rect();
    let module = ctx.module("zoomit");
    let step = module.f64_or("zoom_step", 0.5).max(0.1);
    let start = module.f64_or("zoom_start", 2.0).max(1.0);

    gtk::init().context("GTK could not open a display")?;
    let window = gtk::Window::builder()
        .title("HTLX ZoomIt")
        .decorated(false)
        .build();
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    // A focus widget, so Escape and +/- arrive without clicking first.
    picture.set_focusable(true);
    window.set_child(Some(&picture));

    let state = std::rc::Rc::new(std::cell::Cell::new((start, area.center())));

    // Render the visible window of the capture at the current zoom.
    //
    // The capture is moved into the closure and shared by cloning the Rc: the
    // GTK signal handlers need `'static`, so nothing here may borrow.
    let shot = std::rc::Rc::new(shot);
    let repaint: std::rc::Rc<dyn Fn()> = {
        let shot = shot.clone();
        let picture = picture.clone();
        let state = state.clone();
        std::rc::Rc::new(move || {
            let (factor, focus) = state.get();
            let visible_w = (area.w / factor).round().max(8.0);
            let visible_h = (area.h / factor).round().max(8.0);
            let rect = Rect::new(
                (focus.0 - visible_w / 2.0).clamp(area.x, area.right() - visible_w),
                (focus.1 - visible_h / 2.0).clamp(area.y, area.bottom() - visible_h),
                visible_w,
                visible_h,
            );
            let cropped = shot.crop(rect);
            // Hand the pixels to GTK directly. Encoding a PNG to disk and
            // decoding it again on every pointer motion made zooming stutter.
            let (width, height) = cropped.dimensions();
            let bytes = gtk::glib::Bytes::from_owned(cropped.into_raw());
            let texture = gtk::gdk::MemoryTexture::new(
                width as i32,
                height as i32,
                gtk::gdk::MemoryFormat::R8g8b8a8,
                &bytes,
                width as usize * 4,
            );
            picture.set_paintable(Some(&texture));
        })
    };
    repaint();

    let keys = gtk::EventControllerKey::new();
    let main_loop = gtk::glib::MainLoop::new(None, false);
    {
        let state = state.clone();
        let repaint = repaint.clone();
        let main_loop = main_loop.clone();
        keys.connect_key_pressed(move |_, keyval, _code, _state| {
            let name = keyval.name().map(|n| n.to_string()).unwrap_or_default();
            let (factor, focus) = state.get();
            match name.as_str() {
                "Escape" | "q" => {
                    main_loop.quit();
                }
                "plus" | "equal" | "KP_Add" => {
                    state.set(((factor + step).min(8.0), focus));
                    repaint();
                }
                "minus" | "KP_Subtract" => {
                    state.set(((factor - step).max(1.0), focus));
                    repaint();
                }
                _ => {}
            }
            gtk::glib::Propagation::Stop
        });
    }
    window.add_controller(keys);

    let motion = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        let repaint = repaint.clone();
        motion.connect_motion(move |_, x, y| {
            let (factor, _) = state.get();
            state.set((factor, (area.x + x, area.y + y)));
            repaint();
        });
    }
    window.add_controller(motion);

    let destroy = main_loop.clone();
    // close-request, not just destroy: the handlers above keep clones of the
    // window, so its destroy signal never fired and the process stayed running
    // after the window closed.
    {
        let destroy = destroy.clone();
        window.connect_close_request(move |_| {
            destroy.quit();
            gtk::glib::Propagation::Proceed
        });
    }
    window.connect_destroy(move |_| destroy.quit());
    window.present();
    window.fullscreen();
    picture.grab_focus();
    main_loop.run();
    let _ = &window;
    Ok(())
}

/// The annotation tool a press uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pen,
    Rect,
    Arrow,
}

/// One annotation on the frozen capture.
#[derive(Debug, Clone)]
enum Tool {
    Stroke {
        points: Vec<(f64, f64)>,
        colour: Colour,
        width: f64,
    },
    Rect {
        from: (f64, f64),
        to: (f64, f64),
        colour: Colour,
        width: f64,
    },
    Arrow {
        from: (f64, f64),
        to: (f64, f64),
        colour: Colour,
        width: f64,
    },
}

/// What has been drawn on the frozen capture, and the drag in progress.
struct Annotations {
    tools: Vec<Tool>,
    /// Where the current drag started; `None` between drags.
    press: Option<(f64, f64)>,
    tool: Kind,
    colour: Colour,
    width: f64,
}

impl Annotations {
    fn new(colour: Colour, width: f64) -> Self {
        Self {
            tools: Vec::new(),
            press: None,
            tool: Kind::Pen,
            colour,
            width,
        }
    }

    /// A press starts a shape with the current tool, colour and width.
    fn press(&mut self, x: f64, y: f64) {
        let colour = self.colour;
        let width = self.width;
        self.press = Some((x, y));
        self.tools.push(match self.tool {
            Kind::Pen => Tool::Stroke {
                points: vec![(x, y)],
                colour,
                width,
            },
            Kind::Rect => Tool::Rect {
                from: (x, y),
                to: (x, y),
                colour,
                width,
            },
            Kind::Arrow => Tool::Arrow {
                from: (x, y),
                to: (x, y),
                colour,
                width,
            },
        });
    }

    /// Motion grows the shape the press started: the pen collects points, the
    /// rectangle and the arrow move their far corner.
    fn motion(&mut self, x: f64, y: f64) {
        if self.press.is_none() {
            return;
        }
        match self.tools.last_mut() {
            Some(Tool::Stroke { points, .. }) => points.push((x, y)),
            Some(Tool::Rect { to, .. }) | Some(Tool::Arrow { to, .. }) => *to = (x, y),
            None => {}
        }
    }

    fn release(&mut self) {
        self.press = None;
    }

    /// Undo takes off the last shape, whatever its kind.
    fn undo(&mut self) {
        self.tools.pop();
    }
}

fn draw(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor)?;
    let area = monitor.rect();
    let scale = shot.scale;

    let palette = [
        Colour::DANGER,
        Colour::ACCENT,
        Colour::rgb(0.45, 0.85, 0.45),
        Colour::WHITE,
    ];
    let state = std::rc::Rc::new(std::cell::RefCell::new(Annotations::new(palette[0], 4.0)));
    let saved = std::rc::Rc::new(std::cell::Cell::new(None::<PathBuf>));

    {
        let state = state.clone();
        let saved_ref = saved.clone();
        let backdrop = shot.path.clone();

        let code = overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX ZoomIt — annotate".into(),
            origin: (monitor.x as f64, monitor.y as f64),
            backdrop: Some(backdrop),
            crosshair: true,
            ..Default::default()
        })
        .run(move |event, scene, control| {
            let mut guard = state.borrow_mut();
            match event {
                overlay::Event::Press { x, y, .. } => guard.press(*x, *y),
                overlay::Event::Motion { x, y } => guard.motion(*x, *y),
                overlay::Event::Release { .. } => guard.release(),
                overlay::Event::Key(key) => match key.as_str() {
                    "p" => guard.tool = Kind::Pen,
                    "r" => guard.tool = Kind::Rect,
                    "a" => guard.tool = Kind::Arrow,
                    "1" | "2" | "3" | "4" => {
                        let index = key.parse::<usize>().unwrap_or(1) - 1;
                        guard.colour = palette[index.min(palette.len() - 1)];
                    }
                    "u" => guard.undo(),
                    "bracketleft" => guard.width = (guard.width - 1.0).max(1.0),
                    "bracketright" => guard.width = (guard.width + 1.0).min(24.0),
                    "e" => guard.tools.clear(),
                    "s" | "c" | "Return" => {
                        let mut canvas = shot.image.clone();
                        for tool in &guard.tools {
                            match tool {
                                Tool::Stroke {
                                    points,
                                    colour,
                                    width,
                                } => {
                                    let scaled: Vec<(i32, i32)> = points
                                        .iter()
                                        .map(|(x, y)| to_pixel(&shot, *x, *y))
                                        .collect();
                                    draw_stroke(
                                        &mut canvas,
                                        &scaled,
                                        *colour,
                                        (*width * scale).round() as i32,
                                    );
                                }
                                Tool::Rect {
                                    from,
                                    to,
                                    colour,
                                    width,
                                } => draw_rect(
                                    &mut canvas,
                                    to_pixel(&shot, from.0, from.1),
                                    to_pixel(&shot, to.0, to.1),
                                    *colour,
                                    (*width * scale).round() as i32,
                                ),
                                Tool::Arrow {
                                    from,
                                    to,
                                    colour,
                                    width,
                                } => draw_arrow(
                                    &mut canvas,
                                    to_pixel(&shot, from.0, from.1),
                                    to_pixel(&shot, to.0, to.1),
                                    *colour,
                                    (*width * scale).round() as i32,
                                ),
                            }
                        }
                        match capture::save_to_pictures(&canvas, "annotation") {
                            Ok(path) => {
                                if key != "s" {
                                    let _ = clipboard::copy_file(&path, "image/png");
                                }
                                saved_ref.set(Some(path));
                                control.quit_ok();
                            }
                            Err(err) => {
                                eprintln!("htlx: {err}");
                                control.quit_with(70);
                            }
                        }
                    }
                    _ => {}
                },
                overlay::Event::Ready | overlay::Event::Scroll { .. } => {}
            }

            // Repaint everything.
            scene.clear();
            for tool in &guard.tools {
                match tool {
                    Tool::Stroke {
                        points,
                        colour,
                        width,
                    } => {
                        if points.len() >= 2 {
                            scene.line(points.clone(), *colour, *width);
                        }
                    }
                    Tool::Rect {
                        from,
                        to,
                        colour,
                        width,
                    } => {
                        scene.outlined(
                            from.0.min(to.0),
                            from.1.min(to.1),
                            (from.0 - to.0).abs(),
                            (from.1 - to.1).abs(),
                            *colour,
                            *width,
                        );
                    }
                    Tool::Arrow {
                        from,
                        to,
                        colour,
                        width,
                    } => scene.arrow(*from, *to, *colour, *width),
                }
            }
            overlay::hints(
                scene,
                area.w,
                area.y + area.h,
                "p pen · r rect · a arrow · 1-4 colour · [ ] width · u undo · s save · c copy · esc cancel",
            );
        })?;

        if code != 0 {
            return Ok(());
        }
    }

    if let Some(path) = saved.take() {
        println!("{}", path.display());
    }
    Ok(())
}

fn to_pixel(shot: &capture::Capture, x: f64, y: f64) -> (i32, i32) {
    (
        ((x - shot.region.x) * shot.scale).round() as i32,
        ((y - shot.region.y) * shot.scale).round() as i32,
    )
}

/// Brush a polyline into an image.
pub fn draw_stroke(image: &mut RgbaImage, points: &[(i32, i32)], colour: Colour, width: i32) {
    let width = width.max(1);
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        for (x, y) in bresenham(x0, y0, x1, y1) {
            brush(image, x, y, colour, width);
        }
    }
}

/// Brush a rectangle's outline into an image: the four sides, each a stroke
/// of the same brush the pen uses.
pub fn draw_rect(image: &mut RgbaImage, from: (i32, i32), to: (i32, i32), colour: Colour, width: i32) {
    let width = width.max(1);
    let left = from.0.min(to.0);
    let right = from.0.max(to.0);
    let top = from.1.min(to.1);
    let bottom = from.1.max(to.1);
    for (start, end) in [
        ((left, top), (right, top)),
        ((right, top), (right, bottom)),
        ((right, bottom), (left, bottom)),
        ((left, bottom), (left, top)),
    ] {
        for (x, y) in bresenham(start.0, start.1, end.0, end.1) {
            brush(image, x, y, colour, width);
        }
    }
}

/// Brush an arrow into an image: the shaft from `from` to `to`, and the head
/// the overlay draws at the tip — two wings, four widths long (at least ten
/// pixels), at ±2.6 radians from the shaft.
pub fn draw_arrow(image: &mut RgbaImage, from: (i32, i32), to: (i32, i32), colour: Colour, width: i32) {
    let width = width.max(1);
    for (x, y) in bresenham(from.0, from.1, to.0, to.1) {
        brush(image, x, y, colour, width);
    }
    let angle = ((to.1 - from.1) as f64).atan2((to.0 - from.0) as f64);
    let head = (width as f64 * 4.0).max(10.0);
    for spread in [angle + 2.6, angle - 2.6] {
        let tip = (
            to.0 + (head * spread.cos()).round() as i32,
            to.1 + (head * spread.sin()).round() as i32,
        );
        for (x, y) in bresenham(to.0, to.1, tip.0, tip.1) {
            brush(image, x, y, colour, width);
        }
    }
}

fn brush(image: &mut RgbaImage, cx: i32, cy: i32, colour: Colour, width: i32) {
    let radius = width / 2;
    let rgba = Rgba([
        (colour.r * 255.0).round() as u8,
        (colour.g * 255.0).round() as u8,
        (colour.b * 255.0).round() as u8,
        255,
    ]);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let x = cx + dx;
            let y = cy + dy;
            if x >= 0 && y >= 0 && (x as u32) < image.width() && (y as u32) < image.height() {
                image.put_pixel(x as u32, y as u32, rgba);
            }
        }
    }
}

fn bresenham(x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<(i32, i32)> {
    let mut points = Vec::new();
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error = dx + dy;
    let (mut x, mut y) = (x0, y0);
    loop {
        points.push((x, y));
        if x == x1 && y == y1 {
            break;
        }
        let doubled = 2 * error;
        if doubled >= dy {
            error += dy;
            x += sx;
        }
        if doubled <= dx {
            error += dx;
            y += sy;
        }
    }
    points
}

pub fn save_annotation(image: &RgbaImage, stem: &str) -> Result<PathBuf> {
    capture::save_to_pictures(image, stem)
}

pub fn is_running_record() -> bool {
    util::read_pid_alive(&pid_file())
}

#[allow(dead_code)]
fn unused(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bresenham_covers_a_diagonal() {
        let points = bresenham(0, 0, 3, 3);
        assert_eq!(points.len(), 4);
        assert_eq!(points[0], (0, 0));
        assert_eq!(*points.last().unwrap(), (3, 3));
    }

    #[test]
    fn bresenham_handles_a_single_point() {
        assert_eq!(bresenham(5, 5, 5, 5), vec![(5, 5)]);
    }

    #[test]
    fn strokes_paint_pixels_inside_the_image() {
        let mut image = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        draw_stroke(&mut image, &[(0, 0), (9, 9)], Colour::WHITE, 1);
        assert_eq!(image.get_pixel(0, 0)[0], 255);
        assert_eq!(image.get_pixel(9, 9)[0], 255);
        assert_eq!(image.get_pixel(5, 5)[0], 255);
        // Nothing painted outside the canvas.
        assert_eq!(image.get_pixel(0, 9)[0], 0);
    }

    #[test]
    fn a_wide_stroke_stays_inside_the_canvas() {
        let mut image = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        draw_stroke(&mut image, &[(-40, 4), (40, 4)], Colour::ACCENT, 12);
        // No panic, and the middle row was painted.
        assert!(image.get_pixel(4, 4)[0] > 0);
    }

    #[test]
    fn the_rectangle_and_arrow_tools_drag_from_the_press_point() {
        for tool in [Kind::Rect, Kind::Arrow] {
            let mut drawing = Annotations::new(Colour::ACCENT, 3.0);
            drawing.tool = tool;
            drawing.press(10.0, 20.0);
            drawing.motion(40.0, 60.0);
            drawing.release();
            assert_eq!(drawing.tools.len(), 1);
            match &drawing.tools[0] {
                Tool::Rect {
                    from,
                    to,
                    colour,
                    width,
                }
                | Tool::Arrow {
                    from,
                    to,
                    colour,
                    width,
                } => {
                    assert_eq!(*from, (10.0, 20.0));
                    assert_eq!(*to, (40.0, 60.0));
                    assert_eq!(*colour, Colour::ACCENT);
                    assert_eq!(*width, 3.0);
                }
                other => panic!("expected {tool:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn the_pen_still_collects_points_and_ignores_motion_after_release() {
        let mut drawing = Annotations::new(Colour::WHITE, 2.0);
        drawing.press(1.0, 1.0);
        drawing.motion(2.0, 2.0);
        drawing.motion(3.0, 3.0);
        drawing.release();
        drawing.motion(9.0, 9.0);
        match &drawing.tools[0] {
            Tool::Stroke { points, .. } => {
                assert_eq!(points, &vec![(1.0, 1.0), (2.0, 2.0), (3.0, 3.0)])
            }
            other => panic!("expected a stroke, got {other:?}"),
        }
    }

    #[test]
    fn a_shape_keeps_the_colour_and_width_it_started_with() {
        let mut drawing = Annotations::new(Colour::WHITE, 2.0);
        drawing.tool = Kind::Rect;
        drawing.colour = Colour::DANGER;
        drawing.width = 7.0;
        drawing.press(0.0, 0.0);
        // Changing the colour or width mid-drag leaves the shape as it started.
        drawing.colour = Colour::ACCENT;
        drawing.width = 3.0;
        drawing.motion(5.0, 5.0);
        match &drawing.tools[0] {
            Tool::Rect { colour, width, .. } => {
                assert_eq!(*colour, Colour::DANGER);
                assert_eq!(*width, 7.0);
            }
            other => panic!("expected a rectangle, got {other:?}"),
        }
    }

    #[test]
    fn undo_takes_off_the_last_shape_whatever_its_kind() {
        let mut drawing = Annotations::new(Colour::WHITE, 2.0);
        drawing.press(0.0, 0.0);
        drawing.release();
        drawing.tool = Kind::Rect;
        drawing.press(0.0, 0.0);
        drawing.motion(5.0, 5.0);
        drawing.release();
        drawing.tool = Kind::Arrow;
        drawing.press(0.0, 0.0);
        drawing.motion(8.0, 8.0);
        drawing.release();
        assert_eq!(drawing.tools.len(), 3);
        drawing.undo();
        assert!(matches!(drawing.tools.last(), Some(Tool::Rect { .. })));
        drawing.undo();
        assert!(matches!(drawing.tools.last(), Some(Tool::Stroke { .. })));
        drawing.undo();
        assert!(drawing.tools.is_empty());
        // An undo with nothing left is a no-op.
        drawing.undo();
        assert!(drawing.tools.is_empty());
    }

    #[test]
    fn rectangles_paint_their_outline_and_leave_the_middle_alone() {
        let mut image = RgbaImage::from_pixel(20, 20, Rgba([0, 0, 0, 255]));
        draw_rect(&mut image, (4, 4), (14, 12), Colour::WHITE, 1);
        assert_eq!(image.get_pixel(4, 4)[0], 255, "top left corner");
        assert_eq!(image.get_pixel(14, 12)[0], 255, "bottom right corner");
        assert_eq!(image.get_pixel(9, 4)[0], 255, "top edge");
        assert_eq!(image.get_pixel(14, 8)[0], 255, "right edge");
        assert_eq!(image.get_pixel(9, 12)[0], 255, "bottom edge");
        assert_eq!(image.get_pixel(4, 8)[0], 255, "left edge");
        assert_eq!(image.get_pixel(9, 8)[0], 0, "the middle stays empty");
        assert_eq!(image.get_pixel(0, 0)[0], 0, "nothing outside the shape");
    }

    #[test]
    fn arrows_paint_the_shaft_and_a_head_at_the_tip() {
        let mut image = RgbaImage::from_pixel(40, 40, Rgba([0, 0, 0, 255]));
        draw_arrow(&mut image, (5, 20), (30, 20), Colour::WHITE, 1);
        assert_eq!(image.get_pixel(5, 20)[0], 255, "the tail");
        assert_eq!(image.get_pixel(17, 20)[0], 255, "the shaft");
        assert_eq!(image.get_pixel(30, 20)[0], 255, "the tip");
        // The wings come off the tip where the overlay puts them: ±2.6
        // radians from the shaft, ten pixels long at this width.
        let head = 10.0f64;
        for spread in [2.6f64, -2.6f64] {
            let x = (30 + (head * spread.cos()).round() as i32) as u32;
            let y = (20 + (head * spread.sin()).round() as i32) as u32;
            assert_eq!(image.get_pixel(x, y)[0], 255, "the wing at {x},{y}");
        }
        assert_eq!(image.get_pixel(5, 2)[0], 0, "nothing else is painted");
    }

    #[test]
    fn shapes_outside_the_canvas_do_not_panic() {
        let mut image = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        // The arrow's shaft crosses the canvas; the rectangle's sides all miss
        // it. Neither may panic.
        draw_rect(&mut image, (-20, -20), (40, 40), Colour::ACCENT, 9);
        draw_arrow(&mut image, (-10, 4), (40, 4), Colour::ACCENT, 9);
        assert!(image.get_pixel(4, 4)[0] > 0, "the shaft crosses the canvas");

        let mut crossing = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        draw_rect(&mut crossing, (2, 2), (40, 40), Colour::ACCENT, 9);
        assert!(crossing.get_pixel(4, 2)[0] > 0, "the top side crosses it");
    }
}
