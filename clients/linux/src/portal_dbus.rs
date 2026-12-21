//! Wayland backends over xdg-desktop-portal (Linux only): ScreenCast capture
//! (frames from PipeWire), RemoteDesktop input for drive mode, and the
//! GlobalShortcuts stop shortcut.
//!
//! Never run on real Linux by its author: cross-checked from macOS. Needs a
//! portal backend (GNOME, KDE, wlroots, Hyprland) and, for frames, the
//! `pipewire` feature.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::privacy::{CapturePlan, TargetBinding, WindowInfo};
use freefall_client_core::protocol::DisplayInfo;
use zbus::blocking::Connection;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

use crate::input::{Hid, HidInput, Op};
use crate::keysyms;
use crate::monitor;
use crate::pixels::{self, Canvas, PixelFormat};
use crate::portal::{self, Ask, CursorAt, DESTINATION, OBJECT, Opt, Stream};

fn e<E: std::fmt::Display>(err: E) -> String {
    format!("portal: {err}")
}

type Options<'a> = HashMap<&'a str, Value<'a>>;

/// A request's options: its handle token and `opts`.
fn options<'a>(token: &'a str, opts: &'a [(&'static str, Opt)]) -> Options<'a> {
    let mut o = Options::new();
    o.insert("handle_token", Value::from(token));
    for (key, value) in opts {
        let value = match value {
            Opt::U32(n) => Value::from(*n),
            Opt::Bool(b) => Value::from(*b),
            Opt::Str(t) => Value::from(t.as_str()),
        };
        o.insert(key, value);
    }
    o
}

/// The restore token in Start's results, when the portal kept the choice.
fn restore_token(results: &HashMap<String, OwnedValue>) -> Option<String> {
    match &**results.get("restore_token")? {
        Value::Str(t) if !t.is_empty() => Some(t.to_string()),
        _ => None,
    }
}

/// One portal session on the session bus (closed when dropped).
pub struct Portal {
    conn: Connection,
    tokens: u32,
}

/// A portal method call itself (not the user's answer) must not hang.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a Response may take: the user may be looking at a picker.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

impl Portal {
    pub fn connect() -> Result<Portal, String> {
        let conn = zbus::blocking::connection::Builder::session()
            .map_err(e)?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(e)?;
        Ok(Portal { conn, tokens: 0 })
    }

    fn token(&mut self) -> String {
        self.tokens += 1;
        format!("freefall_{}_{}", std::process::id(), self.tokens)
    }

