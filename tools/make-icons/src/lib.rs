//! Renders the Recomp Hub icon (an SVG) into PNG files and a multi-size Windows `.ico`.
//!
//! The generated files are committed under `assets/icon/`. A test checks that they still match
//! what this generator makes from the SVG, so the SVG stays the single source.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// The SVG source, relative to the repository root.
pub const SVG_NAME: &str = "recomp-hub.svg";
/// The generated `.ico`.
pub const ICO_NAME: &str = "recomp-hub.ico";
/// PNG sizes written as `recomp-hub-<size>.png`.
pub const PNG_SIZES: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
/// Sizes inside the `.ico` (an ICO entry cannot be larger than 256).
pub const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// The file name of the PNG for one size.
pub fn png_name(size: u32) -> String {
    format!("recomp-hub-{size}.png")
}

/// Renders the SVG into a square image of `size` pixels.
pub fn render(svg: &[u8], size: u32) -> Result<Pixmap, String> {
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).map_err(|e| format!("the icon SVG cannot be read: {e}"))?;
    let view = tree.size();
    if (view.width() - view.height()).abs() > f32::EPSILON {
        return Err(format!("the icon SVG must be square, it is {}x{}", view.width(), view.height()));
    }
    let mut pixmap = Pixmap::new(size, size).ok_or_else(|| format!("cannot make a {size}x{size} image"))?;
    let scale = size as f32 / view.width();
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Ok(pixmap)
}

/// PNG bytes of a rendered image.
pub fn png_bytes(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    pixmap.encode_png().map_err(|e| format!("PNG encoding failed: {e}"))
}

/// Straight (not premultiplied) RGBA bytes of an image.
pub fn straight_rgba(pixmap: &Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.pixels().len() * 4);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    out
}

/// A 32-bit BMP icon image (BITMAPINFOHEADER, bottom-up BGRA, then the 1-bit AND mask).
fn bmp_icon_image(size: u32, rgba: &[u8]) -> Vec<u8> {
    let n = size as usize;
    let mask_row = n.div_ceil(32) * 4;
    let image_bytes = n * n * 4 + mask_row * n;
    let mut out = Vec::with_capacity(40 + image_bytes);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(2 * size as i32).to_le_bytes()); // biHeight: colour + mask
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&(image_bytes as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&[0u8; 16]); // resolution, colours used, colours important
    for y in (0..n).rev() {
        for x in 0..n {
            let i = (y * n + x) * 4;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    for y in (0..n).rev() {
        let mut row = vec![0u8; mask_row];
        for x in 0..n {
            if rgba[(y * n + x) * 4 + 3] == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

/// Builds a `.ico` from rendered images. Sizes below 256 are stored as 32-bit BMP (understood
/// by every Windows component); 256 is stored as PNG (Windows Vista and later).
pub fn ico_bytes(images: &[(u32, &Pixmap)]) -> Result<Vec<u8>, String> {
    let mut payloads = Vec::new();
    for (size, pixmap) in images {
        if *size == 0 || *size > 256 || pixmap.width() != *size || pixmap.height() != *size {
            return Err(format!("an ICO entry must be square and 1..=256 pixels, got {size}"));
        }
        let data = if *size == 256 { png_bytes(pixmap)? } else { bmp_icon_image(*size, &straight_rgba(pixmap)) };
        payloads.push((*size, data));
    }
    let count = payloads.len();
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    let mut offset = 6 + 16 * count;
    for (size, data) in &payloads {
        let dim = if *size == 256 { 0u8 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in &payloads {
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// One image of a parsed `.ico`.
#[derive(Debug, Clone)]
pub struct IcoEntry {
    pub size: u32,
    pub bit_count: u16,
    pub data: Vec<u8>,
}

impl IcoEntry {
    pub fn is_png(&self) -> bool {
        self.data.starts_with(b"\x89PNG\r\n\x1a\n")
    }

    /// Straight RGBA pixels of a 32-bit BMP entry (top-down), or None for PNG and other kinds.
    pub fn bmp_rgba(&self) -> Option<Vec<u8>> {
        if self.is_png() || self.bit_count != 32 || self.data.len() < 40 {
            return None;
        }
        let n = self.size as usize;
        let header = u32::from_le_bytes(self.data[0..4].try_into().ok()?) as usize;
        let pixels = self.data.get(header..header + n * n * 4)?;
        let mut out = vec![0u8; n * n * 4];
        for y in 0..n {
            let src_row = n - 1 - y;
            for x in 0..n {
                let s = (src_row * n + x) * 4;
                let d = (y * n + x) * 4;
                out[d..d + 4].copy_from_slice(&[pixels[s + 2], pixels[s + 1], pixels[s], pixels[s + 3]]);
            }
        }
        Some(out)
    }
}

/// Parses a `.ico` file (bounds-checked).
pub fn parse_ico(bytes: &[u8]) -> Result<Vec<IcoEntry>, String> {
    let u16_at = |o: usize| bytes.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u16_at(0) != Some(0) || u16_at(2) != Some(1) {
        return Err("not an ICO file".into());
    }
    let count = u16_at(4).ok_or("truncated ICO header")? as usize;
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let e = 6 + 16 * i;
        let dim = *bytes.get(e).ok_or("truncated ICO directory")?;
        let size = if dim == 0 { 256 } else { u32::from(dim) };
        let bit_count = u16_at(e + 6).ok_or("truncated ICO directory")?;
        let len = u32_at(e + 8).ok_or("truncated ICO directory")? as usize;
        let offset = u32_at(e + 12).ok_or("truncated ICO directory")? as usize;
        let data = bytes.get(offset..offset.checked_add(len).ok_or("bad ICO entry")?).ok_or("ICO entry outside the file")?;
        entries.push(IcoEntry { size, bit_count, data: data.to_vec() });
    }
    Ok(entries)
}

/// Every generated file: (file name, bytes), in a fixed order.
pub fn generate(svg: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    let mut rendered = Vec::new();
    for size in PNG_SIZES {
        let pixmap = render(svg, size)?;
        files.push((png_name(size), png_bytes(&pixmap)?));
        rendered.push((size, pixmap));
    }
    let ico_images: Vec<(u32, &Pixmap)> =
        ICO_SIZES.iter().map(|s| (*s, &rendered.iter().find(|(size, _)| size == s).expect("ICO sizes are PNG sizes").1)).collect();
    files.push((ICO_NAME.to_string(), ico_bytes(&ico_images)?));
    Ok(files)
}

/// The largest difference of any channel between two straight RGBA buffers, or None if their
/// lengths differ.
pub fn max_channel_difference(a: &[u8], b: &[u8]) -> Option<u8> {
    (a.len() == b.len()).then(|| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0))
}

#[cfg(test)]
mod tests;
