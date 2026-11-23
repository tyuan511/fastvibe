//! libmpv uses a single software render thread. After it creates the renderer,
//! all control calls on that thread are asynchronous and its event reads never block.
use super::{
    MediaFile, Sample,
    api::{Api, EndFile, Handle, Param, Property},
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, CString, c_void},
    ptr,
    sync::{Arc, Mutex, mpsc},
    thread::{self, Thread},
};

pub(super) struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Rotation {
    #[default]
    None,
    Clockwise,
    Half,
    Counterclockwise,
}

impl Rotation {
    fn from_degrees(degrees: i32) -> Self {
        match degrees.rem_euclid(360) {
            90 => Self::Clockwise,
            180 => Self::Half,
            270 => Self::Counterclockwise,
            _ => Self::None,
        }
    }
    fn dimensions(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Clockwise | Self::Counterclockwise => (height, width),
            _ => (width, height),
        }
    }
    fn apply(self, source: Bitmap) -> Bitmap {
        if self == Self::None {
            return source;
        }
        let (w, h) = (source.width as usize, source.height as usize);
        let (width, height) = self.dimensions(source.width, source.height);
        let mut bytes = vec![0; source.bytes.len()];
        for (y, row) in source.bytes.chunks_exact(w * 4).enumerate() {
            let (pixels, _) = row.as_chunks::<4>();
            for (x, pixel) in pixels.iter().enumerate() {
                let dst = match self {
                    Self::Clockwise => x * h + (h - 1 - y),
                    Self::Counterclockwise => (w - 1 - x) * h + y,
                    Self::Half => (h - 1 - y) * w + (w - 1 - x),
                    Self::None => unreachable!(),
                } * 4;
                bytes[dst..dst + 4].copy_from_slice(pixel);
            }
        }
        Bitmap {
            width,
            height,
            bytes,
        }
    }
}

#[derive(Default)]
struct Output {
    sample: Sample,
    frame: Option<Bitmap>,
    error: String,
    pending: usize,
}
type Shared = Arc<Mutex<Output>>;

enum Control {
    Rate(f32),
    Mute(bool),
    Seek(f64),
    Close,
}

pub(in super::super) struct Player {
    shared: Shared,
    controls: mpsc::Sender<Control>,
    worker: Thread,
    updates: async_channel::Receiver<()>,
}

impl Player {
    pub fn open(file: Arc<MediaFile>, video: bool) -> Result<Self> {
        let shared = Shared::default();
        let output = shared.clone();
        let (notify, updates) = async_channel::bounded(1);
        let (controls, inbox) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("fastvibe-media".into())
            .spawn(move || {
                let result = decode(&file, video, &output, inbox, &notify);
                if let Err(error) = result {
                    let mut out = output.lock().unwrap();
                    out.sample.status = -1;
                    out.error = format!("{error:#}");
                    let _ = notify.try_send(());
                }
                // The private attachment directory stays alive until libmpv has closed the file.
                drop(file);
            })?;
        Ok(Self {
            shared,
            controls,
            worker: worker.thread().clone(),
            updates,
        })
    }

    pub fn updates(&self) -> Option<async_channel::Receiver<()>> {
        Some(self.updates.clone())
    }

    pub fn sample(&self) -> Sample {
        let out = self.shared.lock().unwrap();
        let mut sample = out.sample;
        sample.seeking |= out.pending > 0;
        sample
    }
    pub fn error(&self) -> String {
        self.shared.lock().unwrap().error.clone()
    }
    pub(super) fn next_bitmap(&self) -> Option<Bitmap> {
        self.shared.lock().unwrap().frame.take()
    }

    fn send(&self, action: Control) {
        let mut out = self.shared.lock().unwrap();
        if self.controls.send(action).is_ok() {
            out.pending += 1;
            self.worker.unpark();
        }
    }

    pub fn rate(&self, rate: f32) {
        self.send(Control::Rate(rate));
    }
    pub fn mute(&self, muted: bool) {
        self.send(Control::Mute(muted));
    }
    pub fn seek(&self, seconds: f64) {
        self.send(Control::Seek(seconds));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.controls.send(Control::Close);
        self.worker.unpark();
    }
}

struct Decoder {
    api: Api,
    core: Handle,
    renderer: Handle,
}

unsafe extern "C" fn wake(ctx: *mut c_void) {
    // The worker's Thread outlives both callback registrations and Decoder::drop.
    unsafe { &*ctx.cast::<Thread>() }.unpark();
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            if !self.renderer.is_null() {
                (self.api.render_wakeup)(self.renderer, None, ptr::null_mut());
                (self.api.render_free)(self.renderer);
            }
            (self.api.wakeup)(self.core, None, ptr::null_mut());
            (self.api.destroy)(self.core);
        }
    }
}

