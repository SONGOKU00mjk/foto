//! Image decoding and thumbnail generation (CPU, no GPU).
//!
//! All pixel buffers produced here are **premultiplied RGBA8**, ready for
//! `tiny-skia` and `wl_shm` conversion.

use crate::util::{self, ReadFileError, MAX_FILE_BYTES};
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use flate2::read::GzDecoder;
use image::ImageDecoder;
use std::fs;
use std::io::Read;
use std::path::Path;

/// Largest image dimension we decode, to bound memory on hostile inputs.
pub const MAX_DIMENSION: u32 = 16_384;
pub const MAX_ALLOC: u64 = 512 * 1024 * 1024;
/// Largest decompressed gzip SVG we will parse, guarding against gzip bombs.
const MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;

/// Read an image source with the shared bounded regular-file reader. The
/// 256 MiB compressed cap is applied before allocating, non-regular files
/// (FIFOs, sockets, devices) are rejected, and existing format limits still
/// apply afterwards.
fn read_image_bytes(path: &Path) -> Result<Vec<u8>, String> {
    util::read_regular_bounded(path, MAX_FILE_BYTES).map_err(|err| match err {
        ReadFileError::Io(io_err) => format!("cannot read {}: {io_err}", path.display()),
        other => format!("cannot read {}: {}", path.display(), other.describe()),
    })
}

/// Open an image source as a verified regular file for streamed inspection
/// (JXL dimensions, raster headers).
fn open_image_regular(path: &Path) -> Result<fs::File, String> {
    util::open_regular_file(path).map_err(|err| match err {
        ReadFileError::Io(io_err) => format!("cannot open {}: {io_err}", path.display()),
        other => format!("cannot open {}: {}", path.display(), other.describe()),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Natural dimensions of the source image (before thumbnail scaling).
    pub source_width: u32,
    pub source_height: u32,
}

pub fn premultiply(data: &mut [u8]) {
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((*channel as u32 * alpha + 127) / 255) as u8;
        }
    }
}

/// Compute a size that fits inside `(max_w, max_h)` preserving aspect ratio.
pub fn fit_within(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (1, 1);
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let width = ((src_w as f64 * scale).round() as u32).clamp(1, max_w);
    let height = ((src_h as f64 * scale).round() as u32).clamp(1, max_h);
    (width, height)
}

pub fn format_name_from_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())?
        .to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "PNG",
        "jpg" | "jpeg" | "jpe" | "jfif" => "JPEG",
        "webp" => "WEBP",
        "gif" => "GIF",
        "svg" | "svgz" => "SVG",
        "bmp" => "BMP",
        "ico" => "ICO",
        "avif" if cfg!(feature = "codec-avif") => "AVIF",
        "jxl" if cfg!(feature = "codec-jxl") => "JXL",
        _ => return None,
    })
}

pub fn is_supported_extension(path: &Path) -> bool {
    format_name_from_path(path).is_some()
}

fn decode_raster(bytes: &[u8]) -> Result<DecodedImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("cannot inspect image format: {e}"))?;
    reader.limits(image_limits());
    let image = reader
        .decode()
        .map_err(|e| format!("cannot decode image: {e}"))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err("image has zero dimensions".to_string());
    }
    let mut data = rgba.into_raw();
    premultiply(&mut data);
    Ok(DecodedImage {
        width,
        height,
        rgba: data,
        source_width: width,
        source_height: height,
    })
}

fn decode_svg(bytes: &[u8], max_w: u32, max_h: u32) -> Result<DecodedImage, String> {
    let options = resvg::usvg::Options::default();
    let tree =
        resvg::usvg::Tree::from_data(bytes, &options).map_err(|e| format!("invalid SVG: {e}"))?;
    let size = tree.size();
    let src_w = size.width().max(1.0);
    let src_h = size.height().max(1.0);
    let scale = (max_w as f32 / src_w).min(max_h as f32 / src_h);
    let width = ((src_w * scale).round() as u32).clamp(1, max_w.max(1));
    let height = ((src_h * scale).round() as u32).clamp(1, max_h.max(1));
    let pixmap_bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if pixmap_bytes > MAX_ALLOC {
        return Err(format!(
            "cannot allocate {width}x{height} pixmap for SVG: exceeds memory limit"
        ));
    }
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("cannot allocate {width}x{height} pixmap for SVG"))?;
    let transform = tiny_skia::Transform::from_scale(width as f32 / src_w, height as f32 / src_h);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(DecodedImage {
        width,
        height,
        rgba: pixmap.take(),
        source_width: src_w.round().max(1.0) as u32,
        source_height: src_h.round().max(1.0) as u32,
    })
}

