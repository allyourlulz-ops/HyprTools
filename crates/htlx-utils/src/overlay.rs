//! The shared overlay window.
//!
//! Every picker is the same shape: a fullscreen window showing a frozen
//! screenshot, with a scene painted on top and input events routed to the
//! module. Building it once means Escape always cancels and every module
//! behaves the same on every monitor.
//!
//! The window is a plain `gtk::Window` set to fullscreen, deliberately *not* a
//! layer-shell surface: a fullscreen toplevel needs no window rules in the
//! user's Hyprland configuration, so installing HTLX never edits anything that
//! could break another tool's keybinds.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context, Result};
use gtk::prelude::*;

use crate::scene::{Align, Rgba, Scene};

/// Paint a scene onto an inferred cairo context.
///
/// This is a macro rather than a function because naming cairo's context type
/// would add a direct `cairo` dependency that has to stay version-locked to
/// gtk4; inside the draw callback the type is inferred, so a macro can use it
/// without ever spelling it.
macro_rules! paint {
    ($cr:expr, $scene:expr, $width:expr, $height:expr, $crosshair:expr, $pointer:expr) => {{
        use crate::scene::{Align, Shape};
        for shape in &$scene.shapes {
            match shape {
                Shape::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                } => {
                    if let Some(colour) = fill {
                        let _ = $cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
                        let _ = $cr.rectangle(*x, *y, *w, *h);
                        let _ = $cr.fill();
                    }
                    if let Some((colour, width)) = stroke {
                        let _ = $cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
                        let _ = $cr.set_line_width(*width);
                        let _ = $cr.rectangle(*x, *y, *w, *h);
                        let _ = $cr.stroke();
                    }
                }
                Shape::Line {
                    points,
                    color,
                    width,
                } => {
                    if points.len() >= 2 {
                        let _ = $cr.set_source_rgba(color.r, color.g, color.b, color.a);
                        let _ = $cr.set_line_width(*width);
                        let (start_x, start_y) = points[0];
                        let _ = $cr.move_to(start_x, start_y);
                        for (px, py) in &points[1..] {
                            let _ = $cr.line_to(*px, *py);
                        }
                        let _ = $cr.stroke();
                    }
                }
                Shape::Circle {
                    cx,
                    cy,
                    r,
                    fill,
                    stroke,
                } => {
                    if let Some(colour) = fill {
                        let _ = $cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
                        let _ = $cr.arc(*cx, *cy, *r, 0.0, std::f64::consts::TAU);
                        let _ = $cr.fill();
                    }
                    if let Some((colour, width)) = stroke {
                        let _ = $cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
                        let _ = $cr.set_line_width(*width);
                        let _ = $cr.arc(*cx, *cy, *r, 0.0, std::f64::consts::TAU);
                        let _ = $cr.stroke();
                    }
                }
                Shape::Text {
                    x,
                    y,
                    text,
                    color,
                    size,
                    align,
                } => {
                    let _ = $cr.set_source_rgba(color.r, color.g, color.b, color.a);
                    let _ = $cr.set_font_size(*size);
                    let width = $cr
                        .text_extents(text.as_str())
                        .map(|extents| extents.width())
                        .unwrap_or(0.0);
                    let offset = match align {
                        Align::Left => 0.0,
                        Align::Center => width / 2.0,
                        Align::Right => width,
                    };
                    $cr.move_to(*x - offset, *y);
                    let _ = $cr.show_text(text.as_str());
                }
                Shape::Arrow {
                    from,
                    to,
                    color,
                    width,
                } => {
                    let _ = $cr.set_source_rgba(color.r, color.g, color.b, color.a);
                    let _ = $cr.set_line_width(*width);
                    let _ = $cr.move_to(from.0, from.1);
                    let _ = $cr.line_to(to.0, to.1);
                    let _ = $cr.stroke();
                    let angle = (to.1 - from.1).atan2(to.0 - from.0);
                    let head = (width * 4.0).max(10.0);
                    for spread in [angle + 2.6, angle - 2.6] {
                        let _ = $cr.move_to(to.0, to.1);
                        let _ = $cr
                            .line_to(to.0 + head * spread.cos(), to.1 + head * spread.sin());
                        let _ = $cr.stroke();
                    }
                }
            }
        }

        if $crosshair {
            let (px, py) = $pointer;
            let _ = $cr.set_source_rgba(1.0, 1.0, 1.0, 0.55);
            let _ = $cr.set_line_width(1.0);
            let _ = $cr.move_to(px - 18.0, py);
            let _ = $cr.line_to(px + 18.0, py);
            let _ = $cr.move_to(px, py - 18.0);
            let _ = $cr.line_to(px, py + 18.0);
            let _ = $cr.stroke();
        }

        let _ = ($width, $height);
    }};
}

