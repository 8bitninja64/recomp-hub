//! QR codes for the open-a-link step, so a link can be opened on a phone (useful where the
//! computer has no handy browser, such as a Steam Deck in Game Mode).

use qrcode::{Color, QrCode};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Modules of white border around the code (the QR standard asks for at least 4).
const QUIET: usize = 4;

/// The code's modules with the white border, one `true` per dark module, row by row; and the
/// side length. None when the text does not fit in a QR code.
pub fn modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let side = width + 2 * QUIET;
    let mut out = vec![false; side * side];
    for (i, color) in colors.iter().enumerate() {
        out[(i / width + QUIET) * side + i % width + QUIET] = *color == Color::Dark;
    }
    Some((side, out))
}

/// The code as an image with one pixel per module, black on white whatever the theme (phone
/// cameras read that best). The window scales it up without smoothing.
pub fn image(text: &str) -> Option<Image> {
    let (side, dark) = modules(text)?;
    let side32 = u32::try_from(side).ok()?;
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(side32, side32);
    for (pixel, dark) in buffer.make_mut_slice().iter_mut().zip(dark) {
        let v = if dark { 0 } else { 255 };
        *pixel = Rgba8Pixel { r: v, g: v, b: v, a: 255 };
    }
    Some(Image::from_rgba8(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_has_its_white_border_and_finder_patterns() {
        let (side, dark) = modules("https://ko-fi.com/8bitninja64").unwrap();
        let at = |x: usize, y: usize| dark[y * side + x];
        // The border is white all round.
        for i in 0..side {
            for j in 0..QUIET {
                assert!(!at(i, j) && !at(j, i) && !at(i, side - 1 - j) && !at(side - 1 - j, i));
            }
        }
        // The top-left finder pattern: a dark 7x7 ring with a dark 3x3 centre.
        for i in 0..7 {
            assert!(at(QUIET + i, QUIET) && at(QUIET, QUIET + i) && at(QUIET + 6, QUIET + i) && at(QUIET + i, QUIET + 6));
        }
        assert!(!at(QUIET + 1, QUIET + 1) && at(QUIET + 3, QUIET + 3));
        // Version 2 or 3 (25 or 29 modules) for an address this long.
        assert!(matches!(side - 2 * QUIET, 25 | 29), "{side}");
    }

    #[test]
    fn text_too_long_for_a_code_gives_none() {
        assert!(modules(&"x".repeat(8000)).is_none());
    }
}
