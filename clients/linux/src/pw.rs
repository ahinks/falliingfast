//! Frames of a portal ScreenCast stream from PipeWire (Linux, `pipewire`
//! feature). The PipeWire loop runs on its own thread and keeps the newest
//! frame; capture takes a copy when it needs one.
//!
//! Only shared-memory buffers in 32-bit RGB layouts are asked for (no DMA-BUF
//! modifiers), so the compositor falls back to buffers the CPU can read.
//!
//! Cursor metadata is asked for too: a session in the portal's metadata
//! cursor mode reports where the pointer is with each buffer, kept as the
//! newest cursor (`FrameSource::cursor`) for the takeover watch.
//!
//! Never run on real Linux by its author; it needs libpipewire-0.3 and clang
//! to build, so it is compiled only where those exist (the Linux CI job).

use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::spa::param::video::VideoFormat;
use pw::spa::pod::Pod;

use crate::pixels::PixelFormat;
use crate::portal::CursorAt;
use crate::portal_dbus::{CursorCell, FrameSource, RawFrame};

type Latest = Arc<Mutex<Option<RawFrame>>>;

pub struct PipeWireFrames {
    latest: Latest,
    cursor: CursorCell,
    stop: pw::channel::Sender<()>,
}

impl FrameSource for PipeWireFrames {
    fn latest(&self) -> Option<RawFrame> {
        self.latest.lock().ok()?.clone()
    }

    fn cursor(&self) -> Option<CursorCell> {
        Some(self.cursor.clone())
    }
}

/// A buffer taken from the stream, given back when dropped.
struct Dequeued<'s> {
    stream: &'s pw::stream::Stream,
    raw: NonNull<pw::sys::pw_buffer>,
}

impl<'s> Dequeued<'s> {
    fn new(stream: &'s pw::stream::Stream) -> Option<Dequeued<'s>> {
        // SAFETY: the buffer is the stream's until it is queued again, which
        // `drop` does; nothing else touches it meanwhile.
        let raw = unsafe { stream.dequeue_raw_buffer() };
        NonNull::new(raw).map(|raw| Dequeued { stream, raw })
    }

    fn spa(&self) -> Option<&spa::sys::spa_buffer> {
        // SAFETY: a dequeued pw_buffer points at a valid spa_buffer (or null).
        unsafe { self.raw.as_ref().buffer.as_ref() }
    }

    /// The cursor's position in this buffer, when it carries valid cursor
    /// metadata (an id of 0 means none).
    fn cursor(&self) -> Option<[i32; 2]> {
        let b = self.spa()?;
        if b.metas.is_null() || b.n_metas == 0 {
            return None;
        }
        // SAFETY: `metas` holds `n_metas` entries while the buffer is ours.
        let metas = unsafe { std::slice::from_raw_parts(b.metas, b.n_metas as usize) };
        let meta = metas.iter().find(|m| {
            m.type_ == spa::sys::SPA_META_Cursor
                && !m.data.is_null()
                && m.size as usize >= std::mem::size_of::<spa::sys::spa_meta_cursor>()
        })?;
        // SAFETY: checked above: the metadata is a cursor and large enough.
        let c = unsafe { std::ptr::read_unaligned(meta.data as *const spa::sys::spa_meta_cursor) };
        (c.id != 0).then_some([c.position.x, c.position.y])
    }

    fn datas(&mut self) -> &mut [spa::buffer::Data] {
        let Some(b) = self.spa() else { return &mut [] };
        if b.n_datas == 0 || b.datas.is_null() {
            return &mut [];
        }
        // SAFETY: as pipewire's own `Buffer::datas_mut`: `Data` is a
        // transparent `spa_data`, `n_datas` of them, ours while dequeued.
        unsafe { std::slice::from_raw_parts_mut(b.datas as *mut spa::buffer::Data, b.n_datas as usize) }
    }
}

impl Drop for Dequeued<'_> {
    fn drop(&mut self) {
        // SAFETY: dequeued from this stream and not queued yet.
        unsafe { self.stream.queue_raw_buffer(self.raw.as_ptr()) };
    }
}