/// What a module receives from the overlay.
#[derive(Debug, Clone)]
pub enum Event {
    /// A key press, by xkb keysym name (`"Escape"`, `"c"`, `"Return"`).
    Key(String),
    /// Pointer moved to `(x, y)` in the monitor's logical coordinates.
    Motion { x: f64, y: f64 },
    Press { button: u32, x: f64, y: f64 },
    Release { button: u32, x: f64, y: f64 },
    /// Scroll amount: positive is down.
    Scroll { dy: f64 },
    /// The window is on screen; paint the first frame.
    Ready,
}

/// Ends the overlay.
#[derive(Clone)]
pub struct Control {
    finished: Rc<Cell<bool>>,
    code: Rc<Cell<i32>>,
}

impl Control {
    fn new() -> Self {
        Self {
            finished: Rc::new(Cell::new(false)),
            code: Rc::new(Cell::new(1)),
        }
    }

    /// Close the overlay; exit status 0.
    pub fn quit_ok(&self) {
        self.code.set(0);
        self.finished.set(true);
    }

    /// Close the overlay with a status the caller inspects.
    pub fn quit_with(&self, code: i32) {
        self.code.set(code);
        self.finished.set(true);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.get()
    }
}

pub struct OverlayConfig {
    pub title: String,
    /// Frozen screenshot to show underneath the scene.
    pub backdrop: Option<PathBuf>,
    /// Escape cancels. On by default; a module that wants Escape for itself
    /// can turn it off.
    pub escape_cancels: bool,
    /// Draw a crosshair at the pointer.
    pub crosshair: bool,
    /// The monitor's top-left in Hyprland's global coordinates. Modules work in
    /// global coordinates (the cursor position, window rectangles, the capture's
    /// region); the overlay shifts painting and events by this so they line up on
    /// a monitor that does not start at 0,0. Before this, a second monitor got
    /// colour samples of black and panels drawn off-screen.
    pub origin: (f64, f64),
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            title: "htlx".into(),
            backdrop: None,
            escape_cancels: true,
            crosshair: false,
            origin: (0.0, 0.0),
        }
    }
}

pub struct Overlay {
    config: OverlayConfig,
    tick: Option<(u64, Box<dyn FnMut(&mut Scene, &Control)>)>,
}

impl Overlay {
    pub fn new(config: OverlayConfig) -> Self {
        Self {
            config,
            tick: None,
        }
    }

    /// Repaint from a timer, for overlays that track something happening outside
    /// the window.
    ///
    /// A GTK callback must not block, so an overlay that follows a drag reads its
    /// events on another thread and refreshes here. The handler runs on the UI
    /// thread and may end the overlay through [`Control`].
    pub fn tick_every(
        mut self,
        millis: u64,
        handler: impl FnMut(&mut Scene, &Control) + 'static,
    ) -> Self {
        self.tick = Some((millis.max(16), Box::new(handler)));
        self
    }

