use super::{MediaFile, Sample};
use anyhow::{Context, Result};
use gpui_kit::{IntoElement, Styled};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use std::sync::Arc;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    os::unix::ffi::OsStrExt,
    ptr::NonNull,
};

#[derive(Clone)]
pub(in crate::ui) struct VideoFrame(CFRetained<CVPixelBuffer>);

impl VideoFrame {
    pub(in crate::ui) const NEEDS_FADE_TEXTURE: bool = true;
    pub(in crate::ui) fn element(self) -> gpui_kit::AnyElement {
        gpui_kit::surface(self.0).size_full().into_any_element()
    }
    pub(in crate::ui) fn same(&self, other: &Self) -> bool {
        CFRetained::as_ptr(&self.0) == CFRetained::as_ptr(&other.0)
    }
    pub(super) fn release(self, _: &mut gpui_kit::App) {}
    pub(in crate::ui) fn still(&self) -> Option<Arc<gpui_kit::RenderImage>> {
        fade_image(&self.0)
    }
}

unsafe extern "C" {
    fn fv_media_open(path: *const c_char, video: bool) -> *mut c_void;
    fn fv_media_close(handle: *mut c_void);
    fn fv_media_state(handle: *mut c_void) -> Sample;
    fn fv_media_error(handle: *mut c_void, text: *mut c_char, capacity: usize);
    fn fv_media_rate(handle: *mut c_void, rate: f32);
    fn fv_media_mute(handle: *mut c_void, muted: bool);
    fn fv_media_seek(handle: *mut c_void, seconds: f64);
    fn fv_media_bgra(
        source: *const CVPixelBuffer,
        width: usize,
        height: usize,
        bytes: *mut u8,
    ) -> bool;
    fn fv_media_copy_frame(handle: *mut c_void) -> *mut CVPixelBuffer;
}

/// Main-thread-only AVPlayer owner. No Objective-C object escapes the bridge.
pub(super) struct Player(NonNull<c_void>);

impl Player {
    pub fn open(file: Arc<MediaFile>, video: bool) -> Result<Self> {
        let path = CString::new(file.path.as_os_str().as_bytes())?;
        NonNull::new(unsafe { fv_media_open(path.as_ptr(), video) })
            .map(Self)
            .context("无法打开媒体")
    }

    pub fn updates(&self) -> Option<async_channel::Receiver<()>> {
        None
    }

    pub fn sample(&self) -> Sample {
        unsafe { fv_media_state(self.0.as_ptr()) }
    }

    pub fn error(&self) -> String {
        let mut text = [0; 1024];
        unsafe {
            fv_media_error(self.0.as_ptr(), text.as_mut_ptr(), text.len());
            CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
        }
    }

    pub fn rate(&self, rate: f32) {
        unsafe { fv_media_rate(self.0.as_ptr(), rate) }
    }

    pub fn mute(&self, muted: bool) {
        unsafe { fv_media_mute(self.0.as_ptr(), muted) }
    }

    pub fn seek(&self, seconds: f64) {
        unsafe { fv_media_seek(self.0.as_ptr(), seconds) }
    }

    pub fn frame(&self) -> Option<VideoFrame> {
        let ptr = NonNull::new(unsafe { fv_media_copy_frame(self.0.as_ptr()) })?;
        // The bridge transfers ownership of a Core Video pixel buffer.
        Some(VideoFrame(unsafe { CFRetained::from_raw(ptr) }))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { fv_media_close(self.0.as_ptr()) }
    }
}

// The native converter writes exactly one opaque BGRA pixel per output element, the
// byte order GPUI's RenderImage atlas expects. Bound the transient fade texture.
fn fade_image(source: &CVPixelBuffer) -> Option<std::sync::Arc<gpui_kit::RenderImage>> {
    let (w, h) = (
        objc2_core_video::CVPixelBufferGetWidth(source),
        objc2_core_video::CVPixelBufferGetHeight(source),
    );
    if w == 0 || h == 0 {
        return None;
    }
    let scale = (1536. / w.max(h) as f64).min(1.);
    let w = (w as f64 * scale).round().max(1.) as u32;
    let h = (h as f64 * scale).round().max(1.) as u32;
    let mut bgra = image::RgbaImage::new(w, h);
    if !unsafe { fv_media_bgra(source, w as usize, h as usize, bgra.as_mut_ptr()) } {
        return None;
    }
    Some(std::sync::Arc::new(gpui_kit::RenderImage::new([
        image::Frame::new(bgra),
    ])))
}
