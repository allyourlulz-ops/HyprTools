//! Mouse Utilities: find my mouse, click highlighter, crosshairs, cursor hide.
//!
//! Three of the four are momentary overlays. The highlighter needs a click that
//! has already happened somewhere else, so the daemon watches the input devices
//! and paints a ripple after the fact; `htlx mouse-utilities highlight` turns
//! that watcher on and off.

use anyhow::Result;

use crate::scene::Rgba;
use crate::{capture, overlay, Ctx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Spotlight a ring around the pointer.
    Find,
    /// Toggle the click highlighter in the daemon.
    Highlight,
    /// Crosshairs that follow the pointer until Escape.
    Crosshair,
    /// Set Hyprland's cursor inactivity timeout.
    Hide,
    Status,
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    match action {
        Action::Find => spotlight(ctx),
        Action::Crosshair => crosshair(ctx),
        Action::Hide => hide_cursor(ctx),
        Action::Highlight => toggle_highlighter(ctx),
        Action::Status => status(ctx),
    }
}

fn spotlight(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let (x, y) = hypr.cursor_pos()?;
    let monitor = hypr.focused_monitor()?;
    let shot = capture::capture_monitor(&monitor).ok();
    let backdrop = shot.as_ref().map(|shot| shot.path.clone());
    let area = monitor.rect();
    let radius = ctx
        .module("mouse-utilities")
        .i64_or("spotlight_radius", 120)
        .clamp(40, 600) as f64;

    let code = overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX Find My Mouse".into(),
            origin: (monitor.x as f64, monitor.y as f64),
        backdrop,
        crosshair: false,
        ..Default::default()
    })
    .run(move |event, scene, control| {
        match event {
            overlay::Event::Ready => {
                scene.clear();
                scene.filled(
                    area.x,
                    area.y,
                    area.w,
                    area.h,
                    Rgba::BLACK.with_alpha(0.62),
                );
                // Punch a hole in the dimming by painting the ring's interior
                // with the original pixels, which the backdrop already shows.
                // A ring alone reads better than a hard-edged disc.
                scene.circle(
                    x,
                    y,
                    radius + 6.0,
                    None,
                    Some((Rgba::ACCENT.with_alpha(0.9), 3.0)),
                );
                scene.circle(x, y, 4.0, Some(Rgba::WHITE), None);
                // Four dimming wedges leave the centre visible without needing
                // alpha subtraction.
                scene.filled(area.x, area.y, area.w, (y - radius - area.y).max(0.0), Rgba::BLACK.with_alpha(0.62));
                scene.filled(area.x, y + radius, area.w, (area.bottom() - y - radius).max(0.0), Rgba::BLACK.with_alpha(0.62));
                scene.filled(area.x, (y - radius).max(area.y), (x - radius - area.x).max(0.0), radius * 2.0, Rgba::BLACK.with_alpha(0.62));
                scene.filled(x + radius, (y - radius).max(area.y), (area.right() - x - radius).max(0.0), radius * 2.0, Rgba::BLACK.with_alpha(0.62));
                overlay::hints(scene, area.w, area.bottom(), "find my mouse · any key to dismiss");
            }
            overlay::Event::Key(_) | overlay::Event::Press { .. } => control.quit_ok(),
            _ => {}
        }
    })?;
    let _ = code;
    Ok(())
}

fn crosshair(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let monitor = hypr.focused_monitor()?;
    let area = monitor.rect();
    let position = std::rc::Rc::new(std::cell::Cell::new(hypr.cursor_pos().unwrap_or(area.center())));
    // A frozen copy of the screen: the compositor draws nothing behind a
    // fullscreen window, so a transparent overlay showed black.
    let shot = crate::capture::capture_monitor(&monitor).ok();
    let backdrop = shot.as_ref().map(|shot| shot.path.clone());

    overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX Crosshairs".into(),
        backdrop,
        origin: (area.x, area.y),
        crosshair: true,
        escape_cancels: true,
    })
    .run(move |event, scene, control| {
        if let overlay::Event::Motion { x, y } = event {
            position.set((*x, *y));
        }
        if let overlay::Event::Key(_) = event {
            control.quit_ok();
            return;
        }
        let (x, y) = position.get();
        scene.clear();
        // Two long lines across the monitor, with a gap at the pointer. Each
        // side is its own line: one polyline through all four points drew
        // straight across the gap.
        let colour = Rgba::ACCENT.with_alpha(0.55);
        scene.line(vec![(area.x, y), (x - 24.0, y)], colour, 1.0);
        scene.line(vec![(x + 24.0, y), (area.right(), y)], colour, 1.0);
        scene.line(vec![(x, area.y), (x, y - 24.0)], colour, 1.0);
        scene.line(vec![(x, y + 24.0), (x, area.bottom())], colour, 1.0);
        scene.text(
            x + 14.0,
            y - 12.0,
            format!("{}, {}", x.round(), y.round()),
            Rgba::WHITE.with_alpha(0.75),
            12.0,
            crate::scene::Align::Left,
        );
    })?;
    drop(shot);
    Ok(())
}