    /// Build the window, run the event loop, and return the module's exit code.
    pub fn run<F>(mut self, handler: F) -> Result<i32>
    where
        F: FnMut(&Event, &mut Scene, &Control) + 'static,
    {
        gtk::init().context(
            "GTK could not open a display — overlays need a running Wayland session",
        )?;

        let tick = self.tick.take();

        let window = gtk::Window::builder()
            .title(&self.config.title)
            .decorated(false)
            .resizable(false)
            .build();

        // Without a backdrop the overlay must let the desktop show through: a
        // theme paints `window` with an opaque colour, so a transparent class has
        // to override it. Overlays that show a frozen screenshot keep the theme
        // background, which the picture covers anyway.
        if self.config.backdrop.is_none() {
            make_transparent(&window);
        }

        let drawing = gtk::DrawingArea::new();
        drawing.set_hexpand(true);
        drawing.set_vexpand(true);

        let layout = gtk::Overlay::new();
        match &self.config.backdrop {
            Some(path) => {
                let picture = gtk::Picture::for_filename(path.to_string_lossy().as_ref());
                picture.set_content_fit(gtk::ContentFit::Fill);
                picture.set_can_shrink(true);
                picture.set_hexpand(true);
                picture.set_vexpand(true);
                layout.set_child(Some(&picture));
            }
            None => {
                let background = gtk::Box::new(gtk::Orientation::Vertical, 0);
                background.set_hexpand(true);
                background.set_vexpand(true);
                layout.set_child(Some(&background));
            }
        }
        layout.add_overlay(&drawing);
        window.set_child(Some(&layout));

        let scene = Rc::new(RefCell::new(Scene::new()));
        let control = Control::new();
        let handler = Rc::new(RefCell::new(handler));
        let pointer = Rc::new(Cell::new((0.0f64, 0.0f64)));
        let escape_cancels = self.config.escape_cancels;
        let crosshair = self.config.crosshair;
        let (ox, oy) = self.config.origin;
        scene.borrow_mut().origin = (ox, oy);
        let main_loop = gtk::glib::MainLoop::new(None, false);

        // Paint.
        {
            let scene = scene.clone();
            let pointer = pointer.clone();
            drawing.set_draw_func(move |_, cr, width, height| {
                cr.translate(-ox, -oy);
                let scene = scene.borrow();
                let pointer = pointer.get();
                paint!(cr, scene, width as f64, height as f64, crosshair, pointer);
            });
        }

        // Every controller routes through this, so Escape, quitting and
        // repainting behave identically wherever the event came from.
        fn dispatch<F>(
            scene: &Rc<RefCell<Scene>>,
            handler: &Rc<RefCell<F>>,
            drawing: &gtk::DrawingArea,
            control: &Control,
            main_loop: &gtk::glib::MainLoop,
            event: Event,
        ) where
            F: FnMut(&Event, &mut Scene, &Control) + 'static,
        {
            {
                let mut scene = scene.borrow_mut();
                handler.borrow_mut()(&event, &mut scene, control);
            }
            drawing.queue_draw();
            if control.is_finished() {
                main_loop.quit();
            }
        }

        let keys = gtk::EventControllerKey::new();
        {
            let scene = scene.clone();
            let handler = handler.clone();
            let drawing = drawing.clone();
            let control = control.clone();
            let main_loop = main_loop.clone();
            keys.connect_key_pressed(move |_, keyval, _code, _state| {
                let name = keyval
                    .name()
                    .map(|name| name.to_string())
                    .unwrap_or_default();
                if escape_cancels && name == "Escape" {
                    control.quit_with(1);
                    main_loop.quit();
                    return gtk::glib::Propagation::Stop;
                }
                dispatch(
                    &scene,
                    &handler,
                    &drawing,
                    &control,
                    &main_loop,
                    Event::Key(name),
                );
                gtk::glib::Propagation::Stop
            });
        }
        window.add_controller(keys);

        let motion = gtk::EventControllerMotion::new();
        {
            let scene = scene.clone();
            let handler = handler.clone();
            let drawing = drawing.clone();
            let control = control.clone();
            let main_loop = main_loop.clone();
            let pointer = pointer.clone();
            motion.connect_motion(move |_, x, y| {
                let (x, y) = (x + ox, y + oy);
                pointer.set((x, y));
                dispatch(
                    &scene,
                    &handler,
                    &drawing,
                    &control,
                    &main_loop,
                    Event::Motion { x, y },
                );
            });
        }
        window.add_controller(motion);

        let clicks = gtk::GestureClick::new();
        {
            let scene = scene.clone();
            let handler = handler.clone();
            let drawing = drawing.clone();
            let control = control.clone();
            let main_loop = main_loop.clone();
            clicks.connect_pressed(move |gesture, _n, x, y| {
                let (x, y) = (x + ox, y + oy);
                dispatch(
                    &scene,
                    &handler,
                    &drawing,
                    &control,
                    &main_loop,
                    Event::Press {
                        button: gesture.current_button(),
                        x,
                        y,
                    },
                );
            });
        }
        {
            let scene = scene.clone();
            let handler = handler.clone();
            let drawing = drawing.clone();
            let control = control.clone();
            let main_loop = main_loop.clone();
            clicks.connect_released(move |gesture, _n, x, y| {
                let (x, y) = (x + ox, y + oy);
                dispatch(
                    &scene,
                    &handler,
                    &drawing,
                    &control,
                    &main_loop,
                    Event::Release {
                        button: gesture.current_button(),
                        x,
                        y,
                    },
                );
            });
        }
        window.add_controller(clicks);

        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::HORIZONTAL,
        );
        {
            let scene = scene.clone();
            let handler = handler.clone();
            let drawing = drawing.clone();
            let control = control.clone();
            let main_loop = main_loop.clone();
            scroll.connect_scroll(move |_, _dx, dy| {
                dispatch(
                    &scene,
                    &handler,
                    &drawing,
                    &control,
                    &main_loop,
                    Event::Scroll { dy },
                );
                gtk::glib::Propagation::Stop
            });
        }
        window.add_controller(scroll);

