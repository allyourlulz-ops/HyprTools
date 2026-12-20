//! Shortcut Guide.
//!
//! A fullscreen overlay of the shortcuts Hyprland currently has bound, plus the
//! window actions that apply to whatever is focused. The list comes from
//! `hyprctl binds -j`, so it always matches the running configuration instead of
//! a hard-coded sheet.

use anyhow::Result;

use htlx_hypr::binds::HyprBind;

use crate::scene::Rgba;
use crate::{capture, overlay, Ctx};

/// Turn a bind's dispatcher and argument into something a human reads.
pub fn describe_action(bind: &HyprBind) -> String {
    let arg = bind.arg.trim();
    let short = |text: &str, limit: usize| -> String {
        if text.chars().count() <= limit {
            text.to_string()
        } else {
            text.chars().take(limit - 1).collect::<String>() + "…"
        }
    };
    match bind.dispatcher.as_str() {
        "exec" => short(arg, 46),
        "killactive" => "close the window".into(),
        "togglefloating" => "toggle floating".into(),
        "fullscreen" if arg == "1" || arg.is_empty() => "fullscreen".into(),
        "workspace" => format!("workspace {arg}"),
        "movetoworkspace" => format!("move to workspace {arg}"),
        "resizeactive" => "resize the window".into(),
        "movewindow" => "move the window".into(),
        "focuswindow" => "focus a window".into(),
        "cyclenext" => "next window".into(),
        "pin" => "pin above everything".into(),
        "submap" => format!("enter submap {arg}"),
        "togglespecialworkspace" => format!("special workspace {arg}"),
        other if arg.is_empty() => other.to_string(),
        other => format!("{other} {arg}"),
    }
}

/// A readable shortcut label, in the same order users read it.
pub fn shortcut_label(bind: &HyprBind) -> String {
    use htlx_hypr::binds::{ALT, CTRL, SHIFT, SUPER};
    let mut parts = Vec::new();
    if bind.modmask & SUPER != 0 {
        parts.push("Super".to_string());
    }
    if bind.modmask & CTRL != 0 {
        parts.push("Ctrl".to_string());
    }
    if bind.modmask & ALT != 0 {
        parts.push("Alt".to_string());
    }
    if bind.modmask & SHIFT != 0 {
        parts.push("Shift".to_string());
    }
    parts.push(pretty_key(&bind.key));
    parts.join(" + ")
}

fn pretty_key(key: &str) -> String {
    match key {
        "space" => "Space".into(),
        "slash" => "/".into(),
        "period" => ".".into(),
        "comma" => ",".into(),
        "minus" => "-".into(),
        "equal" => "=".into(),
        "Return" => "Enter".into(),
        "Prior" => "Page Up".into(),
        "Next" => "Page Down".into(),
        "BackSpace" => "Backspace".into(),
        other if other.chars().count() == 1 => other.to_uppercase(),
        other => other.to_string(),
    }
}

