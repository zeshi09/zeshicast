//! Off-thread image decoding with a small thumbnail cache (R4.5).
//!
//! `gdk::Texture::from_file` / `save_to_png_bytes` decode and encode on the
//! calling thread, so a big clipboard screenshot or an album cover froze the
//! launcher while it was read. Here the worker reads the file under a byte
//! limit, decodes it with gdk-pixbuf (downscaled to at most [`THUMB_MAX_EDGE`])
//! and hands back plain pixel bytes; only the cheap `MemoryTexture` wrapper is
//! built on the main thread, because gdk objects are not `Send`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use gtk::gdk;
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf, PixbufLoader};
use gtk::glib;
use gtk::prelude::*;

/// Longest edge of a decoded thumbnail, in pixels.
pub(crate) const THUMB_MAX_EDGE: u32 = 512;
/// Thumbnails kept in the cache.
pub(crate) const CACHE_CAPACITY: usize = 32;
/// Byte limit for clipboard images read back from the cache directory.
pub(crate) const MAX_CLIPBOARD_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Largest texture (in RGBA bytes) we copy off the main thread for encoding.
const MAX_ENCODE_BYTES: usize = 64 * 1024 * 1024;

/// Least-recently-used cache. Std-only; the capacity is tiny, so a linear scan
/// over a deque is cheaper than any bookkeeping.
pub(crate) struct Lru<K, V> {
    capacity: usize,
    /// Front is the most recently used entry.
    entries: VecDeque<(K, V)>,
}

impl<K: PartialEq, V> Lru<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(index)?;
        self.entries.push_front(entry);
        self.entries.front().map(|(_, value)| value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        self.entries.retain(|(k, _)| *k != key);
        self.entries.push_front((key, value));
        self.entries.truncate(self.capacity);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Size to scale a `width`x`height` image to so it fits in a `max` square,
/// keeping the aspect ratio. Never upscales and never returns a zero edge.
pub(crate) fn fit_within(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    if width <= max && height <= max {
        return (width, height);
    }
    let scale = f64::from(max) / f64::from(width.max(height));
    let scaled = |edge: u32| ((f64::from(edge) * scale).round() as u32).clamp(1, max);
    (scaled(width), scaled(height))
}

/// Decoded pixels, safe to move between threads.
pub(crate) struct Thumb {
    pub(crate) width: i32,
    pub(crate) height: i32,
    rowstride: i32,
    has_alpha: bool,
    pixels: glib::Bytes,
    /// Dimensions of the image before downscaling.
    pub(crate) source_size: (i32, i32),
}

/// A texture ready to show, plus the original image size.
#[derive(Clone)]
pub(crate) struct Loaded {
    pub(crate) texture: gdk::Texture,
    pub(crate) source_size: (i32, i32),
}

impl Thumb {
    fn from_pixbuf(pixbuf: &Pixbuf, source_size: (i32, i32)) -> Self {
        Self {
            width: pixbuf.width(),
            height: pixbuf.height(),
            rowstride: pixbuf.rowstride(),
            has_alpha: pixbuf.has_alpha(),
            pixels: pixbuf.read_pixel_bytes(),
            source_size,
        }
    }

    /// Wraps the pixels in a texture; cheap, main thread only.
    pub(crate) fn into_loaded(self) -> Loaded {
        let format = if self.has_alpha {
            gdk::MemoryFormat::R8g8b8a8
        } else {
            gdk::MemoryFormat::R8g8b8
        };
        let texture = gdk::MemoryTexture::new(
            self.width,
            self.height,
            format,
            &self.pixels,
            self.rowstride as usize,
        );
        Loaded {
            texture: texture.upcast(),
            source_size: self.source_size,
        }
    }
}

fn to_io(error: glib::Error) -> io::Error {
    io::Error::other(error.to_string())
}

/// Images above this many pixels are refused before decoding: a few bytes of
/// PNG can declare dimensions that need gigabytes of pixels.
const MAX_DECODE_PIXELS: u64 = 64 * 1024 * 1024;

fn over_pixel_cap(width: i32, height: i32) -> bool {
    i64::from(width.max(0)) * i64::from(height.max(0)) > MAX_DECODE_PIXELS as i64
}

/// How much of a file is read to find its dimensions.
const HEADER_PROBE_BYTES: usize = 64 * 1024;

/// The dimensions an image declares in its header, read without decoding.
///
/// gdk-pixbuf cannot be trusted with this: its loaders allocate the full
/// declared size before `size-prepared`'s requested size is applied, so a
/// 40-byte PNG claiming 100000x100000 asks for 40 GB (this OOM-killed the
/// test run). Only formats clipboards and cover art actually use are known;
/// anything else is refused.
fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let le16 = |at: usize| {
        Some(u32::from(u16::from_le_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let be32 = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let le24 = |at: usize| {
        let b = bytes.get(at..at + 3)?;
        Some(u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16))
    };
    let le_i32 = |at: usize| Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));

    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16) == Some(b"IHDR") {
        return Some((be32(16)?, be32(20)?));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some((le16(6)?, le16(8)?));
    }
    if bytes.starts_with(b"BM") {
        return Some((le_i32(18)?.unsigned_abs(), le_i32(22)?.unsigned_abs()));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return match bytes.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let b = bytes.get(21..25)?;
                let bits = u32::from_le_bytes(b.try_into().ok()?);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        };
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        // Walk the JPEG segments to the first start-of-frame marker.
        let mut at = 2;
        while at + 4 <= bytes.len() {
            if bytes[at] != 0xff {
                return None;
            }
            let marker = bytes[at + 1];
            if marker == 0xff {
                at += 1;
                continue;
            }
            let is_sof = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
            if is_sof {
                return Some((be16(at + 7)?, be16(at + 5)?));
            }
            at += 2 + usize::try_from(be16(at + 2)?).ok()?;
        }
        return None;
    }
    None
}