    /// Call a portal method that answers through a Request object, and wait
    /// for its Response (the user may be looking at a dialog).
    fn request<B>(
        &self,
        iface: &str,
        method: &str,
        token: &str,
        body: &B,
    ) -> Result<HashMap<String, OwnedValue>, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let unique = self
            .conn
            .unique_name()
            .ok_or("no unique name on the session bus")?
            .to_string();
        let path = portal::request_path(&unique, token);
        let proxy = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&self.conn)
            .destination(DESTINATION)
            .map_err(e)?
            .path(path)
            .map_err(e)?
            .interface("org.freedesktop.portal.Request")
            .map_err(e)?
            .cache_properties(CacheProperties::No)
            .build()
            .map_err(e)?;
        // Subscribe before the call so the Response can not be missed; wait
        // for it on a helper thread so a portal that never answers times out.
        let mut responses = proxy.receive_signal("Response").map_err(e)?;
        let (answer, answered) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("freefall-portal-response".into())
            .spawn(move || {
                let _ = answer.send(responses.next());
            })
            .map_err(|err| format!("portal thread: {err}"))?;
        self.conn
            .call_method(Some(DESTINATION), OBJECT, Some(iface), method, body)
            .map_err(e)?;
        let msg = match answered.recv_timeout(RESPONSE_TIMEOUT) {
            Ok(Some(msg)) => msg,
            Ok(None) => return Err("the portal went away".into()),
            Err(_) => {
                return Err(format!(
                    "the portal did not answer {method} within {} s",
                    RESPONSE_TIMEOUT.as_secs()
                ));
            }
        };
        let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(e)?;
        portal::response(code)?;
        Ok(results)
    }

    fn session_handle(results: &HashMap<String, OwnedValue>) -> Result<OwnedObjectPath, String> {
        let v = results.get("session_handle").ok_or("no session handle")?;
        let s: String = match &**v {
            Value::Str(s) => s.to_string(),
            Value::ObjectPath(p) => p.to_string(),
            _ => return Err("bad session handle".into()),
        };
        OwnedObjectPath::try_from(s).map_err(e)
    }

    fn create_session(&mut self, iface: &str) -> Result<OwnedObjectPath, String> {
        let token = self.token();
        let session_token = self.token();
        let mut o = Options::new();
        o.insert("handle_token", Value::from(token.as_str()));
        o.insert("session_handle_token", Value::from(session_token.as_str()));
        let r = self.request(iface, "CreateSession", &token, &(o,))?;
        Self::session_handle(&r)
    }

    /// Start a screencast (and, for drive mode, remote input in the same
    /// session). Shows the compositor's picker unless the ask's restore
    /// token reopens an earlier choice.
    pub fn start(mut self, ask: &Ask) -> Result<PortalSession, String> {
        const SC: &str = "org.freedesktop.portal.ScreenCast";
        const RD: &str = "org.freedesktop.portal.RemoteDesktop";
        let session = self.create_session(if ask.remote { RD } else { SC })?;
        let handle = ObjectPath::from(&session);
        if ask.remote {
            let token = self.token();
            let opts = portal::device_options(ask);
            self.request(RD, "SelectDevices", &token, &(&handle, options(&token, &opts)))?;
        }
        // Some backends lack a cursor mode: the next one is asked for then.
        let mut cursor_metadata = false;
        let mut picked = Err("the portal offered no screencast source".to_string());
        for mode in portal::cursor_modes(ask) {
            let token = self.token();
            let opts = portal::source_options(ask, mode);
            picked = self.request(SC, "SelectSources", &token, &(&handle, options(&token, &opts)));
            if picked.is_ok() {
                cursor_metadata = mode == Some(portal::CURSOR_METADATA);
                break;
            }
        }
        picked?;
        let token = self.token();
        let results = self.request(
            if ask.remote { RD } else { SC },
            "Start",
            &token,
            &(&handle, "", options(&token, &[])),
        )?;
        let streams = results.get("streams").map(|v| parse_streams(v)).unwrap_or_default();
        let stream = streams.into_iter().next().ok_or("the portal started no stream")?;
        if ask.private && stream.source_type.is_some_and(|t| t != portal::SOURCE_WINDOW) {
            return Err("Private mode needs a window, and a whole screen was picked".into());
        }
        let fd: OwnedFd = self
            .conn
            .call_method(
                Some(DESTINATION),
                OBJECT,
                Some(SC),
                "OpenPipeWireRemote",
                &(&handle, Options::new()),
            )
            .map_err(e)?
            .body()
            .deserialize()
            .map_err(e)?;
        Ok(PortalSession {
            conn: self.conn,
            handle: session,
            stream,
            fd: Some(fd),
            restore_token: restore_token(&results),
            cursor_metadata,
        })
    }
}

fn parse_streams(v: &Value) -> Vec<Stream> {
    let v = if let Value::Value(inner) = v { &**inner } else { v };
    let Value::Array(items) = v else { return Vec::new() };
    let mut out = Vec::new();
    for item in items.iter() {
        let item = if let Value::Value(inner) = item { &**inner } else { item };
        let Value::Structure(s) = item else { continue };
        let (Some(Value::U32(node)), Some(Value::Dict(props))) = (s.fields().first(), s.fields().get(1)) else {
            continue;
        };
        let mut stream = Stream {
            node: *node,
            ..Default::default()
        };
        for (k, val) in props.iter() {
            let val = if let Value::Value(inner) = val { &**inner } else { val };
            let pair = |v: &Value| match v {
                Value::Structure(p) => match p.fields() {
                    [Value::I32(a), Value::I32(b)] => Some([*a, *b]),
                    _ => None,
                },
                _ => None,
            };
            match (k, val) {
                (Value::Str(k), v) if k.as_str() == "position" => stream.position = pair(v),
                (Value::Str(k), v) if k.as_str() == "size" => stream.size = pair(v),
                (Value::Str(k), Value::U32(t)) if k.as_str() == "source_type" => stream.source_type = Some(*t),
                (Value::Str(k), Value::U64(n)) if k.as_str() == "pipewire-serial" => stream.serial = Some(*n),
                _ => {}
            }
        }
        out.push(stream);
    }
    out
}

