//! One worker owns the decoder and software renderer. GPUI only reads the newest frame.
//! See libmpv/client.h (events) and libmpv/render.h (software render parameters).
mod api;
mod driver;
use super::{MediaFile, Sample};
pub(super) use driver::Player;
use gpui_kit::{AnyElement, IntoElement, RenderImage, Styled, img};
use std::sync::Arc;

impl Player {
    pub(super) fn frame(&self) -> Option<VideoFrame> {
        let frame = self.next_bitmap()?;
        let image = image::RgbaImage::from_raw(frame.width, frame.height, frame.bytes)?;
        Some(VideoFrame(Arc::new(RenderImage::new([image::Frame::new(
            image,
        )]))))
    }
}

#[derive(Clone)]
pub(in crate::ui) struct VideoFrame(Arc<RenderImage>);

impl VideoFrame {
    pub(in crate::ui) const NEEDS_FADE_TEXTURE: bool = false;
    pub(in crate::ui) fn element(self) -> AnyElement {
        img(self.0).size_full().into_any_element()
    }
    pub(in crate::ui) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(in crate::ui) fn still(&self) -> Option<Arc<RenderImage>> {
        Some(self.0.clone())
    }
    pub(super) fn release(self, cx: &mut gpui_kit::App) {
        // Defer until the currently updating window is available to drop its atlas tile.
        cx.defer(move |cx| cx.drop_image(self.0, None));
    }
}
