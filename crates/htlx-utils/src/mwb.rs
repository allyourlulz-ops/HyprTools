//! Mouse Without Borders: one keyboard and mouse across two machines.
//!
//! The host reads its own input devices and streams events over a TCP link; the
//! client replays them into a virtual device through uinput.
//!
//! With an edge configured, the host hands input over only when its pointer
//! reaches that edge: the client's pointer enters at its opposite edge at the
//! same place along it, and what the host reads is injected there. When the
//! client's pointer returns to that edge, it hands control back and the host's
//! pointer comes back to its edge. Both ends need a virtual pointer (uinput):
//! the client to place the pointer and inject, the host to put its own pointer
//! back on return. Without one the link falls back to what it always was:
//! stream everything from the start and stop the host by hand.
//!
//! The wire format is newline-delimited JSON so it can be debugged with `nc`.

use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use htlx_core::util;
use htlx_hypr::{Hypr, Rect};
use htlx_input::evdev::{self, EV_KEY, EV_REL};
use htlx_input::keys::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, REL_X, REL_Y, REL_WHEEL};
use htlx_input::{Injector, InjectorKind, Reader};

use crate::clipboard;
use crate::overlay;
use crate::scene::Scene;
use crate::Ctx;

// Not `Eq`: `offset` is an `f64`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Message {
    Key { c: u16, v: i32 },
    Button { c: u16, v: i32 },
    Move { dx: i32, dy: i32 },
    Scroll { d: i32 },
    /// A greeting: the host sends it first, and the client echoes it so the
    /// host can name the machine that has joined.
    Hello { version: u32, host: String },
    /// Control arrives here: the pointer enters at `edge` at `offset` (0 to 1
    /// along it) and what follows is injected.
    Enter { edge: String, offset: f64 },
    /// Control goes back: the pointer reached its return edge at `offset`
    /// (0 to 1 along it).
    Return { offset: f64 },
    /// The clipboard's text changed on the sender: put it on the clipboard
    /// here.
    Clipboard { text: String },
}

pub const PROTOCOL_VERSION: u32 = 1;

/// Largest single wire message accepted from the peer: large enough for a
/// clipboard transfer, small enough that a peer cannot grow memory without bound.
const MAX_WIRE_LINE: usize = 8 * 1024 * 1024;

/// Turn a raw input event into a message, if it is one we forward.
pub fn to_message(kind: u16, code: u16, value: i32) -> Option<Message> {
    match kind {
        EV_KEY => match code {
            BTN_LEFT | BTN_RIGHT | BTN_MIDDLE => Some(Message::Button { c: code, v: value }),
            0..=0x2ff if is_forwardable_key(code) => Some(Message::Key { c: code, v: value }),
            _ => None,
        },
        EV_REL => match code {
            REL_X => Some(Message::Move { dx: value, dy: 0 }),
            REL_Y => Some(Message::Move { dx: 0, dy: value }),
            REL_WHEEL => Some(Message::Scroll { d: value }),
            _ => None,
        },
        _ => None,
    }
}

fn is_forwardable_key(code: u16) -> bool {
    // Skip keys the compositor or firmware already handles locally.
    !matches!(code, 116 | 143 | 119 | 0)
}

// ---------------------------------------------------------------- edges

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn parse(name: &str) -> Option<Edge> {
        match name.trim().to_ascii_lowercase().as_str() {
            "left" => Some(Edge::Left),
            "right" => Some(Edge::Right),
            "top" => Some(Edge::Top),
            "bottom" => Some(Edge::Bottom),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Right => "right",
            Edge::Top => "top",
            Edge::Bottom => "bottom",
        }
    }

    /// The edge where a pointer leaving this one arrives on the other machine.
    pub fn opposite(self) -> Edge {
        match self {
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
        }
    }
}

/// How close to an edge, in pixels, the pointer counts as having reached it.
pub const EDGE_REACH: f64 = 2.0;

/// How far the pointer must move in from an edge before that edge counts as
/// reached again: a pointer standing on the edge has not "reached" it twice.
pub const EDGE_CLEAR: f64 = 6.0;

/// Edge checks happen at most this often while the pointer keeps moving.
const EDGE_CHECK_EVERY: Duration = Duration::from_millis(25);

/// How long the "who has control" overlay stays up.
const ANNOUNCE_FOR: Duration = Duration::from_millis(1200);

/// Steps a warp may take; each one reads the pointer back.
const WARP_STEPS: usize = 12;