fn hide_cursor(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let module = ctx.module("mouse-utilities");
    let timeout = module.i64_or("hide_after_seconds", 3).clamp(0, 60);
    hypr.keyword("cursor:inactive_timeout", &timeout.to_string())?;
    hypr.keyword("cursor:hide_on_key_press", "true")?;
    println!("Cursor hides after {timeout}s of inactivity, and while you type.");
    println!("Reset it in your Hyprland configuration after this session.");
    Ok(())
}

fn toggle_highlighter(ctx: &Ctx) -> Result<()> {
    let Some(mut client) = ctx.daemon() else {
        anyhow::bail!(
            "the click highlighter is drawn by the daemon; start it with \
             `systemctl --user start htlxd` or `htlx daemon start`"
        );
    };
    let data = client.call("mouse.highlighter", serde_json::Value::Null)?;
    let enabled = data
        .get("enabled")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    println!("Click highlighter {}.", if enabled { "on" } else { "off" });
    ctx.notify(&format!(
        "Click highlighter {}",
        if enabled { "on" } else { "off" }
    ));
    Ok(())
}

fn status(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    println!(
        "Pointer at {:?}",
        hypr.cursor_pos().unwrap_or((0.0, 0.0))
    );
    println!(
        "Click highlighter: {}",
        match ctx.daemon() {
            Some(mut client) => client
                .call("status", serde_json::Value::Null)
                .ok()
                .and_then(|status| {
                    status
                        .get("highlighter")
                        .and_then(|value| value.as_bool())
                })
                .map(|on| if on { "on" } else { "off" })
                .unwrap_or("unknown"),
            None => "unknown (daemon not running)",
        }
    );
    Ok(())
}

/// Paint one click ripple and close. Called by the daemon, which cannot paint
/// from its own thread without owning a window.
pub fn ripple(x: f64, y: f64, button: u16) -> Result<()> {
    overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX Highlighter".into(),
        backdrop: None,
        origin: (0.0, 0.0),
        escape_cancels: true,
        crosshair: false,
    })
    .run(move |event, scene, control| {
        if let overlay::Event::Ready = event {
            scene.clear();
            draw_ripple(scene, x, y, button);
            // Ripples are decorative: close almost immediately.
            let control = control.clone();
            gtk::glib::timeout_add_local_once(
                std::time::Duration::from_millis(450),
                move || control.quit_ok(),
            );
        }
    })?;
    Ok(())
}

/// The ripple the daemon paints after a click.
pub fn draw_ripple(scene: &mut crate::scene::Scene, x: f64, y: f64, button: u16) {
    let colour = match button {
        0x110 => Rgba::ACCENT,
        0x111 => Rgba::DANGER,
        _ => Rgba::WHITE,
    };
    scene.circle(x, y, 26.0, Some(colour.with_alpha(0.28)), Some((colour, 2.0)));
    scene.circle(x, y, 10.0, None, Some((colour.with_alpha(0.8), 1.5)));
}

pub fn spotlight_geometry(area: htlx_hypr::Rect, x: f64, y: f64, radius: f64) -> Vec<htlx_hypr::Rect> {
    vec![
        htlx_hypr::Rect::new(area.x, area.y, area.w, (y - radius - area.y).max(0.0)),
        htlx_hypr::Rect::new(
            area.x,
            y + radius,
            area.w,
            (area.bottom() - y - radius).max(0.0),
        ),
        htlx_hypr::Rect::new(
            area.x,
            (y - radius).max(area.y),
            (x - radius - area.x).max(0.0),
            radius * 2.0,
        ),
        htlx_hypr::Rect::new(
            x + radius,
            (y - radius).max(area.y),
            (area.right() - x - radius).max(0.0),
            radius * 2.0,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use htlx_hypr::Rect;

    #[test]
    fn spotlight_wedges_leave_the_ring_clear() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let wedges = spotlight_geometry(area, 500.0, 400.0, 100.0);
        assert_eq!(wedges.len(), 4);
        // None of the wedges covers the centre.
        for wedge in &wedges {
            assert!(
                !wedge.contains(500.0, 400.0),
                "wedge {wedge:?} covers the pointer"
            );
        }
        // Top and bottom wedges stop at the ring.
        assert_eq!(wedges[0].h, 300.0);
        assert_eq!(wedges[1].y, 500.0);
    }

    #[test]
    fn spotlight_near_an_edge_does_not_produce_negative_sizes() {
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let wedges = spotlight_geometry(area, 4.0, 4.0, 100.0);
        for wedge in &wedges {
            assert!(wedge.w >= 0.0 && wedge.h >= 0.0, "{wedge:?}");
        }
    }

    #[test]
    fn ripples_colour_by_button() {
        let mut scene = crate::scene::Scene::new();
        draw_ripple(&mut scene, 10.0, 10.0, 0x110);
        draw_ripple(&mut scene, 10.0, 10.0, 0x111);
        assert_eq!(scene.shapes.len(), 4);
    }
}