#[cfg(feature = "codec-jxl")]
fn is_jxl(bytes: &[u8], path: Option<&Path>) -> bool {
    let by_ext = path.is_some_and(|path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jxl"))
    });
    let raw = bytes.starts_with(&[0xff, 0x0a]);
    let container = bytes.starts_with(&[
        0x00, 0x00, 0x00, 0x0c, 0x4a, 0x58, 0x4c, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
    ]);
    by_ext || raw || container
}

#[cfg(feature = "codec-jxl")]
fn decode_jxl(bytes: &[u8]) -> Result<DecodedImage, String> {
    let decoder = jxl_oxide::integration::JxlDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("cannot decode JXL: {e}"))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!("JXL dimensions {width}x{height} are out of range"));
    }
    let image = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("cannot decode JXL: {e}"))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut data = rgba.into_raw();
    premultiply(&mut data);
    Ok(DecodedImage {
        width,
        height,
        rgba: data,
        source_width: width,
        source_height: height,
    })
}

/// Decode an image file, scaling the result to fit inside `(max_w, max_h)`.
///
/// SVG images are rasterized directly at the requested size. Raster images
/// larger than the target are downscaled with `fast_image_resize` (SIMD).
pub fn decode_file_fit(path: &Path, max_w: u32, max_h: u32) -> Result<DecodedImage, String> {
    let max_w = max_w.clamp(1, MAX_DIMENSION);
    let max_h = max_h.clamp(1, MAX_DIMENSION);
    let bytes = read_image_bytes(path)?;
    if is_svg_extension(path) {
        let svg = if is_gzip(&bytes) {
            gunzip_svg(path, &bytes)?
        } else {
            bytes
        };
        return decode_svg(&svg, max_w, max_h);
    }
    #[cfg(feature = "codec-jxl")]
    if is_jxl(&bytes, Some(path)) {
        return resize_image(decode_jxl(&bytes)?, max_w, max_h);
    }
    let decoded = match decode_raster(&bytes) {
        Ok(decoded) => decoded,
        Err(raster_err) => {
            // Raw gzip is only treated as an SVG after inflating it; anything
            // else keeps the original raster decode error.
            let svg = if is_gzip(&bytes) {
                let inflated = gunzip_svg(path, &bytes)?;
                if !looks_like_svg(&inflated) {
                    return Err(raster_err);
                }
                inflated
            } else if looks_like_svg(&bytes) {
                bytes
            } else {
                return Err(raster_err);
            };
            decode_svg(&svg, max_w, max_h)?
        }
    };
    resize_image(decoded, max_w, max_h)
}

fn is_svg_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// Inflate gzip-compressed SVG data (`.svgz`). Output is capped so a gzip bomb
/// cannot exhaust memory before the XML parser sees it.
fn gunzip_svg(path: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    GzDecoder::new(bytes)
        .take(MAX_SVG_BYTES + 1)
        .read_to_end(&mut output)
        .map_err(|e| format!("cannot decompress {}: {e}", path.display()))?;
    if output.len() as u64 > MAX_SVG_BYTES {
        return Err(format!(
            "decompressed {} exceeds the {MAX_SVG_BYTES} byte SVG limit",
            path.display()
        ));
    }
    Ok(output)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    text.contains("<svg")
}