/// The rectangle enclosing every monitor: the desktop a pointer can reach.
pub fn desktop_bounds(monitors: &[Rect]) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for monitor in monitors.iter().filter(|monitor| !monitor.is_empty()) {
        bounds = Some(match bounds {
            None => *monitor,
            Some(current) => {
                let left = current.x.min(monitor.x);
                let top = current.y.min(monitor.y);
                let right = current.right().max(monitor.right());
                let bottom = current.bottom().max(monitor.bottom());
                Rect::new(left, top, right - left, bottom - top)
            }
        });
    }
    bounds
}

/// How far `point` is from `edge`, in pixels; negative when it is past it.
pub fn distance_to(edge: Edge, bounds: Rect, point: (f64, f64)) -> f64 {
    match edge {
        Edge::Left => point.0 - bounds.x,
        Edge::Right => bounds.right() - 1.0 - point.0,
        Edge::Top => point.1 - bounds.y,
        Edge::Bottom => bounds.bottom() - 1.0 - point.1,
    }
}

/// Where `point` sits along `edge`, from 0 at its start to 1 at its end.
pub fn along(edge: Edge, bounds: Rect, point: (f64, f64)) -> f64 {
    let value = match edge {
        Edge::Left | Edge::Right => (point.1 - bounds.y) / (bounds.h - 1.0).max(1.0),
        Edge::Top | Edge::Bottom => (point.0 - bounds.x) / (bounds.w - 1.0).max(1.0),
    };
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The point on `edge` at `offset` along it. Opposite edges share the scale,
/// so an offset carries from one machine to the other unchanged.
pub fn point_on(edge: Edge, bounds: Rect, offset: f64) -> (f64, f64) {
    let offset = if offset.is_finite() {
        offset.clamp(0.0, 1.0)
    } else {
        0.5
    };
    match edge {
        Edge::Left => (bounds.x, bounds.y + offset * (bounds.h - 1.0)),
        Edge::Right => (bounds.right() - 1.0, bounds.y + offset * (bounds.h - 1.0)),
        Edge::Top => (bounds.x + offset * (bounds.w - 1.0), bounds.y),
        Edge::Bottom => (bounds.x + offset * (bounds.w - 1.0), bounds.bottom() - 1.0),
    }
}

/// Fires once when the pointer reaches its edge.
///
/// A pointer resting against the edge must not fire on every check, and the
/// pointer that just arrived there must not bounce straight back: the watch
/// fires only after the pointer has been seen clear of the edge.
pub struct EdgeWatch {
    edge: Edge,
    armed: bool,
}

impl EdgeWatch {
    /// A watch for a pointer that is clear of the edge and may reach it.
    pub fn new(edge: Edge) -> Self {
        Self { edge, armed: true }
    }

    /// A watch for a pointer that is at the edge now: it must leave first.
    pub fn waiting(edge: Edge) -> Self {
        Self { edge, armed: false }
    }

    pub fn edge(&self) -> Edge {
        self.edge
    }

    /// Feed the pointer's position; true on the check where it has reached
    /// the edge.
    pub fn update(&mut self, bounds: Rect, position: (f64, f64)) -> bool {
        let distance = distance_to(self.edge, bounds, position);
        if distance > EDGE_CLEAR {
            self.armed = true;
            false
        } else if self.armed && distance <= EDGE_REACH {
            self.armed = false;
            true
        } else {
            false
        }
    }
}

/// The relative motion that moves `position` toward `target`, scaled by
/// `scale`. `None` once the pointer is within a pixel of the target.
pub fn warp_step(position: (f64, f64), target: (f64, f64), scale: f64) -> Option<(i32, i32)> {
    let dx = target.0 - position.0;
    let dy = target.1 - position.1;
    if dx.abs() <= 1.0 && dy.abs() <= 1.0 {
        return None;
    }
    let step = |delta: f64| -> i32 {
        let scaled = (delta * scale).round() as i32;
        // A step that rounds to nothing would vanish; move a whole pixel.
        if scaled == 0 && delta.abs() > 1.0 {
            delta.signum() as i32
        } else {
            scaled
        }
    };
    Some((step(dx), step(dy)))
}

/// Move the pointer to `target` through `pointer`, reading the position back
/// after every step.
///
/// Only relative motion can be injected and a compositor may scale it, so the
/// step is halved whenever one overshoots, and the warp stops as soon as the
/// pointer arrives or stops following (held against an edge).
fn warp_to(hypr: &Hypr, pointer: &Injector, target: (f64, f64)) -> Option<(f64, f64)> {
    let mut position = hypr.cursor_pos().ok()?;
    let mut scale = 1.0;
    for _ in 0..WARP_STEPS {
        let Some((dx, dy)) = warp_step(position, target, scale) else {
            break;
        };
        pointer.move_by(dx, dy).ok()?;
        let next = hypr.cursor_pos().ok()?;
        if (next.0 - position.0).abs() + (next.1 - position.1).abs() < 0.5 {
            return Some(next);
        }
        let overshot = (target.0 - next.0) * (target.0 - position.0) < 0.0
            || (target.1 - next.1) * (target.1 - position.1) < 0.0;
        if overshot {
            scale *= 0.5;
        }
        position = next;
    }
    Some(position)
}

// ---------------------------------------------------------------- the link

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub version: u32,
    pub host: String,
}