const FLAG: i32 = 3;
const DOUBLE: i32 = 5;
const POSITION: u64 = 1;
const DURATION: u64 = 2;
const WIDTH: u64 = 3;
const HEIGHT: u64 = 4;
const PAUSE: u64 = 5;
const SEEKING: u64 = 6;
const EOF: u64 = 7;
const TRACK_ROTATION: u64 = 9;
const FRAME_ROTATION: u64 = 10;
// Asynchronous commands have their own reply events. A two-command rate change
// acknowledges the UI request only on its final command.
const CONTROL_REPLY: u64 = 8;

impl Decoder {
    fn new(video: bool, worker: &Thread) -> Result<Self> {
        let api = Api::load()?;
        ensure!(unsafe { (api.version)() } >> 16 == 2, "需要 libmpv 2");
        let core = unsafe { (api.create)() };
        ensure!(!core.is_null(), "无法初始化解码器");
        let mut this = Self {
            api,
            core,
            renderer: ptr::null_mut(),
        };
        for (key, value) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"access-references", c"no"),
            (c"sub-auto", c"no"),
            (c"audio-file-auto", c"no"),
            (c"demuxer-lavf-o", c"protocol_whitelist=file"),
            (c"terminal", c"no"),
            (c"osc", c"no"),
            (c"osd-level", c"0"),
            (c"input-default-bindings", c"no"),
            (c"keep-open", c"yes"),
            (c"pause", c"yes"),
            (c"mute", if video { c"yes" } else { c"no" }),
            // Older libmpv software renderers crop using rotated coordinates even
            // though their input pixels are unrotated. Rotate the packed bitmap once.
            (c"video-rotate", c"no"),
            (c"vo", if video { c"libmpv" } else { c"null" }),
            (c"vid", if video { c"auto" } else { c"no" }),
        ] {
            this.api
                .check(unsafe { (this.api.option)(core, key.as_ptr(), value.as_ptr()) })
                .with_context(|| key.to_string_lossy().into_owned())?;
        }
        this.api.check(unsafe { (this.api.initialize)(core) })?;
        let context = ptr::from_ref(worker).cast_mut().cast();
        unsafe { (this.api.wakeup)(core, Some(wake), context) };
        for (id, name, format) in [
            (POSITION, c"time-pos", DOUBLE),
            (DURATION, c"duration", DOUBLE),
            (WIDTH, c"dwidth", DOUBLE),
            (HEIGHT, c"dheight", DOUBLE),
            (
                TRACK_ROTATION,
                c"current-tracks/video/demux-rotation",
                DOUBLE,
            ),
            (FRAME_ROTATION, c"video-dec-params/rotate", DOUBLE),
            (PAUSE, c"pause", FLAG),
            (SEEKING, c"seeking", FLAG),
            (EOF, c"eof-reached", FLAG),
        ] {
            this.api
                .check(unsafe { (this.api.observe)(core, id, name.as_ptr(), format) })?;
        }
        if video {
            let mut params = [Param(1, c"sw".as_ptr().cast_mut().cast()), Param::END];
            this.api.check(unsafe {
                (this.api.render_create)(&mut this.renderer, core, params.as_mut_ptr())
            })?;
            unsafe { (this.api.render_wakeup)(this.renderer, Some(wake), context) };
        }
        Ok(this)
    }

    fn command(&self, token: u64, args: &[&CStr]) -> Result<()> {
        let args: Vec<_> = args
            .iter()
            .map(|a| a.as_ptr())
            .chain([ptr::null()])
            .collect();
        self.api
            .check(unsafe { (self.api.command)(self.core, token, args.as_ptr()) })
    }

    fn control(&self, action: Control) -> Result<()> {
        match action {
            Control::Rate(rate) => {
                if rate > 0. {
                    let speed = CString::new(rate.to_string())?;
                    self.command(0, &[c"set", c"speed", &speed])?;
                }
                self.command(
                    CONTROL_REPLY,
                    &[c"set", c"pause", if rate > 0. { c"no" } else { c"yes" }],
                )
            }
            Control::Mute(muted) => self.command(
                CONTROL_REPLY,
                &[c"set", c"mute", if muted { c"yes" } else { c"no" }],
            ),
            Control::Seek(seconds) => self.command(
                CONTROL_REPLY,
                &[
                    c"seek",
                    &CString::new(seconds.to_string())?,
                    c"absolute+exact",
                ],
            ),
            Control::Close => unreachable!(),
        }
    }

    fn draw(&self, width: u32, height: u32) -> Result<Bitmap> {
        // Match the displayed aspect ratio while bounding the software upload, even for 8K files.
        let ratio = (1536. / width.max(height) as f64).min(1.);
        let w = (f64::from(width) * ratio).round().max(1.) as u32;
        let h = (f64::from(height) * ratio).round().max(1.) as u32;
        let mut dimensions = [w as i32, h as i32];
        // libmpv permits SIMD writes into row padding. Retain ownership of the byte
        // allocation and align both the first pixel and every row to 64 bytes.
        let packed = w as usize * 4;
        let mut stride = packed.next_multiple_of(64);
        let mut bytes = vec![0u8; stride * h as usize + 63];
        let offset = bytes.as_ptr().align_offset(64);
        let start = bytes[offset..].as_mut_ptr();
        let mut block = 0i32;
        let mut params = [
            Param(17, dimensions.as_mut_ptr().cast()),
            Param(18, c"bgr0".as_ptr().cast_mut().cast()),
            Param(19, ptr::from_mut(&mut stride).cast()),
            Param(20, start.cast()),
            Param(12, ptr::from_mut(&mut block).cast()),
            Param::END,
        ];
        self.api
            .check(unsafe { (self.api.render)(self.renderer, params.as_mut_ptr()) })?;
        for row in 0..h as usize {
            let from = offset + row * stride;
            let to = row * packed;
            if from != to {
                bytes.copy_within(from..from + packed, to);
            }
        }
        bytes.truncate(packed * h as usize);
        let (pixels, _) = bytes.as_chunks_mut::<4>();
        for pixel in pixels {
            pixel[3] = 255;
        }
        Ok(Bitmap {
            width: w,
            height: h,
            bytes,
        })
    }
}