/// Downscale a decoded image to fit inside `(max_w, max_h)`.
pub fn resize_image(image: DecodedImage, max_w: u32, max_h: u32) -> Result<DecodedImage, String> {
    let (target_w, target_h) = fit_within(image.width, image.height, max_w, max_h);
    if target_w == image.width && target_h == image.height {
        return Ok(image);
    }
    let target_bytes = u64::from(target_w)
        .saturating_mul(u64::from(target_h))
        .saturating_mul(4);
    if target_bytes > MAX_ALLOC {
        return Err(format!(
            "cannot resize image to {target_w}x{target_h}: exceeds memory limit"
        ));
    }
    let src = FirImage::from_vec_u8(image.width, image.height, image.rgba, PixelType::U8x4)
        .map_err(|e| format!("cannot prepare image for resizing: {e}"))?;
    let mut dst = FirImage::new(target_w, target_h, PixelType::U8x4);
    let mut resizer = Resizer::new();
    // The data is premultiplied, so resizing each channel linearly is correct.
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3))
        .with_mul_div_alpha(false);
    resizer
        .resize(&src, &mut dst, &options)
        .map_err(|e| format!("cannot resize image: {e}"))?;
    Ok(DecodedImage {
        width: target_w,
        height: target_h,
        rgba: dst.into_vec(),
        source_width: image.source_width,
        source_height: image.source_height,
    })
}

/// Read only the natural dimensions of an image without decoding all pixels.
pub fn image_dimensions(path: &Path) -> Result<(u32, u32), String> {
    if is_svg_extension(path) {
        let bytes = read_image_bytes(path)?;
        let bytes = if is_gzip(&bytes) {
            gunzip_svg(path, &bytes)?
        } else {
            bytes
        };
        let options = resvg::usvg::Options::default();
        let tree = resvg::usvg::Tree::from_data(&bytes, &options)
            .map_err(|e| format!("invalid SVG: {e}"))?;
        let size = tree.size();
        return Ok((
            size.width().round().max(1.0) as u32,
            size.height().round().max(1.0) as u32,
        ));
    }
    #[cfg(feature = "codec-jxl")]
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jxl"))
    {
        let file = open_image_regular(path)?;
        let decoder = jxl_oxide::integration::JxlDecoder::new(file)
            .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
        let (width, height) = decoder.dimensions();
        if width == 0 || height == 0 {
            return Err("image has zero dimensions".to_string());
        }
        return Ok((width, height));
    }
    let reader = image::ImageReader::with_format(
        std::io::BufReader::new(open_image_regular(path)?),
        image::ImageFormat::from_path(path).unwrap_or(image::ImageFormat::Png),
    );
    let reader = reader
        .with_guessed_format()
        .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| format!("cannot read dimensions of {}: {e}", path.display()))?;
    if width == 0 || height == 0 {
        return Err("image has zero dimensions".to_string());
    }
    Ok((width, height))
}

/// Limits applied to still and animated raster decoding.
fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// Decode an animated GIF/WebP into frames (premultiplied RGBA) and delays.
pub fn decode_animation(
    path: &Path,
    max_w: u32,
    max_h: u32,
) -> Result<Vec<(DecodedImage, u32)>, String> {
    decode_animation_cancellable(path, max_w, max_h, || false)
}