pub enum Action {
    /// Listen and forward this machine's input.
    Host { port: u16 },
    /// Connect and receive input into this machine.
    Join { address: String },
    Status,
    /// Paint the "who has control" overlay. Started by host and join, not by
    /// users.
    Announce { name: String },
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    match action {
        Action::Host { port } => host(port, ctx),
        Action::Join { address } => join(&address, ctx),
        Action::Status => {
            let module = ctx.module("mouse-without-borders");
            println!(
                "Protocol version {PROTOCOL_VERSION}; default port {}",
                module.i64_or("port", 24_800)
            );
            println!(
                "Hands input over at the {} edge of this machine.",
                module.str_or("edge", "right")
            );
            println!(
                "Host with `htlx mouse-without-borders host`, join with `... join 192.168.1.20:24800`."
            );
            Ok(())
        }
        Action::Announce { name } => announce_overlay(&name, ctx),
    }
}

/// Where this machine's pointer moves, as Hyprland reports it.
struct Desk {
    hypr: Hypr,
    bounds: Rect,
}

impl Desk {
    fn new(ctx: &Ctx) -> Option<Desk> {
        let hypr = ctx.hypr().ok()?;
        let rects: Vec<Rect> = hypr
            .monitors()
            .ok()?
            .iter()
            .map(|monitor| monitor.rect())
            .collect();
        let bounds = desktop_bounds(&rects)?;
        Some(Desk {
            hypr: hypr.clone(),
            bounds,
        })
    }

    fn position(&self) -> Option<(f64, f64)> {
        self.hypr.cursor_pos().ok()
    }

    fn warp_to(&self, pointer: &Injector, target: (f64, f64)) -> Option<(f64, f64)> {
        warp_to(&self.hypr, pointer, target)
    }
}

/// What the host needs to hand input over and to take it back.
struct Handover {
    desk: Desk,
    /// Puts this machine's pointer back on its edge when input returns.
    pointer: Injector,
    edge: Edge,
}

impl Handover {
    fn warp(&self, offset: f64) -> Option<(f64, f64)> {
        let target = point_on(self.edge, self.desk.bounds, offset);
        self.desk.warp_to(&self.pointer, target)
    }
}

/// What the peer has said, read by the host's input loop.
#[derive(Default)]
struct PeerState {
    name: Mutex<Option<String>>,
    /// The peer has control and has not handed it back yet.
    remote: AtomicBool,
}

/// The sending half of the link, shared by the input loop and the clipboard
/// watcher so two lines never interleave on the socket.
#[derive(Clone)]
struct Link {
    stream: Arc<Mutex<TcpStream>>,
}

impl Link {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream: Arc::new(Mutex::new(stream)),
        }
    }

    fn send(&self, message: &Message) -> Result<()> {
        let line = serde_json::to_string(message)?;
        let mut stream = self
            .stream
            .lock()
            .map_err(|_| anyhow!("the link lock was poisoned"))?;
        writeln!(stream, "{line}")?;
        stream.flush()?;
        Ok(())
    }
}

/// How often this machine's clipboard is read while a link is up. A copy
/// settles in a few milliseconds, so this is imperceptible and needs no
/// helper process.
const CLIPBOARD_POLL: Duration = Duration::from_millis(250);

/// The clipboard text the two machines last agreed on, so text that arrived
/// from the peer is not sent straight back to it.
#[derive(Debug, Default)]
pub struct ClipboardSync {
    known: String,
}

impl ClipboardSync {
    pub fn new(known: &str) -> Self {
        Self {
            known: known.to_string(),
        }
    }

    /// The local clipboard now holds `text`: true when it is new and should be
    /// sent to the peer. An empty clipboard is not shared.
    pub fn local(&mut self, text: &str) -> bool {
        if text.is_empty() || text == self.known {
            return false;
        }
        self.known = text.to_string();
        true
    }