fn decode(
    file: &MediaFile,
    video: bool,
    shared: &Shared,
    inbox: mpsc::Receiver<Control>,
    notify: &async_channel::Sender<()>,
) -> Result<()> {
    let worker = thread::current();
    let decoder = Decoder::new(video, &worker)?;
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        CString::new(file.path.as_os_str().as_bytes())?
    };
    #[cfg(not(unix))]
    let path = CString::new(file.path.to_str().context("媒体路径不是有效的 Unicode")?)?;
    decoder.command(0, &[c"loadfile", &path, c"replace"])?;
    let mut sample = Sample::default();
    let mut paused = true;
    let mut ended = false;
    let (mut raw_width, mut raw_height) = (0u32, 0u32);
    let (mut track_degrees, mut frame_degrees) = (0, 0);
    let mut rotation = Rotation::None;
    let mut needs_frame = false;
    loop {
        for action in inbox.try_iter() {
            if matches!(action, Control::Close) {
                return Ok(());
            }
            decoder.control(action)?;
        }
        let mut replies = 0;
        loop {
            let event = unsafe { &*(decoder.api.wait)(decoder.core, 0.) };
            match event.kind {
                0 => break,
                1 => return Ok(()),
                5 => {
                    // MPV_EVENT_COMMAND_REPLY
                    decoder.api.check(event.error)?;
                    replies += usize::from(event.token == CONTROL_REPLY);
                }
                7 if !event.data.is_null() => {
                    // MPV_EVENT_END_FILE
                    let end = unsafe { &*event.data.cast::<EndFile>() };
                    if end.reason == 4 {
                        decoder.api.check(end.error)?;
                    }
                    ensure!(end.reason != 5, "无法内联播放列表");
                }
                8 => sample.status = 1,
                22 if !event.data.is_null() => {
                    // MPV_EVENT_PROPERTY_CHANGE
                    let prop = unsafe { &*event.data.cast::<Property>() };
                    if prop.format == 0 || prop.data.is_null() {
                        match event.token {
                            TRACK_ROTATION => track_degrees = 0,
                            FRAME_ROTATION => frame_degrees = 0,
                            _ => {}
                        }
                        continue;
                    }
                    if prop.format == DOUBLE {
                        let n = unsafe { *prop.data.cast::<f64>() };
                        if n.is_finite() {
                            match event.token {
                                TRACK_ROTATION => track_degrees = n as i32,
                                FRAME_ROTATION => frame_degrees = n as i32,
                                POSITION => sample.position = n,
                                DURATION => sample.duration = n,
                                WIDTH => {
                                    needs_frame |= n as u32 != raw_width;
                                    raw_width = n as u32;
                                }
                                HEIGHT => {
                                    needs_frame |= n as u32 != raw_height;
                                    raw_height = n as u32;
                                }
                                _ => {}
                            }
                        }
                    } else if prop.format == FLAG {
                        let flag = unsafe { *prop.data.cast::<i32>() } != 0;
                        match event.token {
                            PAUSE => paused = flag,
                            SEEKING => sample.seeking = flag,
                            EOF => ended = flag,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        let next = Rotation::from_degrees(if frame_degrees != 0 {
            frame_degrees
        } else {
            track_degrees
        });
        needs_frame |= next != rotation;
        rotation = next;
        let (width, height) = rotation.dimensions(raw_width, raw_height);
        sample.width = width.into();
        sample.height = height.into();
        sample.playing = !paused && !ended;
        if ended {
            sample.position = sample.duration;
        }
        if video {
            needs_frame |= unsafe { (decoder.api.render_update)(decoder.renderer) } & 1 != 0;
        }
        let frame = if video && needs_frame && sample.width > 0. && sample.height > 0. {
            needs_frame = false;
            Some(rotation.apply(decoder.draw(raw_width, raw_height)?))
        } else {
            None
        };
        {
            let mut out = shared.lock().unwrap();
            let changed = out.sample != sample || replies > 0 || frame.is_some();
            out.sample = sample;
            out.pending = out.pending.saturating_sub(replies);
            if frame.is_some() {
                out.frame = frame;
            }
            if changed {
                let _ = notify.try_send(());
            }
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests;