/// Decode an animated image, polling `cancelled` between frames so a stale
/// animation stops promptly instead of decoding to completion. Returns an
/// error once cancellation is requested.
pub(crate) fn decode_animation_cancellable(
    path: &Path,
    max_w: u32,
    max_h: u32,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(DecodedImage, u32)>, String> {
    use image::AnimationDecoder;
    if cancelled() {
        return Err("animation decode cancelled".to_string());
    }
    let max_w = max_w.clamp(1, MAX_DIMENSION);
    let max_h = max_h.clamp(1, MAX_DIMENSION);
    let bytes = read_image_bytes(path)?;
    let is_gif = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let mut frames = Vec::new();
    // Bound total decoded animation memory so huge animated files cannot
    // blow the image-mode RSS budget. Very long animations are truncated.
    const MAX_ANIMATION_BYTES: usize = 64 * 1024 * 1024;
    const MAX_ANIMATION_FRAMES: usize = 512;
    let mut total_bytes = 0usize;
    let cursor = std::io::Cursor::new(bytes);
    let iter: Box<dyn Iterator<Item = image::ImageResult<image::Frame>>> = if is_gif {
        let mut decoder = image::codecs::gif::GifDecoder::new(cursor).map_err(|e| e.to_string())?;
        decoder
            .set_limits(image_limits())
            .map_err(|e| e.to_string())?;
        Box::new(decoder.into_frames())
    } else {
        let decoder = image::codecs::webp::WebPDecoder::new(cursor).map_err(|e| e.to_string())?;
        let (width, height) = decoder.dimensions();
        check_animation_dimensions(width, height)?;
        if !decoder.has_animation() {
            // Static WebP: decode it once as a still image so the caller can
            // use the frame as the preview thumbnail instead of decoding the
            // file a second time through the regular thumbnail path.
            let still = image::DynamicImage::from_decoder(decoder)
                .map_err(|e| format!("cannot decode WebP: {e}"))?;
            let rgba = still.to_rgba8();
            let (width, height) = rgba.dimensions();
            if width == 0 || height == 0 {
                return Err("image has zero dimensions".to_string());
            }
            let mut data = rgba.into_raw();
            premultiply(&mut data);
            let image = resize_image(
                DecodedImage {
                    width,
                    height,
                    rgba: data,
                    source_width: width,
                    source_height: height,
                },
                max_w,
                max_h,
            )?;
            return Ok(vec![(image, 100)]);
        }
        Box::new(decoder.into_frames())
    };
    for frame in iter {
        if cancelled() {
            return Err("animation decode cancelled".to_string());
        }
        let frame = frame.map_err(|e| e.to_string())?;
        let delay = frame.delay().numer_denom_ms();
        let delay_ms = if delay.0 == 0 {
            100
        } else {
            (delay.0 as u64 / delay.1.max(1) as u64).max(10) as u32
        };
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        let mut data = buffer.into_raw();
        premultiply(&mut data);
        let source_width = width;
        let source_height = height;
        let image = resize_image(
            DecodedImage {
                width,
                height,
                rgba: data,
                source_width,
                source_height,
            },
            max_w,
            max_h,
        )?;
        frames.push((image, delay_ms));
        if let Some((image, _)) = frames.last() {
            total_bytes += image.rgba.len();
        }
        if frames.len() >= MAX_ANIMATION_FRAMES || total_bytes >= MAX_ANIMATION_BYTES {
            break;
        }
    }
    if cancelled() {
        return Err("animation decode cancelled".to_string());
    }
    if frames.is_empty() {
        return Err("animation has no frames".to_string());
    }
    Ok(frames)
}

/// Reject animation canvases that would exceed the dimension or allocation
/// limits before a frame decoder allocates its buffer.
fn check_animation_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("image has zero dimensions".to_string());
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "animation dimensions {width}x{height} exceed the {MAX_DIMENSION} pixel limit"
        ));
    }
    let bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if bytes > MAX_ALLOC {
        return Err(format!(
            "animation dimensions {width}x{height} exceed the {MAX_ALLOC} byte allocation limit"
        ));
    }
    Ok(())
}

// Small helper so the resize options builder stays readable.
trait OptionsExt {
    fn with_mul_div_alpha(self, enabled: bool) -> Self;
}