/// Refuses an image whose header is unknown or declares too many pixels,
/// before any decoder sees it.
fn check_dimensions(header: &[u8]) -> io::Result<(u32, u32)> {
    let (width, height) =
        image_dimensions(header).ok_or_else(|| io::Error::other("unrecognised image format"))?;
    // A zero side made "0 x 2^31" pass the pixel cap (the product is 0), and
    // the caller's `as i32` then turned the other side negative.
    let (Ok(w), Ok(h)) = (i32::try_from(width), i32::try_from(height)) else {
        return Err(io::Error::other(format!(
            "image is {width}x{height}, over the pixel limit"
        )));
    };
    if w == 0 || h == 0 {
        return Err(io::Error::other(format!(
            "image is {width}x{height}, empty"
        )));
    }
    if over_pixel_cap(w, h) {
        return Err(io::Error::other(format!(
            "image is {width}x{height}, over the pixel limit"
        )));
    }
    Ok((width, height))
}

/// Refuses files larger than `max_bytes` (or not regular files).
pub(crate) fn check_size(path: &Path, max_bytes: u64) -> io::Result<()> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if meta.len() > max_bytes {
        return Err(io::Error::other(format!(
            "image is {} bytes, over the {max_bytes} byte limit",
            meta.len()
        )));
    }
    Ok(())
}

/// Reads and decodes `path` into a thumbnail. Blocking: run it on a worker.
pub(crate) fn decode_file(path: &Path, max_bytes: u64) -> io::Result<Thumb> {
    check_size(path, max_bytes)?;
    // Our own header read gives the real size (and refuses a pixel bomb) before
    // gdk-pixbuf allocates anything; it also lets us decode straight to the
    // thumbnail size (`from_file_at_scale` alone would also upscale).
    use std::io::Read as _;
    let mut header = Vec::with_capacity(HEADER_PROBE_BYTES);
    std::io::Read::take(std::fs::File::open(path)?, HEADER_PROBE_BYTES as u64)
        .read_to_end(&mut header)?;
    let (width, height) = check_dimensions(&header)?;
    let (w, h) = (width as i32, height as i32);
    let (tw, th) = fit_within(width, height, THUMB_MAX_EDGE);
    let pixbuf = if (tw as i32, th as i32) == (w, h) {
        Pixbuf::from_file(path)
    } else {
        Pixbuf::from_file_at_scale(path, tw as i32, th as i32, false)
    }
    .map_err(to_io)?;
    Ok(Thumb::from_pixbuf(&pixbuf, (w, h)))
}