        // Give the overlay a focus widget. With nothing focusable inside, some
        // compositors never delivered key events (Escape did nothing) until the
        // pointer had clicked the window once.
        drawing.set_focusable(true);
        drawing.set_can_focus(true);
        window.present();
        window.fullscreen();
        drawing.grab_focus();

        // Let the module paint its initial scene.
        dispatch(
            &scene,
            &handler,
            &drawing,
            &control,
            &main_loop,
            Event::Ready,
        );
        if control.is_finished() {
            window.close();
        }

        // A repeating tick, for overlays that follow something outside the
        // window. Registered before `run` so the first paint can come from it.
        if let Some((millis, mut tick)) = tick {
            let scene = scene.clone();
            let control = control.clone();
            let drawing = drawing.clone();
            let main_loop = main_loop.clone();
            let _ = gtk::glib::timeout_add_local(
                std::time::Duration::from_millis(millis),
                move || {
                    {
                        let mut borrowed = scene.borrow_mut();
                        tick(&mut borrowed, &control);
                    }
                    drawing.queue_draw();
                    if control.is_finished() {
                        main_loop.quit();
                        gtk::glib::ControlFlow::Break
                    } else {
                        gtk::glib::ControlFlow::Continue
                    }
                },
            );
        }

        main_loop.run();

        let code = control.code.get();
        window.close();
        // One more iteration so the compositor can unmap this surface before a
        // following module maps its own.
        let context = gtk::glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        Ok(code)
    }
}

/// Let the desktop show through a window with no backdrop.
///
/// A GTK theme paints `window` with an opaque colour; a class on the window wins
/// over the theme's bare element selector, which is how GTK4 is meant to be
/// overridden.
fn make_transparent(window: &gtk::Window) {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "window.htlx-transparent,\n\
         window.htlx-transparent > box,\n\
         window.htlx-transparent > overlay {\n\
             background-color: transparent;\n\
             background-image: none;\n\
             box-shadow: none;\n\
             border: none;\n\
         }",
    );
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    window.add_css_class("htlx-transparent");
}