impl OptionsExt for ResizeOptions {
    fn with_mul_div_alpha(mut self, enabled: bool) -> Self {
        self.mul_div_alpha = enabled;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-img-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_png(path: &Path, width: u32, height: u32, color: Rgba<u8>) {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(width, height, color);
        img.save(path)
            .unwrap_or_else(|err| panic!("save {}: {err}", path.display()));
    }

    #[test]
    fn fits_within_preserving_aspect() {
        assert_eq!(fit_within(4000, 3000, 256, 256), (256, 192));
        assert_eq!(fit_within(100, 50, 256, 256), (100, 50));
        assert_eq!(fit_within(0, 10, 10, 10), (1, 1));
    }

    #[test]
    fn decodes_and_downscales_png() {
        let dir = temp_dir("png");
        let path = dir.join("big.png");
        write_png(&path, 800, 400, Rgba([200, 50, 25, 255]));
        let thumb = decode_file_fit(&path, 256, 256).unwrap();
        assert_eq!((thumb.width, thumb.height), (256, 128));
        assert_eq!(thumb.rgba.len(), 256 * 128 * 4);
        assert_eq!(&thumb.rgba[..4], &[200, 50, 25, 255]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn premultiplies_translucent_pixels() {
        let dir = temp_dir("premul");
        let path = dir.join("translucent.png");
        write_png(&path, 4, 4, Rgba([200, 100, 50, 128]));
        let img = decode_file_fit(&path, 64, 64).unwrap();
        assert_eq!(&img.rgba[..4], &[100, 50, 25, 128]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rasterizes_svg_at_target_size() {
        let dir = temp_dir("svg");
        let path = dir.join("icon.svg");
        fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"><rect width="100" height="50" fill="#00ff00"/></svg>"##,
        )
        .unwrap();
        let img = decode_file_fit(&path, 64, 64).unwrap();
        assert_eq!((img.width, img.height), (64, 32));
        assert_eq!(&img.rgba[..4], &[0, 255, 0, 255]);
        assert_eq!(image_dimensions(&path).unwrap(), (100, 50));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_headers_without_full_decode() {
        let dir = temp_dir("dims");
        let path = dir.join("a.png");
        write_png(&path, 321, 123, Rgba([1, 2, 3, 255]));
        assert_eq!(image_dimensions(&path).unwrap(), (321, 123));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_and_missing_inputs_error_without_panicking() {
        let dir = temp_dir("bad");
        let path = dir.join("bad.png");
        fs::write(&path, b"not an image").unwrap();
        assert!(decode_file_fit(&path, 64, 64).is_err());
        assert!(decode_file_fit(&dir.join("missing.png"), 64, 64).is_err());
        assert!(image_dimensions(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_regular_and_oversized_image_sources() {
        let dir = temp_dir("bounded");
        let fifo = dir.join("pipe.png");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: c_path is a valid NUL-terminated path inside our temp dir.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let err = decode_file_fit(&fifo, 64, 64).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
        let err = image_dimensions(&fifo).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
        let err = decode_animation(&fifo, 64, 64).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");

        // A sparse file past the 256 MiB compressed cap is rejected from its
        // metadata before any allocation happens.
        let huge = dir.join("huge.png");
        let file = fs::File::create(&huge).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        let err = decode_file_fit(&huge, 64, 64).unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        let err = decode_animation(&huge, 64, 64).unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        // SVG/Z dimensions share the same bounded whole-file read path.
        let huge_svg = dir.join("huge.svg");
        let file = fs::File::create(&huge_svg).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        let err = image_dimensions(&huge_svg).unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        let err = decode_file_fit(&huge_svg, 64, 64).unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gif_animation_decoding_returns_frames_with_delays() {
        let dir = temp_dir("gif");
        let path = dir.join("anim.gif");
        // Two-frame 2x2 GIF: red then blue, 100ms each.
        let mut encoder = image::codecs::gif::GifEncoder::new(fs::File::create(&path).unwrap());
        let frame1: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
        let frame2: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(2, 2, Rgba([0, 0, 255, 255]));
        encoder
            .encode_frame(image::Frame::from_parts(
                frame1,
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
        encoder
            .encode_frame(image::Frame::from_parts(
                frame2,
                0,
                0,
                image::Delay::from_numer_denom_ms(200, 1),
            ))
            .unwrap();
        drop(encoder);
        let frames = decode_animation(&path, 16, 16).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1, 100);
        assert_eq!(frames[1].1, 200);
        assert_eq!(&frames[0].0.rgba[..4], &[255, 0, 0, 255]);
        let _ = fs::remove_dir_all(&dir);
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decodes_gzip_compressed_svg_and_rejects_bad_gzip() {
        let dir = temp_dir("svgz");
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"><rect width="100" height="50" fill="#00ff00"/></svg>"##;
        let path = dir.join("icon.svgz");
        fs::write(&path, gzip(svg.as_bytes())).unwrap();
        let img = decode_file_fit(&path, 64, 64).unwrap();
        assert_eq!((img.width, img.height), (64, 32));
        assert_eq!(&img.rgba[..4], &[0, 255, 0, 255]);
        assert_eq!(image_dimensions(&path).unwrap(), (100, 50));

        // Raw gzip is only treated as SVG after it is inflated.
        let sniffed = dir.join("compressed.bin");
        fs::write(&sniffed, gzip(svg.as_bytes())).unwrap();
        let img = decode_file_fit(&sniffed, 64, 64).unwrap();
        assert_eq!((img.width, img.height), (64, 32));

        // Corrupt gzip errors without panicking.
        let bad = dir.join("bad.svgz");
        fs::write(&bad, [0x1f, 0x8b, 0x08, 0x00, 0xde, 0xad, 0xbe, 0xef]).unwrap();
        assert!(decode_file_fit(&bad, 64, 64).is_err());
        assert!(image_dimensions(&bad).is_err());

        // Valid gzip that does not contain an SVG still fails to decode.
        let not_svg = dir.join("not-svg.svgz");
        fs::write(&not_svg, gzip(b"plain text, not svg")).unwrap();
        assert!(decode_file_fit(&not_svg, 64, 64).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn static_webp_is_returned_as_a_single_frame() {
        use image::ImageEncoder;
        let dir = temp_dir("webp-still");
        let path = dir.join("still.webp");
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(4, 2, Rgba([10, 20, 30, 255]));
        let file = fs::File::create(&path).unwrap();
        image::codecs::webp::WebPEncoder::new_lossless(file)
            .write_image(img.as_raw(), 4, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        let frames = decode_animation(&path, 16, 16).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].0.width, frames[0].0.height), (4, 2));
        assert_eq!(&frames[0].0.rgba[..4], &[10, 20, 30, 255]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn animation_limits_reject_oversized_canvases() {
        assert!(check_animation_dimensions(0, 10).is_err());
        assert!(check_animation_dimensions(MAX_DIMENSION + 1, 10).is_err());
        assert!(check_animation_dimensions(MAX_DIMENSION, MAX_DIMENSION).is_err());
        assert!(check_animation_dimensions(64, 64).is_ok());

        let dir = temp_dir("gif-huge");
        let path = dir.join("huge.gif");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GIF89a");
        bytes.extend_from_slice(&((MAX_DIMENSION + 1) as u16).to_le_bytes());
        bytes.extend_from_slice(&10u16.to_le_bytes());
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x3b]);
        fs::write(&path, bytes).unwrap();
        assert!(decode_animation(&path, 64, 64).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn animation_decoding_stops_between_frames_when_cancelled() {
        let dir = temp_dir("cancel");
        let path = dir.join("anim.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(fs::File::create(&path).unwrap());
        for color in [[255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 0, 255]] {
            let frame: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(2, 2, Rgba(color));
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .unwrap();
        }
        drop(encoder);
        let calls = AtomicUsize::new(0);
        // Let the first frame decode, then cancel before the second.
        let result = decode_animation_cancellable(&path, 16, 16, || {
            calls.fetch_add(1, Ordering::SeqCst) >= 2
        });
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(any(feature = "codec-avif", feature = "codec-jxl"))]
    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    #[cfg(feature = "codec-avif")]
    #[test]
    fn decodes_avif_fixture() {
        let path = fixture("sample.avif");
        assert_eq!(format_name_from_path(&path), Some("AVIF"));
        assert_eq!(image_dimensions(&path).unwrap(), (48, 32));
        let image = decode_file_fit(&path, 24, 24).unwrap();
        assert!(image.width <= 24 && image.height <= 24);
        assert_eq!((image.source_width, image.source_height), (48, 32));
        assert_eq!(image.rgba.len(), (image.width * image.height * 4) as usize);
    }

    #[cfg(feature = "codec-jxl")]
    #[test]
    fn decodes_jxl_fixture() {
        let path = fixture("sample.jxl");
        assert_eq!(format_name_from_path(&path), Some("JXL"));
        assert_eq!(image_dimensions(&path).unwrap(), (48, 32));
        let image = decode_file_fit(&path, 24, 24).unwrap();
        assert!(image.width <= 24 && image.height <= 24);
        assert_eq!((image.source_width, image.source_height), (48, 32));
        assert_eq!(image.rgba.len(), (image.width * image.height * 4) as usize);
    }

    #[cfg(not(feature = "codec-avif"))]
    #[test]
    fn avif_is_not_advertised_in_core_build() {
        assert_eq!(format_name_from_path(std::path::Path::new("x.avif")), None);
        assert!(!is_supported_extension(std::path::Path::new("x.avif")));
    }

    #[cfg(not(feature = "codec-jxl"))]
    #[test]
    fn jxl_is_not_advertised_in_core_build() {
        assert_eq!(format_name_from_path(std::path::Path::new("x.jxl")), None);
        assert!(!is_supported_extension(std::path::Path::new("x.jxl")));
    }
}