    /// Text arrived from the peer: true when the clipboard should be given it,
    /// and remembered so the watcher does not send it back.
    pub fn remote(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let changed = text != self.known;
        self.known = text.to_string();
        changed
    }
}

fn share_clipboard(ctx: &Ctx) -> bool {
    ctx.module("mouse-without-borders")
        .bool_or("share_clipboard", true)
}

fn clipboard_available() -> bool {
    util::which("wl-copy") && util::which("wl-paste")
}

/// Start watching this machine's clipboard and putting the peer's text on it.
/// Returns the shared state the peer's messages update; nothing starts when
/// the option is off or `wl-clipboard` is missing.
fn start_clipboard(ctx: &Ctx, link: &Link) -> Option<Arc<Mutex<ClipboardSync>>> {
    if !share_clipboard(ctx) {
        return None;
    }
    if !clipboard_available() {
        eprintln!("mwb: clipboard sharing needs wl-clipboard (wl-copy and wl-paste)");
        return None;
    }
    let initial = clipboard::paste().unwrap_or_default();
    let sync = Arc::new(Mutex::new(ClipboardSync::new(&initial)));
    let watch_sync = sync.clone();
    let watch_link = link.clone();
    std::thread::spawn(move || {
        while send_local_clipboard(&watch_link, &watch_sync) {
            std::thread::sleep(CLIPBOARD_POLL);
        }
    });
    Some(sync)
}

/// Read this machine's clipboard and send it if it changed. False once the
/// link is gone.
fn send_local_clipboard(link: &Link, sync: &Mutex<ClipboardSync>) -> bool {
    let Ok(mut state) = sync.lock() else {
        return false;
    };
    let Ok(text) = clipboard::paste() else {
        return true;
    };
    if !state.local(&text) {
        return true;
    }
    drop(state);
    link.send(&Message::Clipboard { text }).is_ok()
}

/// Put text that arrived from the peer on this machine's clipboard.
fn apply_remote_clipboard(sync: Option<&Arc<Mutex<ClipboardSync>>>, text: &str) {
    let Some(sync) = sync else {
        return;
    };
    let Ok(mut state) = sync.lock() else {
        return;
    };
    // The clipboard is written while the lock is held, so the watcher cannot
    // read the old text in between and send it back as if it were new.
    if state.remote(text) && clipboard_available() {
        let _ = clipboard::copy(text);
    }
}