/// A centred panel over a frozen, dimmed copy of the screen, for the launcher
/// and the clipboard picker.
///
/// The window is fullscreen for the same reason the overlays are: Hyprland
/// tiles an ordinary window, so a 720×460 launcher used to shove the open
/// windows aside instead of floating over them. A click outside the panel
/// closes it. Returns the window and the box to fill.
pub fn popup(title: &str, app_id: &str, backdrop: Option<&std::path::Path>, width: i32, height: i32) -> (gtk::Window, gtk::Box) {
    gtk::glib::set_prgname(Some(app_id));
    let window = gtk::Window::builder()
        .title(title)
        .decorated(false)
        .build();
    window.add_css_class("htlx-popup");

    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "window.htlx-popup { background-color: #000000; }\n\
         .htlx-popup-dim { background-color: alpha(black, 0.35); }\n\
         .htlx-popup-card { background-color: @theme_bg_color; color: @theme_fg_color;\n\
             border-radius: 14px; box-shadow: 0 8px 32px alpha(black, 0.45); }",
    );
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let layout = gtk::Overlay::new();
    let base: gtk::Widget = match backdrop.and_then(|path| gtk::gdk::Texture::from_filename(path).ok()) {
        Some(texture) => {
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_content_fit(gtk::ContentFit::Fill);
            picture.set_can_shrink(true);
            picture.upcast()
        }
        None => gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
    };
    base.set_hexpand(true);
    base.set_vexpand(true);
    layout.set_child(Some(&base));

    let dim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    dim.add_css_class("htlx-popup-dim");
    dim.set_hexpand(true);
    dim.set_vexpand(true);
    layout.add_overlay(&dim);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("htlx-popup-card");
    card.set_size_request(width, height);
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::Center);
    card.set_overflow(gtk::Overflow::Hidden);
    layout.add_overlay(&card);

    {
        let window = window.clone();
        let card_ref = card.clone();
        let clicks = gtk::GestureClick::new();
        clicks.connect_pressed(move |gesture, _, x, y| {
            let Some(widget) = gesture.widget() else { return };
            let inside = card_ref
                .compute_bounds(&widget)
                .map(|b| x >= b.x() as f64 && y >= b.y() as f64 && x <= (b.x() + b.width()) as f64 && y <= (b.y() + b.height()) as f64)
                .unwrap_or(true);
            if !inside {
                window.close();
            }
        });
        dim.add_controller(clicks);
    }

    window.set_child(Some(&layout));
    window.fullscreen();
    (window, card)
}

/// A window with one selectable, wrapping label. For messages that should not
/// scroll away with the terminal.
pub fn message_window(title: &str, body: &str) -> Result<()> {
    gtk::init().context("GTK could not open a display")?;
    let window = gtk::Window::builder()
        .title(title)
        .default_width(560)
        .default_height(260)
        .build();
    let label = gtk::Label::new(Some(body));
    label.set_wrap(true);
    label.set_selectable(true);
    label.set_margin_top(24);
    label.set_margin_bottom(24);
    label.set_margin_start(24);
    label.set_margin_end(24);
    window.set_child(Some(&label));
    window.present();

    let main_loop = gtk::glib::MainLoop::new(None, false);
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
    main_loop.run();
    Ok(())
}

/// A centred hint bar at the bottom of an overlay.
pub fn hints(scene: &mut Scene, width: f64, height: f64, text: &str) {
    let size = 15.0;
    let padding = 10.0;
    let text_width = size * 0.60 * text.chars().count() as f64;
    let box_width = text_width + padding * 2.0;
    // `width` is the monitor's width; `height` is its bottom edge, already global.
    let x = scene.origin.0 + ((width - box_width) / 2.0).max(8.0);
    let y = height - 56.0;
    scene.filled(x, y, box_width, size + padding * 2.0, Rgba::PANEL);
    scene.text(
        x + padding,
        y + padding + size * 0.82,
        text,
        Rgba::WHITE,
        size,
        Align::Left,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Shape;

    #[test]
    fn control_records_the_exit_code() {
        let control = Control::new();
        assert!(!control.is_finished());
        control.quit_with(0);
        assert!(control.is_finished());
        assert_eq!(control.code.get(), 0);
    }

    #[test]
    fn hints_render_inside_the_window() {
        let mut scene = Scene::new();
        hints(&mut scene, 1000.0, 700.0, "drag to measure · esc to cancel");
        match &scene.shapes[0] {
            Shape::Rect { x, w, y, h, .. } => {
                assert!(*x > 100.0 && x + w <= 1000.0, "x={x} w={w}");
                assert!(*y > 600.0 && y + h <= 700.0, "y={y} h={h}");
            }
            _ => panic!("expected the hint background"),
        }
    }

    #[test]
    fn hints_stay_on_screen_when_the_text_is_long() {
        let mut scene = Scene::new();
        hints(&mut scene, 320.0, 200.0, "a very long hint line that will not fit");
        match &scene.shapes[0] {
            Shape::Rect { x, .. } => assert_eq!(*x, 8.0),
            _ => panic!("expected the hint background"),
        }
    }
}
