use anyhow::{Context, Result, ensure};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder,
    imageops::FilterType, metadata::Orientation,
};
use std::io::Cursor;

const MAX_EDGE: u32 = 2000;
const THUMBNAIL_EDGE: u32 = 224;
const MAX_BYTES: usize = 3_932_160;

fn decode(bytes: &[u8]) -> Result<(ImageFormat, DynamicImage, Orientation)> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format().context("无法识别图片格式")?;
    let mut decoder = reader.into_decoder().context("无法读取图片")?;
    ensure!(decoder.total_bytes() <= 256 << 20, "图片解码尺寸过大");
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder).context("图片损坏或格式不受支持")?;
    image.apply_orientation(orientation);
    Ok((format, image, orientation))
}

pub(super) fn prepare_image(bytes: Vec<u8>) -> Result<(String, Vec<u8>)> {
    let (format, mut image, _) = decode(&bytes)?;
    let edge = image.width().max(image.height());
    if edge <= MAX_EDGE
        && bytes.len() <= MAX_BYTES
        && matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
        )
    {
        return Ok((format.to_mime_type().into(), bytes));
    }
    if edge > MAX_EDGE {
        image = image.resize(MAX_EDGE, MAX_EDGE, FilterType::Lanczos3);
    }
    let alpha = image.color().has_alpha() && image.to_rgba8().pixels().any(|pixel| pixel[3] < 255);
    loop {
        let mut output = Vec::new();
        let mime = if alpha {
            image.write_to(&mut Cursor::new(&mut output), ImageFormat::Png)?;
            "image/png"
        } else {
            JpegEncoder::new_with_quality(&mut output, 90).encode_image(&image.to_rgb8())?;
            "image/jpeg"
        };
        if output.len() <= MAX_BYTES {
            return Ok((mime.into(), output));
        }
        let next_edge = image.width().max(image.height()) * 4 / 5;
        ensure!(next_edge >= THUMBNAIL_EDGE, "图片压缩后仍然过大");
        image = image.resize(next_edge, next_edge, FilterType::Lanczos3);
    }
}

/// Small, orientation-correct preview. The stored original is used for sends and the viewer.
pub fn image_thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    Ok(raster_preview(bytes, THUMBNAIL_EDGE)?.0)
}

/// Return a bounded PNG and the original's orientation-correct dimensions for layout and captions.
pub fn raster_preview(bytes: &[u8], edge: u32) -> Result<(Vec<u8>, u32, u32)> {
    ensure!(edge > 0, "图片预览尺寸必须大于零");
    let (_, image, _) = decode(bytes)?;
    let (width, height) = (image.width(), image.height());
    let image = if width.max(height) > edge {
        image.thumbnail(edge, edge)
    } else {
        image
    };
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png)?;
    Ok((output.into_inner(), width, height))
}

/// Retain the exact input for Save As when display needs a converted or rotated image.
pub struct ViewerImage {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub original_extension: &'static str,
    /// None when the display bytes are already the original.
    pub original: Option<Vec<u8>>,
}

pub fn viewer_raster(bytes: Vec<u8>) -> Result<ViewerImage> {
    let (format, image, orientation) = decode(&bytes)?;
    let original_extension = format
        .extensions_str()
        .first()
        .copied()
        .context("无法识别原图格式")?;
    if orientation == Orientation::NoTransforms
        && matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
        )
    {
        return Ok(ViewerImage {
            mime: format.to_mime_type(),
            bytes,
            original_extension,
            original: None,
        });
    }
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png)?;
    Ok(ViewerImage {
        mime: "image/png",
        bytes: png.into_inner(),
        original_extension,
        original: Some(bytes),
    })
}

/// Display bytes for callers that do not export the original.
pub fn viewer_image(bytes: Vec<u8>) -> Result<(String, Vec<u8>)> {
    let view = viewer_raster(bytes)?;
    Ok((view.mime.to_owned(), view.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn preserves_small_gif_and_rejects_malformed_input() {
        let gif = encode(&DynamicImage::new_rgba8(8, 8), ImageFormat::Gif);
        assert_eq!(
            prepare_image(gif.clone()).unwrap(),
            ("image/gif".into(), gif)
        );
        assert!(prepare_image(vec![0, 1]).is_err());
    }

    #[test]
    fn constrains_large_images_and_keeps_alpha_and_thumbnail_aspect_ratio() {
        let bytes = encode(&DynamicImage::new_rgba8(2400, 300), ImageFormat::Png);
        let (mime, image) = prepare_image(bytes).unwrap();
        assert_eq!(mime, "image/png");
        let full = decode(&image).unwrap().1;
        assert_eq!((full.width(), full.height()), (2000, 250));
        let thumb = decode(&image_thumbnail(&image).unwrap()).unwrap().1;
        assert_eq!((thumb.width(), thumb.height()), (224, 28));
    }

    #[test]
    fn converts_clipboard_tiff_to_a_supported_original() {
        let bytes = encode(&DynamicImage::new_rgb8(12, 6), ImageFormat::Tiff);
        let (mime, encoded) = prepare_image(bytes).unwrap();
        assert_eq!(mime, "image/jpeg");
        assert_eq!(image::guess_format(&encoded).unwrap(), ImageFormat::Jpeg);
    }

    #[test]
    fn viewer_and_preview_agree_on_exif_orientation() {
        use image::ImageEncoder;
        let mut jpeg = vec![];
        let mut encoder = JpegEncoder::new(&mut jpeg);
        // Little-endian TIFF with a single orientation tag (6 = rotate ninety degrees).
        encoder
            .set_exif_metadata(vec![
                0x49, 0x49, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0,
                0, 0,
            ])
            .unwrap();
        encoder.encode_image(&DynamicImage::new_rgb8(8, 4)).unwrap();
        let (preview, w, h) = raster_preview(&jpeg, 4).unwrap();
        assert_eq!((w, h), (4, 8));
        let scaled = image::load_from_memory(&preview).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (2, 4));
        let view = viewer_raster(jpeg.clone()).unwrap();
        assert_eq!(view.original, Some(jpeg));
        assert_eq!(view.original_extension, "jpg");
        assert_eq!(view.mime, "image/png");
        let image = image::load_from_memory(&view.bytes).unwrap();
        assert_eq!((image.width(), image.height()), (4, 8));
        assert!(raster_preview(&view.bytes, 0).is_err());
    }
}