fn host(port: u16, ctx: &Ctx) -> Result<()> {
    let keyboards: Vec<_> = evdev::devices()
        .into_iter()
        .filter(|path| evdev::is_keyboard(path))
        .collect();
    if keyboards.is_empty() {
        bail!(
            "no readable input devices: add your user to the `input` group \
             (`sudo usermod -aG input $USER`) and log in again"
        );
    }

    let edge_name = ctx.module("mouse-without-borders").str_or("edge", "right");
    let edge = Edge::parse(&edge_name);
    if edge.is_none() {
        eprintln!("mwb: unknown edge `{edge_name}`, so edge switching is off");
    }

    let listener = TcpListener::bind(("0.0.0.0", port))
        .with_context(|| format!("listening on port {port}"))?;
    println!("Waiting for a peer on port {port}…");
    ctx.notify(&format!("Mouse Without Borders: waiting on {port}"));

    let (stream, peer) = listener.accept().context("accepting a peer")?;
    println!("Peer connected from {peer}.");

    let link = Link::new(stream.try_clone().context("duplicating the link")?);
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        host: hostname(),
    };
    link.send(&greeting)?;

    // Handing over and taking back both need a virtual pointer on this
    // machine, and Hyprland for the pointer's position. Anything missing
    // means the link streams everything from the start, as it always did.
    let handover = match (edge, Desk::new(ctx)) {
        (Some(edge), Some(desk)) => match Injector::new(InjectorKind::Pointer) {
            Ok(pointer) => Some(Arc::new(Handover {
                desk,
                pointer,
                edge,
            })),
            Err(err) => {
                eprintln!("mwb: no virtual pointer, so edge switching is off: {err}");
                None
            }
        },
        _ => None,
    };

    let clipboard_sync = start_clipboard(ctx, &link);

    let peer_state = Arc::new(PeerState::default());
    {
        let stream = stream.try_clone().context("duplicating the link")?;
        let peer_state = peer_state.clone();
        let handover = handover.clone();
        let clipboard_sync = clipboard_sync.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            loop {
                let line = match util::read_line_limited(&mut reader, MAX_WIRE_LINE) {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(_) => break,
                };
                if line.trim().is_empty() {
                    continue;
                }
                let message: Message = match serde_json::from_str(&line) {
                    Ok(message) => message,
                    Err(_) => continue,
                };
                match message {
                    Message::Hello { version, host } => {
                        if version != PROTOCOL_VERSION {
                            eprintln!(
                                "mwb: {host} speaks protocol {version}, this build speaks {PROTOCOL_VERSION}"
                            );
                        }
                        if let Ok(mut name) = peer_state.name.lock() {
                            *name = Some(host);
                        }
                    }
                    Message::Return { offset } => {
                        // Take control back first, so the events that follow
                        // stay on this machine, then put the pointer back on
                        // the edge it returns by.
                        peer_state.remote.store(false, Ordering::SeqCst);
                        if let Some(handover) = &handover {
                            handover.warp(offset);
                        }
                    }
                    Message::Clipboard { text } => {
                        apply_remote_clipboard(clipboard_sync.as_ref(), &text);
                    }
                    _ => {}
                }
            }
            // The peer is gone: this machine has control again.
            peer_state.remote.store(false, Ordering::SeqCst);
        });
    }

    let mut readers: Vec<Reader> = keyboards
        .iter()
        .filter_map(|path| Reader::open(path).ok())
        .collect();
    let mut buffer = Vec::new();
    // With no handover set up, everything is streamed from the start as it
    // always was: the peer has the input until the host is stopped.
    let mut streaming = handover.is_none();
    let mut watch = handover.as_ref().map(|h| EdgeWatch::waiting(h.edge));
    let mut checked: Option<Instant> = None;

    loop {
        // A hand-back that arrived while waiting for input.
        if streaming && handover.is_some() && !peer_state.remote.load(Ordering::SeqCst) {
            streaming = false;
            watch = handover.as_ref().map(|h| EdgeWatch::waiting(h.edge));
        }

        let mut moved = false;
        for reader in readers.iter_mut() {
            let Ok(_) = reader.read(&mut buffer) else {
                continue;
            };
            for event in buffer.drain(..) {
                if event.kind == EV_REL {
                    moved = true;
                }
                if streaming {
                    if let Some(message) = to_message(event.kind, event.code, event.value) {
                        if link.send(&message).is_err() {
                            println!("Peer disconnected.");
                            return Ok(());
                        }
                    }
                }
            }
        }

        // A hand-back that arrived during this batch stops the stream here.
        if streaming && handover.is_some() && !peer_state.remote.load(Ordering::SeqCst) {
            streaming = false;
            watch = handover.as_ref().map(|h| EdgeWatch::waiting(h.edge));
        }

        if streaming || !moved {
            continue;
        }
        let Some(handover) = &handover else {
            continue;
        };
        let Some(watch) = &mut watch else {
            continue;
        };
        let due = checked
            .map(|at| at.elapsed() >= EDGE_CHECK_EVERY)
            .unwrap_or(true);
        if !due {
            continue;
        }
        let Some(position) = handover.desk.position() else {
            continue;
        };
        checked = Some(Instant::now());
        if !watch.update(handover.desk.bounds, position) {
            continue;
        }

        // The pointer has reached the edge: hand input to the peer.
        let enter = Message::Enter {
            edge: handover.edge.opposite().as_str().to_string(),
            offset: along(handover.edge, handover.desk.bounds, position),
        };
        link.send(&enter)?;
        peer_state.remote.store(true, Ordering::SeqCst);
        streaming = true;
        // The pointer is on the edge now: it has to leave before that edge
        // hands over again.
        *watch = EdgeWatch::waiting(handover.edge);
        let name = peer_state
            .name
            .lock()
            .ok()
            .and_then(|name| name.clone())
            .unwrap_or_else(|| "the other machine".to_string());
        announce(&name);
    }
}