/// Room for the cursor's position and a bitmap of up to `side` pixels square
/// (the compositor may send one; only the position is read).
fn cursor_meta_size(side: i32) -> i32 {
    (std::mem::size_of::<spa::sys::spa_meta_cursor>() + std::mem::size_of::<spa::sys::spa_meta_bitmap>()) as i32
        + side * side * 4
}

/// The Meta param asking for cursor metadata on every buffer.
fn cursor_meta_param() -> Option<Vec<u8>> {
    use spa::pod::{ChoiceValue, Object, Property, Value};
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Id};
    let meta = Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
        id: spa::param::ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(spa::sys::SPA_PARAM_META_type, Value::Id(Id(spa::sys::SPA_META_Cursor))),
            Property::new(
                spa::sys::SPA_PARAM_META_size,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: cursor_meta_size(64),
                        min: cursor_meta_size(1),
                        max: cursor_meta_size(1024),
                    },
                ))),
            ),
        ],
    });
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &meta)
        .ok()
        .map(|(c, _)| c.into_inner())
}

impl Drop for PipeWireFrames {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

fn layout(f: VideoFormat) -> Option<PixelFormat> {
    // Little-endian 32-bit words: BGRx bytes are B, G, R, x.
    match f {
        VideoFormat::BGRx | VideoFormat::BGRA => Some(PixelFormat::BGRX),
        VideoFormat::RGBx | VideoFormat::RGBA => Some(PixelFormat::RGBX),
        _ => None,
    }
}

struct Negotiated {
    format: Option<PixelFormat>,
    size: [u32; 2],
}

impl PipeWireFrames {
    pub fn start(fd: zbus::zvariant::OwnedFd, node: u32) -> Result<PipeWireFrames, String> {
        let fd: std::os::fd::OwnedFd = fd.into();
        let latest: Latest = Arc::new(Mutex::new(None));
        let cursor: CursorCell = Arc::new(Mutex::new(None));
        let (stop, stop_rx) = pw::channel::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let shared = latest.clone();
        let pointer = cursor.clone();
        let meta = cursor_meta_param().ok_or("pipewire: cursor meta pod")?;
        std::thread::Builder::new()
            .name("freefall-pipewire".into())
            .spawn(move || {
                let fail = |tx: &std::sync::mpsc::Sender<Result<(), String>>, e: pw::Error| {
                    let _ = tx.send(Err(format!("pipewire: {e}")));
                };
                pw::init();
                let mainloop = match pw::main_loop::MainLoopRc::new(None) {
                    Ok(m) => m,
                    Err(e) => return fail(&ready_tx, e),
                };
                let context = match pw::context::ContextRc::new(&mainloop, None) {
                    Ok(c) => c,
                    Err(e) => return fail(&ready_tx, e),
                };
                let core = match context.connect_fd_rc(fd, None) {
                    Ok(c) => c,
                    Err(e) => return fail(&ready_tx, e),
                };
                let stream = match pw::stream::StreamBox::new(
                    &core,
                    "freefall-capture",
                    properties! {
                        *pw::keys::MEDIA_TYPE => "Video",
                        *pw::keys::MEDIA_CATEGORY => "Capture",
                        *pw::keys::MEDIA_ROLE => "Screen",
                    },
                ) {
                    Ok(s) => s,
                    Err(e) => return fail(&ready_tx, e),
                };
                let listener = stream
                    .add_local_listener_with_user_data(Negotiated {
                        format: None,
                        size: [0, 0],
                    })
                    .param_changed(move |stream, n, id, param| {
                        let Some(param) = param else { return };
                        if id != spa::param::ParamType::Format.as_raw() {
                            return;
                        }
                        let mut info = spa::param::video::VideoInfoRaw::default();
                        if info.parse(param).is_ok() {
                            n.format = layout(info.format());
                            n.size = [info.size().width, info.size().height];
                        }
                        // The format is settled: ask for the cursor with each buffer.
                        if let Some(pod) = Pod::from_bytes(&meta) {
                            let _ = stream.update_params(&mut [pod]);
                        }
                    })
                    .process(move |stream, n| {
                        let Some(format) = n.format else { return };
                        let Some(mut buffer) = Dequeued::new(stream) else {
                            return;
                        };
                        if let Some(position) = buffer.cursor()
                            && let Ok(mut c) = pointer.lock()
                        {
                            *c = Some((
                                CursorAt {
                                    position,
                                    frame: n.size,
                                },
                                Instant::now(),
                            ));
                        }
                        let datas = buffer.datas();
                        let Some(d) = datas.first_mut() else { return };
                        let (offset, size, stride) = {
                            let c = d.chunk();
                            (c.offset() as usize, c.size() as usize, c.stride())
                        };
                        let Some(bytes) = d.data() else { return };
                        let [w, h] = n.size;
                        let stride = if stride > 0 { stride as usize } else { w as usize * 4 };
                        let end = offset.saturating_add(size).min(bytes.len());
                        if w == 0
                            || h == 0
                            || end <= offset
                            || end - offset < stride * (h as usize - 1) + w as usize * 4
                        {
                            return;
                        }
                        let frame = RawFrame {
                            width: w,
                            height: h,
                            stride,
                            format,
                            data: bytes[offset..end].to_vec(),
                        };
                        if let Ok(mut l) = shared.lock() {
                            *l = Some(frame);
                        }
                    })
                    .register();
                let _listener = match listener {
                    Ok(l) => l,
                    Err(e) => return fail(&ready_tx, e),
                };
                let obj = spa::pod::object!(
                    spa::utils::SpaTypes::ObjectParamFormat,
                    spa::param::ParamType::EnumFormat,
                    spa::pod::property!(
                        spa::param::format::FormatProperties::MediaType,
                        Id,
                        spa::param::format::MediaType::Video
                    ),
                    spa::pod::property!(
                        spa::param::format::FormatProperties::MediaSubtype,
                        Id,
                        spa::param::format::MediaSubtype::Raw
                    ),
                    spa::pod::property!(
                        spa::param::format::FormatProperties::VideoFormat,
                        Choice,
                        Enum,
                        Id,
                        VideoFormat::BGRx,
                        VideoFormat::BGRx,
                        VideoFormat::BGRA,
                        VideoFormat::RGBx,
                        VideoFormat::RGBA
                    ),
                    spa::pod::property!(
                        spa::param::format::FormatProperties::VideoSize,
                        Choice,
                        Range,
                        Rectangle,
                        spa::utils::Rectangle {
                            width: 1920,
                            height: 1080
                        },
                        spa::utils::Rectangle { width: 1, height: 1 },
                        spa::utils::Rectangle {
                            width: 8192,
                            height: 8192
                        }
                    ),
                    spa::pod::property!(
                        spa::param::format::FormatProperties::VideoFramerate,
                        Choice,
                        Range,
                        Fraction,
                        spa::utils::Fraction { num: 5, denom: 1 },
                        spa::utils::Fraction { num: 0, denom: 1 },
                        spa::utils::Fraction { num: 30, denom: 1 }
                    ),
                );
                let values: Vec<u8> = match spa::pod::serialize::PodSerializer::serialize(
                    std::io::Cursor::new(Vec::new()),
                    &spa::pod::Value::Object(obj),
                ) {
                    Ok(v) => v.0.into_inner(),
                    Err(_) => {
                        let _ = ready_tx.send(Err("pipewire: format pod".into()));
                        return;
                    }
                };
                let Some(pod) = Pod::from_bytes(&values) else {
                    let _ = ready_tx.send(Err("pipewire: format pod".into()));
                    return;
                };
                let mut params = [pod];
                if let Err(e) = stream.connect(
                    spa::utils::Direction::Input,
                    Some(node),
                    pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
                    &mut params,
                ) {
                    return fail(&ready_tx, e);
                }
                let quit = mainloop.clone();
                let _stop = stop_rx.attach(mainloop.loop_(), move |_| quit.quit());
                let _ = ready_tx.send(Ok(()));
                mainloop.run();
            })
            .map_err(|e| format!("pipewire thread: {e}"))?;
        ready_rx.recv().map_err(|_| "pipewire thread ended".to_string())??;
        Ok(PipeWireFrames { latest, cursor, stop })
    }
}