/// BindShortcuts results: `shortcuts` is `a(sa{sv})`; each id with its
/// `trigger_description` (empty when the compositor gives none).
fn parse_shortcuts(v: &Value) -> Vec<(String, String)> {
    let v = if let Value::Value(inner) = v { &**inner } else { v };
    let Value::Array(items) = v else { return Vec::new() };
    let mut out = Vec::new();
    for item in items.iter() {
        let item = if let Value::Value(inner) = item { &**inner } else { item };
        let Value::Structure(s) = item else { continue };
        let (Some(Value::Str(id)), Some(Value::Dict(props))) = (s.fields().first(), s.fields().get(1)) else {
            continue;
        };
        let mut trigger = String::new();
        for (k, val) in props.iter() {
            let val = if let Value::Value(inner) = val { &**inner } else { val };
            if let (Value::Str(k), Value::Str(t)) = (k, val)
                && k.as_str() == "trigger_description"
            {
                trigger = t.to_string();
            }
        }
        out.push((id.to_string(), trigger));
    }
    out
}

/// A started screencast (and remote desktop) session.
pub struct PortalSession {
    conn: Connection,
    handle: OwnedObjectPath,
    pub stream: Stream,
    /// The PipeWire remote; taken by the frame source.
    pub fd: Option<OwnedFd>,
    /// Reopens this choice without a dialog (asked with `persist`).
    pub restore_token: Option<String>,
    /// The cursor comes as metadata, not in the frames.
    pub cursor_metadata: bool,
}

impl PortalSession {
    fn notify<B>(&self, method: &str, body: &B) -> Result<(), String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.conn
            .call_method(
                Some(DESTINATION),
                OBJECT,
                Some("org.freedesktop.portal.RemoteDesktop"),
                method,
                body,
            )
            .map(|_| ())
            .map_err(e)
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        let _ = self.conn.call_method(
            Some(DESTINATION),
            &self.handle,
            Some("org.freedesktop.portal.Session"),
            "Close",
            &(),
        );
    }
}

// ------------------------------------------------------------------ frames

/// The newest frame PipeWire delivered.
#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

/// The newest cursor a stream reported and when it came, written by the
/// stream's thread and read by whoever watches for a takeover.
pub type CursorCell = Arc<Mutex<Option<(CursorAt, Instant)>>>;

pub trait FrameSource {
    fn latest(&self) -> Option<RawFrame>;
    /// The cursor metadata of the newest buffers, when the stream has any.
    fn cursor(&self) -> Option<CursorCell> {
        None
    }
}

/// Where a stream's cursor is, in global points, readable from any thread.
#[derive(Clone)]
pub struct CursorWatch {
    cell: CursorCell,
    stream: Stream,
}

impl CursorWatch {
    /// The position and when the buffer that carried it came.
    pub fn position(&self) -> Option<((f64, f64), Instant)> {
        let (at, seen) = (*self.cell.lock().ok()?)?;
        Some((self.stream.cursor_global(at)?, seen))
    }
}

/// Capture over a portal stream.
pub struct PortalCapture {
    session: Arc<PortalSession>,
    frames: Box<dyn FrameSource>,
    /// Private mode: the app instance the user picked the window for.
    target: Option<TargetBinding>,
}

impl PortalCapture {
    pub fn new(session: Arc<PortalSession>, frames: Box<dyn FrameSource>, target: Option<TargetBinding>) -> Self {
        PortalCapture {
            session,
            frames,
            target,
        }
    }

    fn frame_size(&self) -> Option<[u32; 2]> {
        self.frames.latest().map(|f| [f.width, f.height])
    }

    /// Where the cursor is, for a session that asked for it as metadata.
    pub fn cursor_watch(&self) -> Option<CursorWatch> {
        if !self.session.cursor_metadata {
            return None;
        }
        Some(CursorWatch {
            cell: self.frames.cursor()?,
            stream: self.session.stream.clone(),
        })
    }