/// Decodes in-memory image bytes (already size-capped by the caller).
pub(crate) fn decode_bytes(bytes: &[u8]) -> io::Result<Thumb> {
    // Refused from the header alone: gdk-pixbuf would allocate a pixel bomb's
    // full declared size before any size callback could stop it.
    check_dimensions(&bytes[..bytes.len().min(HEADER_PROBE_BYTES)])?;
    let loader = PixbufLoader::new();
    let written = loader.write(bytes);
    let closed = loader.close();
    written.map_err(to_io)?;
    closed.map_err(to_io)?;
    let pixbuf = loader
        .pixbuf()
        .ok_or_else(|| io::Error::other("unrecognised image format"))?;
    let source = (pixbuf.width(), pixbuf.height());
    let (tw, th) = fit_within(
        source.0.max(0) as u32,
        source.1.max(0) as u32,
        THUMB_MAX_EDGE,
    );
    if (tw as i32, th as i32) == source {
        return Ok(Thumb::from_pixbuf(&pixbuf, source));
    }
    let scaled = pixbuf
        .scale_simple(tw as i32, th as i32, InterpType::Bilinear)
        .ok_or_else(|| io::Error::other("could not scale the image"))?;
    Ok(Thumb::from_pixbuf(&scaled, source))
}

thread_local! {
    static CACHE: RefCell<Lru<PathBuf, Loaded>> = RefCell::new(Lru::new(CACHE_CAPACITY));
}

/// Longest edge an SVG notification icon is rendered at.
const ICON_RENDER_EDGE: u32 = 128;
/// Raster notification icons above this many pixels are refused.
const MAX_ICON_PIXELS: u64 = 2048 * 2048;

/// Decodes a notification's icon file, which the sender chose. Raster images
/// are limited by their declared size before any decoder sees them; SVG is
/// rendered at [`ICON_RENDER_EDGE`] whatever it declares. Blocking.
pub(crate) fn decode_icon(bytes: &[u8]) -> io::Result<Thumb> {
    if looks_like_svg(bytes) {
        return decode_svg(bytes);
    }
    let (width, height) = check_dimensions(&bytes[..bytes.len().min(HEADER_PROBE_BYTES)])?;
    if u64::from(width) * u64::from(height) > MAX_ICON_PIXELS {
        return Err(io::Error::other(format!(
            "icon is {width}x{height}, over the pixel limit"
        )));
    }
    decode_bytes(bytes)
}

/// Markup, or gzip (`.svgz`). Only the SVG loader gets either, and it fails on
/// anything else.
fn looks_like_svg(bytes: &[u8]) -> bool {
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    bytes.starts_with(&[0x1f, 0x8b]) || text.trim_ascii_start().starts_with(b"<")
}

fn decode_svg(bytes: &[u8]) -> io::Result<Thumb> {
    let loader = PixbufLoader::with_type("svg").map_err(to_io)?;
    loader.connect_size_prepared(|loader, width, height| {
        let longest = f64::from(width.max(height).max(1));
        let scaled = |side: i32| {
            (f64::from(side) * f64::from(ICON_RENDER_EDGE) / longest)
                .round()
                .max(1.0) as i32
        };
        loader.set_size(scaled(width), scaled(height));
    });
    let written = loader.write(bytes);
    let closed = loader.close();
    written.map_err(to_io)?;
    closed.map_err(to_io)?;
    let pixbuf = loader
        .pixbuf()
        .ok_or_else(|| io::Error::other("unrecognised image format"))?;
    let size = (pixbuf.width(), pixbuf.height());
    Ok(Thumb::from_pixbuf(&pixbuf, size))
}

/// Loads a thumbnail of `path` off the main thread and calls `on_ready` on it
/// (with `None` on any failure). With `cache`, the path must be immutable
/// (clipboard images are content-addressed) and repeated views are instant.
pub(crate) fn load_file_async(
    path: PathBuf,
    max_bytes: u64,
    cache: bool,
    on_ready: impl FnOnce(Option<Loaded>) + 'static,
) {
    if cache && let Some(hit) = CACHE.with(|c| c.borrow_mut().get(&path).cloned()) {
        on_ready(Some(hit));
        return;
    }
    let key = path.clone();
    crate::ui::worker::spawn_blocking_then(
        move || match decode_file(&path, max_bytes) {
            Ok(thumb) => Some(thumb),
            Err(error) => {
                log::debug!("could not load image {}: {error}", path.display());
                None
            }
        },
        move |thumb| {
            let loaded = thumb.map(Thumb::into_loaded);
            if cache && let Some(loaded) = &loaded {
                CACHE.with(|c| c.borrow_mut().insert(key, loaded.clone()));
            }
            on_ready(loaded);
        },
    );
}

/// Decodes image bytes off the main thread (remote cover art).
pub(crate) fn load_bytes_async(bytes: Vec<u8>, on_ready: impl FnOnce(Option<Loaded>) + 'static) {
    crate::ui::worker::spawn_blocking_then(
        move || decode_bytes(&bytes).ok(),
        move |thumb| on_ready(thumb.map(Thumb::into_loaded)),
    );
}