fn join(address: &str, ctx: &Ctx) -> Result<()> {
    let address = if address.contains(':') {
        address.to_string()
    } else {
        format!("{address}:24800")
    };
    let stream = TcpStream::connect(&address)
        .with_context(|| format!("connecting to {address}"))?;
    stream.set_nodelay(true).ok();
    println!("Connected to {address}.");

    let injector = Injector::new(InjectorKind::Pointer)
        .context("creating a virtual pointer (needed to receive input)")?;
    let keyboard = Injector::new(InjectorKind::Keyboard).ok();
    let _ = &keyboard;

    // Who just arrived: the host names this machine when it hands over.
    let link = Link::new(stream.try_clone().context("duplicating the link")?);
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        host: hostname(),
    };
    link.send(&greeting)?;

    // Where this machine's pointer moves. Without Hyprland the link still
    // works as before: everything is injected, and nothing returns by itself.
    let desk = Desk::new(ctx);
    let clipboard_sync = start_clipboard(ctx, &link);

    let mut host = "the host".to_string();
    let mut controlling = true;
    let mut watch: Option<EdgeWatch> = None;
    let mut checked: Option<Instant> = None;

    let mut reader = BufReader::new(stream);
    loop {
        let Some(line) =
            util::read_line_limited(&mut reader, MAX_WIRE_LINE).context("reading from the host")?
        else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let message: Message = serde_json::from_str(&line)
            .with_context(|| format!("decoding `{line}`"))?;
        match message {
            Message::Hello { version, host: name } => {
                if version != PROTOCOL_VERSION {
                    bail!(
                        "{name} speaks protocol {version}, this build speaks {PROTOCOL_VERSION}"
                    );
                }
                println!("Linked with {name}.");
                ctx.notify(&format!("Linked with {name}"));
                host = name;
            }
            Message::Enter { edge, offset } => {
                controlling = true;
                watch = match (Edge::parse(&edge), &desk) {
                    (Some(edge), Some(desk)) => {
                        // Enter at the edge the host named, at the same place
                        // along it. The pointer leaves by the edge it came in.
                        let target = point_on(edge, desk.bounds, offset);
                        desk.warp_to(&injector, target);
                        Some(EdgeWatch::waiting(edge))
                    }
                    _ => None,
                };
            }
            Message::Move { dx, dy } => {
                if !controlling {
                    continue;
                }
                injector.move_by(dx, dy).ok();

                // Has the pointer reached the edge it came in by? That is the
                // hand-back to the host.
                let due = checked
                    .map(|at| at.elapsed() >= EDGE_CHECK_EVERY)
                    .unwrap_or(true);
                if !due {
                    continue;
                }
                let (Some(active), Some(desk)) = (&mut watch, &desk) else {
                    continue;
                };
                let Some(position) = desk.position() else {
                    continue;
                };
                checked = Some(Instant::now());
                if !active.update(desk.bounds, position) {
                    continue;
                }
                let offset = along(active.edge(), desk.bounds, position);
                controlling = false;
                watch = None;
                let back = Message::Return { offset };
                link.send(&back)?;
                announce(&host);
            }
            Message::Button { c, v } => {
                if controlling {
                    injector.button(c, v == 1).ok();
                }
            }
            Message::Scroll { d } => {
                if controlling {
                    injector.scroll(d).ok();
                }
            }
            Message::Key { c, v } => {
                if controlling {
                    match &keyboard {
                        Some(keyboard) => keyboard.key(c, v == 1).ok(),
                        None => injector.button(c, v == 1).ok(),
                    };
                }
            }
            Message::Clipboard { text } => {
                apply_remote_clipboard(clipboard_sync.as_ref(), &text);
            }
            // Only a client sends this; the host never sends it to one.
            Message::Return { .. } => {}
        }
    }
    println!("Host disconnected.");
    Ok(())
}

/// The "who has control" overlay, in a process of its own so the link's loop
/// is never held up by a window.
fn announce_overlay(name: &str, ctx: &Ctx) -> Result<()> {
    let area = ctx
        .hypr()
        .ok()
        .and_then(|hypr| hypr.focused_monitor().ok())
        .map(|monitor| monitor.rect())
        .unwrap_or_else(|| Rect::new(0.0, 0.0, 1920.0, 1080.0));
    let text = format!("Control: {name}");
    let started = Instant::now();

    overlay::Overlay::new(overlay::OverlayConfig {
        title: "HTLX Mouse Without Borders".into(),
        backdrop: None,
        origin: (0.0, 0.0),
        crosshair: false,
        escape_cancels: true,
    })
    .tick_every(50, move |scene, control| {
        scene.clear();
        draw_control(scene, area, &text);
        if started.elapsed() >= ANNOUNCE_FOR {
            control.quit_ok();
        }
    })
    .run(|_, _, _| {})?;
    Ok(())
}