/// Which binds to show, and in what order: the focused application's own binds
/// first, then the globals, then any submaps.
pub fn organise(binds: &[HyprBind], window_class: Option<&str>) -> Vec<(String, Vec<HyprBind>)> {
    let mut groups: Vec<(String, Vec<HyprBind>)> = Vec::new();

    let relevant = |bind: &HyprBind| -> bool {
        match window_class {
            Some(class) if !class.is_empty() => bind
                .arg
                .to_ascii_lowercase()
                .contains(&class.to_ascii_lowercase()),
            _ => false,
        }
    };

    let mut window_specific: Vec<HyprBind> = Vec::new();
    let mut global: Vec<HyprBind> = Vec::new();
    let mut submaps: Vec<(String, Vec<HyprBind>)> = Vec::new();

    for bind in binds {
        if !bind.submap.is_empty() {
            match submaps.iter_mut().find(|(name, _)| name == &bind.submap) {
                Some((_, list)) => list.push(bind.clone()),
                None => submaps.push((bind.submap.clone(), vec![bind.clone()])),
            }
        } else if relevant(bind) {
            window_specific.push(bind.clone());
        } else {
            global.push(bind.clone());
        }
    }

    let by_shortcut = |a: &HyprBind, b: &HyprBind| -> std::cmp::Ordering {
        (a.modmask, a.key.to_lowercase()).cmp(&(b.modmask, b.key.to_lowercase()))
    };
    window_specific.sort_by(by_shortcut);
    global.sort_by(by_shortcut);

    if let Some(class) = window_class.filter(|class| !class.is_empty()) {
        if !window_specific.is_empty() {
            groups.push((format!("For {class}"), window_specific));
        }
    }
    groups.push(("Global shortcuts".into(), global));
    for (name, mut list) in submaps {
        list.sort_by(by_shortcut);
        groups.push((format!("Submap: {name}"), list));
    }
    groups.retain(|(_, list)| !list.is_empty());
    groups
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let hypr = ctx.hypr()?;
    let binds = hypr.binds().unwrap_or_default();
    let window = hypr.active_window().unwrap_or(None);
    let class = window.as_ref().map(|window| window.app().to_string());
    let title = window.as_ref().map(|window| window.title.clone());
    let groups = organise(&binds, class.as_deref());

    let monitor = hypr.focused_monitor()?;
    // A dim backdrop makes the text readable over anything; the guide is
    // intentionally modal and dismissed by any key.
    let shot = capture::capture_monitor(&monitor).ok();
    let backdrop = shot.as_ref().map(|shot| shot.path.clone());
    let area = monitor.rect();
    let total: usize = groups.iter().map(|(_, list)| list.len()).sum();

    overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX Shortcut Guide".into(),
            origin: (monitor.x as f64, monitor.y as f64),
        backdrop,
        crosshair: false,
        ..Default::default()
    })
    .run(move |event, scene, control| {
        if let overlay::Event::Key(_) = event {
            control.quit_ok();
            return;
        }
        if !matches!(event, overlay::Event::Ready) {
            return;
        }

        scene.clear();
        scene.filled(area.x, area.y, area.w, area.h, Rgba::BLACK.with_alpha(0.78));

        let margin = 64.0;
        let column_width = (area.w - margin * 2.0).min(520.0);
        let mut x = area.x + margin;
        let mut y = area.y + margin + 24.0;

        scene.text(
            x,
            y,
            match (&class, &title) {
                (Some(class), Some(title)) if !title.is_empty() => {
                    format!("{class} — {title}")
                }
                (Some(class), _) => class.clone(),
                _ => "Shortcuts".to_string(),
            },
            Rgba::ACCENT,
            22.0,
            crate::scene::Align::Left,
        );
        scene.text(
            x,
            y + 30.0,
            format!("{total} shortcuts · any key to dismiss"),
            Rgba::WHITE.with_alpha(0.45),
            13.0,
            crate::scene::Align::Left,
        );
        y += 58.0;

        for (heading, list) in &groups {
            let needed = 32.0 + list.len() as f64 * 22.0;
            if y + needed > area.bottom() - margin && x + column_width + margin < area.right() {
                x += column_width + 40.0;
                y = area.y + margin + 24.0;
            }
            scene.text(
                x,
                y,
                heading,
                Rgba::WHITE.with_alpha(0.8),
                15.0,
                crate::scene::Align::Left,
            );
            y += 24.0;
            for bind in list {
                scene.text(
                    x + 8.0,
                    y,
                    shortcut_label(bind),
                    Rgba::ACCENT,
                    13.0,
                    crate::scene::Align::Left,
                );
                scene.text(
                    x + 210.0,
                    y,
                    describe_action(bind),
                    Rgba::WHITE.with_alpha(0.82),
                    13.0,
                    crate::scene::Align::Left,
                );
                y += 22.0;
            }
            y += 18.0;
        }
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(mods: u32, key: &str, dispatcher: &str, arg: &str) -> HyprBind {
        HyprBind {
            modmask: mods,
            key: key.into(),
            dispatcher: dispatcher.into(),
            arg: arg.into(),
            ..Default::default()
        }
    }

    #[test]
    fn shortcuts_read_in_a_familiar_order() {
        let label = shortcut_label(&bind(
            htlx_hypr::binds::SUPER | htlx_hypr::binds::SHIFT,
            "T",
            "exec",
            "htlx always-on-top",
        ));
        assert_eq!(label, "Super + Shift + T");
    }

    #[test]
    fn bare_keys_have_no_modifier_prefix() {
        assert_eq!(shortcut_label(&bind(0, "space", "exec", "htlx run")), "Space");
    }

    #[test]
    fn actions_are_described_not_dumped() {
        assert_eq!(
            describe_action(&bind(64, "Q", "killactive", "")),
            "close the window"
        );
        assert_eq!(
            describe_action(&bind(64, "1", "workspace", "1")),
            "workspace 1"
        );
        assert_eq!(
            describe_action(&bind(64, "T", "exec", "htlx always-on-top")),
            "htlx always-on-top"
        );
    }

    #[test]
    fn long_commands_are_shortened() {
        let long = describe_action(&bind(
            64,
            "X",
            "exec",
            "some-very-long-command --with --many --arguments --that --go --on",
        ));
        assert!(long.chars().count() <= 46, "{long}");
        assert!(long.ends_with('…'));
    }

    #[test]
    fn organising_separates_window_binds_globals_and_submaps() {
        let binds = vec![
            bind(64, "T", "exec", "htlx always-on-top"),
            bind(64, "R", "exec", "kitty -e thing"),
            bind(64, "W", "submap", "resize"),
            HyprBind {
                submap: "resize".into(),
                ..bind(0, "left", "resizeactive", "-10 0")
            },
        ];
        let groups = organise(&binds, Some("kitty"));
        let headings: Vec<&str> = groups.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(headings[0], "For kitty");
        assert!(headings.iter().any(|name| name.starts_with("Submap: resize")));
        let global = groups
            .iter()
            .find(|(name, _)| name == "Global shortcuts")
            .expect("global group");
        assert!(global.1.iter().all(|bind| !bind.arg.contains("kitty")));
    }

    #[test]
    fn empty_input_produces_no_groups() {
        assert!(organise(&[], None).is_empty());
    }
}