    fn bounds(&self) -> Option<[f64; 4]> {
        let b = self.session.stream.bounds(self.frame_size())?;
        // A window stream is its own display: origin at 0,0.
        Some(if self.target.is_some() {
            [0.0, 0.0, b[2], b[3]]
        } else {
            b
        })
    }
}

impl Capture for PortalCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        let Some(b) = self.bounds() else { return Vec::new() };
        let scale = self.frame_size().map(|f| f[0] as f64 / b[2]).unwrap_or(1.0);
        vec![DisplayInfo {
            id: 1,
            width_pt: b[2],
            height_pt: b[3],
            scale,
            origin: [b[0], b[1]],
        }]
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == 1).then(|| self.bounds()).flatten()
    }

    fn windows(&self) -> Vec<WindowInfo> {
        match self.target {
            Some(t) => portal::private_window(&self.session.stream, t, self.frame_size()),
            None => Vec::new(),
        }
    }

    fn grab(&mut self, _display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.frames.latest().ok_or("no frame from the compositor yet")?;
        let bounds = self.bounds().ok_or("unknown stream size")?;
        let rgb = pixels::to_rgb(&f.data, f.width, f.height, f.stride, f.format)?;
        let full = Canvas {
            width: f.width,
            height: f.height,
            rgb,
        };
        // The plan's region in buffer pixels (HiDPI buffers are larger than points).
        let region = [
            plan.region[0] - bounds[0],
            plan.region[1] - bounds[1],
            plan.region[2],
            plan.region[3],
        ];
        let r = pixels::to_canvas(region, [0.0, 0.0, bounds[2], bounds[3]], [f.width, f.height]);
        let mut canvas = Canvas::black(r[2].max(1) as u32, r[3].max(1) as u32);
        canvas.paste(&full.rgb, full.width, full.height, -r[0], -r[1], [0, 0, r[2], r[3]]);
        let owner = match (plan.keep.is_some(), self.target) {
            (false, _) => None,
            // The compositor streams only the picked window.
            (true, Some(t)) if self.session.stream.source_type == Some(portal::SOURCE_WINDOW) => Some(t),
            (true, _) => return Err("Private mode without a window stream".into()),
        };
        let canvas = canvas.fit_width(pixels::frame_width());
        Ok(Frame {
            jpeg: canvas.jpeg(pixels::JPEG_QUALITY)?,
            width: canvas.width,
            height: canvas.height,
            owner,
        })
    }
}

// ------------------------------------------------------------------ drive-mode input

/// RemoteDesktop portal input for drive mode (the user allowed it in the
/// compositor's dialog). It lets go of the keys and buttons it holds
/// (`HidInput`).
pub type RemoteInput = HidInput<Remote>;

/// The RemoteDesktop devices of a portal session.
pub struct Remote {
    session: Arc<PortalSession>,
}

impl RemoteInput {
    pub fn new(session: Arc<PortalSession>) -> Self {
        HidInput::with(Remote { session })
    }
}

impl Hid for Remote {
    fn name(&self) -> &'static str {
        "portal-remote-desktop"
    }

    fn send(&mut self, op: &Op) -> Result<(), String> {
        let s = &self.session;
        let handle = ObjectPath::from(&s.handle);
        let origin = s.stream.position.unwrap_or([0, 0]);
        match *op {
            Op::Motion { x, y } => s.notify(
                "NotifyPointerMotionAbsolute",
                &(
                    &handle,
                    Options::new(),
                    s.stream.node,
                    x - origin[0] as f64,
                    y - origin[1] as f64,
                ),
            ),
            Op::Button { button, press } => s.notify(
                "NotifyPointerButton",
                &(&handle, Options::new(), keysyms::evdev_button(button), press as u32),
            ),
            Op::Scroll { x_button, count } => {
                let axis: u32 = if x_button >= 6 { 1 } else { 0 };
                let steps = if x_button == 4 || x_button == 6 {
                    -(count as i32)
                } else {
                    count as i32
                };
                s.notify("NotifyPointerAxisDiscrete", &(&handle, Options::new(), axis, steps))
            }
            Op::Key { keysym, press } => s.notify(
                "NotifyKeyboardKeysym",
                &(&handle, Options::new(), keysym as i32, press as u32),
            ),
            Op::Sleep { ms } => {
                std::thread::sleep(Duration::from_millis(ms));
                Ok(())
            }
        }
    }
}