/// Pixels copied out of a texture as cairo's premultiplied ARGB32; the worker
/// converts and encodes them.
pub(crate) struct RawImage {
    width: i32,
    height: i32,
    argb: Vec<u8>,
}

/// Copies a texture's pixels (a memcpy-sized job, unlike PNG encoding).
/// `None` when the texture is empty or unreasonably large.
pub(crate) fn download_rgba(texture: &gdk::Texture) -> Option<RawImage> {
    let (width, height) = (texture.width(), texture.height());
    let stride = width.checked_mul(4)? as usize;
    let len = stride.checked_mul(height as usize)?;
    if width <= 0 || height <= 0 || len > MAX_ENCODE_BYTES {
        return None;
    }
    let mut data = vec![0u8; len];
    texture.download(&mut data, stride);
    Some(RawImage {
        width,
        height,
        argb: data,
    })
}

/// Converts cairo's native-endian premultiplied ARGB32 (what
/// `Texture::download` produces) to straight RGBA bytes.
fn argb_premultiplied_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(4) {
        let pixel = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let a = (pixel >> 24) as u8;
        let channel = |shift: u32| {
            let value = (pixel >> shift) & 0xff;
            if a == 0 || a == 255 {
                value as u8
            } else {
                ((value * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
            }
        };
        out.extend_from_slice(&[channel(16), channel(8), channel(0), a]);
    }
    out
}

/// PNG-encodes `image`. Blocking: run it on a worker.
pub(crate) fn encode_png(image: RawImage) -> io::Result<Vec<u8>> {
    let RawImage {
        width,
        height,
        argb,
    } = image;
    let rgba = argb_premultiplied_to_rgba(&argb);
    let pixbuf = Pixbuf::from_mut_slice(rgba, Colorspace::Rgb, true, 8, width, height, width * 4);
    pixbuf.save_to_bufferv("png", &[]).map_err(to_io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_least_recently_used() {
        let mut lru = Lru::new(2);
        lru.insert("a", 1);
        lru.insert("b", 2);
        assert_eq!(lru.get(&"a"), Some(&1)); // "b" is now the oldest
        lru.insert("c", 3);
        assert_eq!(lru.get(&"b"), None);
        assert_eq!(lru.get(&"a"), Some(&1));
        assert_eq!(lru.get(&"c"), Some(&3));
        assert_eq!(lru.len(), 2);
    }

    #[test]
    fn lru_insert_replaces_same_key_and_respects_capacity() {
        let mut lru = Lru::new(CACHE_CAPACITY);
        for i in 0..100 {
            lru.insert(i, i);
        }
        assert_eq!(lru.len(), CACHE_CAPACITY);
        assert_eq!(lru.get(&99), Some(&99));
        assert_eq!(lru.get(&67), None);
        lru.insert(99, 0);
        assert_eq!(lru.len(), CACHE_CAPACITY);
        assert_eq!(lru.get(&99), Some(&0));
    }

    #[test]
    fn fit_within_keeps_aspect_and_never_upscales() {
        assert_eq!(fit_within(100, 50, 512), (100, 50));
        assert_eq!(fit_within(1024, 512, 512), (512, 256));
        assert_eq!(fit_within(512, 2048, 512), (128, 512));
        assert_eq!(fit_within(4000, 1, 512), (512, 1));
        assert_eq!(fit_within(0, 10, 512), (1, 1));
    }

    #[test]
    fn pixel_cap_refuses_huge_dimensions_without_overflow() {
        assert!(!over_pixel_cap(8000, 8000));
        assert!(over_pixel_cap(100_000, 100_000));
        assert!(over_pixel_cap(i32::MAX, i32::MAX));
    }

    #[test]
    fn a_tiny_png_declaring_huge_dimensions_is_refused() {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = !0u32;
            for byte in data {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
                }
            }
            !crc
        }
        // A signature, a valid IHDR and the start of IDAT, declaring 100000x100000.
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        png.extend_from_slice(&[
            0, 0, 0, 8, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0, 0, 0, 0, 0, 0,
        ]);
        // Only the header check runs: handing this to gdk-pixbuf allocates
        // 40 GB (it OOM-killed an earlier version of this test).
        assert_eq!(image_dimensions(&png), Some((100_000, 100_000)));
        let error = check_dimensions(&png).expect_err("refused");
        assert!(error.to_string().contains("pixel limit"), "{error}");
    }

    #[test]
    fn headers_of_common_formats_give_their_dimensions() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0x40, 0x01, 0xf0, 0x00]);
        assert_eq!(image_dimensions(&gif), Some((320, 240)));

        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&640i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-480i32).to_le_bytes());
        assert_eq!(image_dimensions(&bmp), Some((640, 480)));

        // SOI, an APP0 segment to skip, then SOF0 with height 600, width 800.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0, 0];
        jpeg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 8, 0x02, 0x58, 0x03, 0x20]);
        assert_eq!(image_dimensions(&jpeg), Some((800, 600)));

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.resize(30, 0);
        webp[24..27].copy_from_slice(&[0xff, 0x03, 0x00]); // width - 1 = 1023
        webp[27..30].copy_from_slice(&[0xff, 0x01, 0x00]); // height - 1 = 511
        assert_eq!(image_dimensions(&webp), Some((1024, 512)));

        assert_eq!(image_dimensions(b"not an image"), None);
        assert!(check_dimensions(b"not an image").is_err());
        assert!(check_dimensions(&gif).is_ok());
    }

    #[test]
    fn an_empty_or_huge_side_is_refused() {
        let gif = |w: u16, h: u16| {
            let mut gif = b"GIF89a".to_vec();
            gif.extend_from_slice(&w.to_le_bytes());
            gif.extend_from_slice(&h.to_le_bytes());
            gif
        };
        assert!(check_dimensions(&gif(0, 240)).is_err());
        assert!(check_dimensions(&gif(320, 0)).is_err());
        // 0 x 2^31: the product passed the cap, the cast went negative.
        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&0i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&i32::MIN.to_le_bytes());
        assert_eq!(image_dimensions(&bmp), Some((0, 1 << 31)));
        assert!(check_dimensions(&bmp).is_err());
    }

    #[test]
    fn oversized_file_is_refused_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        std::fs::write(&path, vec![0u8; 2048]).unwrap();
        assert!(check_size(&path, 4096).is_ok());
        assert!(check_size(&path, 1024).is_err());
        assert!(decode_file(&path, 1024).is_err());
        assert!(check_size(dir.path(), 1 << 20).is_err());
        assert!(check_size(&dir.path().join("missing"), 1 << 20).is_err());
    }

    #[test]
    fn premultiplied_argb_becomes_straight_rgba() {
        let px =
            |a: u32, r: u32, g: u32, b: u32| ((a << 24) | (r << 16) | (g << 8) | b).to_ne_bytes();
        let mut data = Vec::new();
        data.extend_from_slice(&px(255, 10, 20, 30));
        data.extend_from_slice(&px(128, 64, 32, 0));
        data.extend_from_slice(&px(0, 0, 0, 0));
        let out = argb_premultiplied_to_rgba(&data);
        assert_eq!(&out[0..4], &[10, 20, 30, 255]);
        assert_eq!(&out[4..8], &[128, 64, 0, 128]);
        assert_eq!(&out[8..12], &[0, 0, 0, 0]);
    }

    #[test]
    fn an_icon_is_limited_by_the_size_it_declares() {
        // A header alone, declaring a huge image: refused before decoding.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&100_000u32.to_be_bytes());
        let error = decode_icon(&png).err().expect("refused");
        assert!(error.to_string().contains("pixel limit"), "{error}");
        // Within the thumbnail cap, but too big for an icon.
        png.truncate(16);
        png.extend_from_slice(&4000u32.to_be_bytes());
        png.extend_from_slice(&4000u32.to_be_bytes());
        let error = decode_icon(&png).err().expect("refused");
        assert!(error.to_string().contains("pixel limit"), "{error}");
    }

    #[test]
    fn an_svg_icon_is_rendered_at_a_bounded_size() {
        // Without the librsvg loader there is no SVG to bound.
        if !Pixbuf::formats()
            .iter()
            .any(|format| format.name().as_deref() == Some("svg"))
        {
            println!("skipped: no SVG pixbuf loader here");
            return;
        }
        let svg = br#"<?xml version="1.0"?>
            <svg xmlns="http://www.w3.org/2000/svg" width="100000" height="50000">
              <rect width="100000" height="50000" fill="red"/>
            </svg>"#;
        let thumb = decode_icon(svg).expect("an SVG icon still loads");
        assert_eq!((thumb.width, thumb.height), (128, 64));
    }
}