/// Start the overlay that names the machine that now has control.
fn announce(name: &str) {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let _ = std::process::Command::new(executable)
        .args(["mouse-without-borders", "announce", name])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// The label itself: a badge centred near the top of the monitor.
pub fn draw_control(scene: &mut Scene, area: Rect, text: &str) {
    let size = 22.0;
    let padding = size * 0.5;
    let width = size * 0.62 * text.chars().count() as f64 + padding * 2.0;
    let x = area.x + ((area.w - width) / 2.0).max(0.0);
    let y = area.y + (area.h * 0.12).round();
    scene.badge(x, y, text, size);
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_else(|_| "unknown host".into())
}

/// Is the `input` group reachable? Used for the dashboard's readiness line.
pub fn input_available() -> bool {
    !evdev::devices().is_empty() && util::which("htlx")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_over_json() {
        for message in [
            Message::Key { c: 30, v: 1 },
            Message::Button { c: BTN_LEFT, v: 1 },
            Message::Move { dx: 4, dy: -3 },
            Message::Scroll { d: 2 },
            Message::Hello {
                version: PROTOCOL_VERSION,
                host: "box".into(),
            },
            Message::Enter {
                edge: "left".into(),
                offset: 0.25,
            },
            Message::Return { offset: 0.5 },
            Message::Clipboard {
                text: "hello from the other side".into(),
            },
        ] {
            let line = serde_json::to_string(&message).unwrap();
            assert!(!line.contains('\n'));
            let back: Message = serde_json::from_str(&line).unwrap();
            assert_eq!(back, message);
        }
    }

    #[test]
    fn raw_events_map_to_the_right_message() {
        assert_eq!(
            to_message(EV_KEY, BTN_LEFT, 1),
            Some(Message::Button { c: BTN_LEFT, v: 1 })
        );
        assert_eq!(
            to_message(EV_KEY, 30, 1),
            Some(Message::Key { c: 30, v: 1 })
        );
        assert_eq!(
            to_message(EV_REL, REL_Y, -5),
            Some(Message::Move { dx: 0, dy: -5 })
        );
        assert_eq!(to_message(EV_REL, 6, 1), None, "horizontal wheel is not forwarded");
        assert_eq!(to_message(0, 0, 0), None);
    }

    #[test]
    fn protocol_tag_is_stable() {
        let json = serde_json::to_string(&Message::Move { dx: 1, dy: 2 }).unwrap();
        assert_eq!(json, r#"{"t":"move","dx":1,"dy":2}"#);

        let enter = serde_json::to_string(&Message::Enter {
            edge: "left".into(),
            offset: 0.5,
        })
        .unwrap();
        assert_eq!(enter, r#"{"t":"enter","edge":"left","offset":0.5}"#);

        let back = serde_json::to_string(&Message::Return { offset: 0.25 }).unwrap();
        assert_eq!(back, r#"{"t":"return","offset":0.25}"#);

        let clip = serde_json::to_string(&Message::Clipboard { text: "hi".into() }).unwrap();
        assert_eq!(clip, r#"{"t":"clipboard","text":"hi"}"#);
    }

    #[test]
    fn edges_pair_up_and_parse() {
        assert_eq!(Edge::parse("Right"), Some(Edge::Right));
        assert_eq!(Edge::parse(" top "), Some(Edge::Top));
        assert_eq!(Edge::parse("middle"), None);
        assert_eq!(Edge::Right.opposite(), Edge::Left);
        assert_eq!(Edge::Left.opposite(), Edge::Right);
        assert_eq!(Edge::Top.opposite(), Edge::Bottom);
        assert_eq!(Edge::Bottom.opposite(), Edge::Top);
        assert_eq!(Edge::Bottom.as_str(), "bottom");
    }

    #[test]
    fn desktop_bounds_encloses_every_monitor() {
        let monitors = [
            Rect::new(0.0, 0.0, 1920.0, 1080.0),
            Rect::new(1920.0, 0.0, 2560.0, 1440.0),
        ];
        assert_eq!(
            desktop_bounds(&monitors),
            Some(Rect::new(0.0, 0.0, 4480.0, 1440.0))
        );
        assert_eq!(desktop_bounds(&[]), None);
        assert_eq!(desktop_bounds(&[Rect::new(0.0, 0.0, 0.0, 0.0)]), None);
    }

    #[test]
    fn a_place_on_an_edge_reads_back_as_the_same_place() {
        let bounds = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            for offset in [0.0, 0.25, 0.5, 1.0] {
                let point = point_on(edge, bounds, offset);
                assert!(
                    distance_to(edge, bounds, point).abs() <= 1.0,
                    "{edge:?} {offset}"
                );
                assert!(
                    (along(edge, bounds, point) - offset).abs() < 1e-9,
                    "{edge:?} {offset}"
                );
            }
        }
        // Opposite edges share their scale, so an offset carries over.
        let there = point_on(Edge::Right, bounds, 0.3);
        assert!((along(Edge::Left, bounds, there) - 0.3).abs() < 1e-9);
    }

    #[test]
    fn the_edge_fires_once_and_only_after_the_pointer_leaves() {
        let bounds = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let mut watch = EdgeWatch::waiting(Edge::Right);
        // Standing on the edge at the start: nothing yet.
        assert!(!watch.update(bounds, (999.0, 400.0)));
        // Moving clear arms it.
        assert!(!watch.update(bounds, (900.0, 400.0)));
        // Coming back to the edge fires once...
        assert!(watch.update(bounds, (999.0, 400.0)));
        assert!(
            !watch.update(bounds, (998.0, 420.0)),
            "resting there does not fire again"
        );
        // ... and it has to leave before it can fire again.
        assert!(!watch.update(bounds, (900.0, 400.0)));
        assert!(watch.update(bounds, (999.0, 400.0)));
    }

    #[test]
    fn an_armed_watch_fires_at_the_edge_and_not_before() {
        let bounds = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let mut watch = EdgeWatch::new(Edge::Left);
        assert!(!watch.update(bounds, (10.0, 400.0)));
        assert!(watch.update(bounds, (0.0, 400.0)));
        assert!(!watch.update(bounds, (1.0, 400.0)));
        // The top edge is a different line: x does not matter to it.
        let mut top = EdgeWatch::new(Edge::Top);
        assert!(top.update(bounds, (500.0, 0.0)));
        assert!(!top.update(bounds, (500.0, 400.0)));
    }

    #[test]
    fn warping_steps_toward_the_target_and_stops_when_there() {
        assert_eq!(warp_step((100.0, 100.0), (100.0, 100.0), 1.0), None);
        assert_eq!(
            warp_step((100.0, 100.0), (100.5, 99.5), 1.0),
            None,
            "within a pixel is there"
        );
        assert_eq!(
            warp_step((100.0, 100.0), (300.0, 40.0), 1.0),
            Some((200, -60))
        );
        assert_eq!(
            warp_step((100.0, 100.0), (300.0, 40.0), 0.5),
            Some((100, -30)),
            "a halved scale halves the step"
        );
        assert_eq!(
            warp_step((100.0, 100.0), (101.2, 100.0), 1.0),
            Some((1, 0)),
            "rounds to the nearest pixel"
        );
        assert_eq!(
            warp_step((100.0, 100.0), (200.0, 100.0), 0.001),
            Some((1, 0)),
            "a step never rounds away to nothing"
        );
    }

    #[test]
    fn a_local_copy_is_sent_once() {
        let mut sync = ClipboardSync::new("start");
        assert!(!sync.local("start"), "the text the link started with is not news");
        assert!(sync.local("hello"));
        assert!(!sync.local("hello"), "the same text is not sent twice");
        assert!(sync.local("world"));
        assert!(!sync.local(""), "an empty clipboard is not shared");
    }

    #[test]
    fn text_from_the_peer_does_not_bounce_back() {
        let mut sync = ClipboardSync::new("start");
        assert!(sync.remote("from peer"));
        assert!(!sync.local("from peer"), "the watcher must not echo it back");
        assert!(!sync.remote("from peer"), "already on the clipboard");
        assert!(sync.remote("second"));
        assert!(!sync.local("second"));
    }

    #[test]
    fn a_local_copy_after_a_remote_one_is_shared_again() {
        let mut sync = ClipboardSync::new("");
        assert!(sync.remote("from peer"));
        assert!(sync.local("local copy"));
        assert!(sync.remote("from peer again"));
        assert!(!sync.local("from peer again"));
        assert!(!sync.remote(""), "an empty text from the peer is ignored");
    }

    #[test]
    fn the_control_label_is_centred_near_the_top_of_the_monitor() {
        let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let mut scene = Scene::new();
        draw_control(&mut scene, area, "Control: laptop");
        assert_eq!(scene.shapes.len(), 2, "{:?}", scene.shapes);
        match &scene.shapes[0] {
            crate::scene::Shape::Rect { x, y, w, .. } => {
                assert!(
                    (x + w / 2.0 - area.w / 2.0).abs() < 1.0,
                    "not centred: {x} + {w}"
                );
                assert!(*y < area.h / 2.0, "not near the top: {y}");
            }
            other => panic!("expected the badge panel, got {other:?}"),
        }
        match &scene.shapes[1] {
            crate::scene::Shape::Text { text, .. } => assert_eq!(text, "Control: laptop"),
            other => panic!("expected the badge text, got {other:?}"),
        }
    }
}