// ------------------------------------------------------------------ shortcuts

const GLOBAL_SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

/// One shortcut to bind: id, description, preferred trigger.
type Wanted<'a> = (&'a str, &'a str, &'a str);

/// A GlobalShortcuts session with its shortcuts bound: the keys the
/// compositor bound to each, by id.
struct BoundSession {
    portal: Portal,
    session: OwnedObjectPath,
    bound: Vec<(String, String)>,
    app_id: String,
    registered: Result<(), String>,
}

impl BoundSession {
    /// A failure to bind any key, with why registering failed if it did.
    fn unbound(&self, err: String) -> String {
        monitor::bind_error(err, &self.app_id, &self.registered)
    }
}

fn bind_shortcuts(app_id: &str, wanted: &[Wanted]) -> Result<BoundSession, String> {
    let mut portal = Portal::connect()?;
    // An unsandboxed client must name an app id on the bus before it can bind
    // GlobalShortcuts; GNOME refuses with "An app id is required" (public
    // #906). Registering must be the connection's first portal call, and it
    // is best-effort: older portals have no Registry (monitor::bind_error).
    let registered = portal
        .conn
        .call_method(
            Some(DESTINATION),
            OBJECT,
            Some("org.freedesktop.host.portal.Registry"),
            "Register",
            &(app_id, Options::new()),
        )
        .map(|_| ())
        .map_err(e);
    let session = portal.create_session(GLOBAL_SHORTCUTS)?;
    let token = portal.token();
    let mut o = Options::new();
    o.insert("handle_token", Value::from(token.as_str()));
    let shortcuts: Vec<(&str, HashMap<&str, Value>)> = wanted
        .iter()
        .map(|(id, description, trigger)| {
            let mut props: HashMap<&str, Value> = HashMap::new();
            props.insert("description", Value::from(*description));
            props.insert("preferred_trigger", Value::from(*trigger));
            (*id, props)
        })
        .collect();
    let results = portal
        .request(
            GLOBAL_SHORTCUTS,
            "BindShortcuts",
            &token,
            &(ObjectPath::from(&session), shortcuts, "", o),
        )
        .map_err(|err| monitor::bind_error(err, app_id, &registered))?;
    let bound = results.get("shortcuts").map(|v| parse_shortcuts(v)).unwrap_or_default();
    Ok(BoundSession {
        portal,
        session,
        bound,
        app_id: app_id.into(),
        registered,
    })
}

/// Calls `on(id, options)` for each `signal` ("Activated" or "Deactivated")
/// of this session, on a thread of its own, until `on` returns false.
fn watch_shortcuts(
    s: &BoundSession,
    signal: &'static str,
    mut on: impl FnMut(&str, &HashMap<String, OwnedValue>) -> bool + Send + 'static,
) -> Result<(), String> {
    let proxy = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&s.portal.conn)
        .destination(DESTINATION)
        .map_err(e)?
        .path(OBJECT)
        .map_err(e)?
        .interface(GLOBAL_SHORTCUTS)
        .map_err(e)?
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(e)?;
    let signals = proxy.receive_signal(signal).map_err(e)?;
    // The connection stays open (and the session with it) while a thread listens.
    let (conn, session) = (s.portal.conn.clone(), s.session.clone());
    std::thread::Builder::new()
        .name(format!("freefall-shortcut-{}", signal.to_lowercase()))
        .spawn(move || {
            let _keep = conn;
            for msg in signals {
                let Ok((handle, id, _ts, options)) =
                    msg.body()
                        .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if handle == session && !on(&id, &options) {
                    return;
                }
            }
        })
        .map_err(|err| format!("shortcut thread: {err}"))?;
    Ok(())
}

/// Bind the stop shortcut through the GlobalShortcuts portal and report its
/// activations from a thread. Fails when the portal backend lacks it.
pub fn start_shortcut_monitor(tx: Sender<monitor::Signal>) -> Result<(), String> {
    let app_id = monitor::app_id(std::env::var("FREEFALL_APP_ID").ok());
    let s = bind_shortcuts(
        &app_id,
        &[(
            monitor::STOP_SHORTCUT_ID,
            "Stop Falling Fast (everything it is doing)",
            monitor::STOP_SHORTCUT_TRIGGER,
        )],
    )?;
    // Only a shortcut the compositor bound to real keys can stop the agent.
    monitor::bound_trigger(&s.bound).map_err(|err| s.unbound(err))?;
    watch_shortcuts(&s, "Activated", move |id, _| match monitor::shortcut_activated(id) {
        Some(ev) => tx.send(ev).is_ok(),
        None => true,
    })
}

/// The tray app's keys, push to talk and stop, in one GlobalShortcuts
/// session (one dialog). Each key's presses and releases go to `tx`, with the
/// compositor's activation token when it sends one. Returns the keys bound;
/// fails when the portal lacks GlobalShortcuts or the user bound neither.
pub fn start_tray_shortcuts(tx: Sender<monitor::ShortcutEvent>) -> Result<monitor::Bound, String> {
    let app_id = monitor::tray_app_id(std::env::var("FREEFALL_APP_ID").ok());
    let s = bind_shortcuts(
        &app_id,
        &[
            (
                monitor::TALK_SHORTCUT_ID,
                "Falling Fast: tap to open, hold to talk",
                monitor::TALK_SHORTCUT_TRIGGER,
            ),
            (
                monitor::STOP_SHORTCUT_ID,
                "Stop Falling Fast (everything it is doing)",
                monitor::STOP_SHORTCUT_TRIGGER,
            ),
        ],
    )?;
    let bound = monitor::bound_triggers(&s.bound);
    if bound.talk.is_none() && bound.stop.is_none() {
        return Err(s.unbound("the compositor bound no keys to Freefall's shortcuts".into()));
    }
    for (signal, pressed) in [("Activated", true), ("Deactivated", false)] {
        let tx = tx.clone();
        watch_shortcuts(&s, signal, move |id, options| {
            let Some(shortcut) = monitor::shortcut_of(id) else {
                return true;
            };
            let activation_token = options.get("activation_token").and_then(|v| match &**v {
                Value::Str(t) => Some(t.to_string()),
                _ => None,
            });
            tx.send(monitor::ShortcutEvent {
                shortcut,
                pressed,
                activation_token,
            })
            .is_ok()
        })?;
    }
    Ok(bound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_the_restore_token() {
        let opts = portal::device_options(&Ask {
            remote: true,
            persist: true,
            restore_token: Some("t1".into()),
            ..Ask::default()
        });
        let o = options("ff_1", &opts);
        assert_eq!(o.get("handle_token"), Some(&Value::from("ff_1")));
        assert_eq!(o.get("persist_mode"), Some(&Value::from(portal::PERSIST_UNTIL_REVOKED)));
        assert_eq!(o.get("restore_token"), Some(&Value::from("t1")));

        let mut results = HashMap::new();
        assert_eq!(restore_token(&results), None, "the portal kept nothing");
        results.insert(
            "restore_token".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("t2")),
        );
        assert_eq!(restore_token(&results).as_deref(), Some("t2"));
    }

    fn streams(props: HashMap<&'static str, Value<'static>>) -> Vec<Stream> {
        parse_streams(&Value::Value(Box::new(Value::from(vec![(99u32, props)]))))
    }

    #[test]
    fn a_stream_keeps_its_pipewire_serial() {
        let props = HashMap::from([
            ("source_type", Value::from(portal::SOURCE_MONITOR)),
            ("pipewire-serial", Value::from(4242u64)),
        ]);
        let want = Stream {
            node: 99,
            source_type: Some(portal::SOURCE_MONITOR),
            serial: Some(4242),
            ..Default::default()
        };
        assert_eq!(streams(props), vec![want]);
    }

    #[test]
    fn a_stream_without_a_serial_still_parses() {
        let props = HashMap::from([("size", Value::from((1920i32, 1080i32)))]);
        let want = Stream {
            node: 99,
            size: Some([1920, 1080]),
            ..Default::default()
        };
        assert_eq!(streams(props), vec![want]);
    }
}
