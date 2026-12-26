use super::*;
use std::path::PathBuf;

/// Rasterizing is float arithmetic; allow a tiny difference so a CPU or compiler change cannot
/// make the check flaky, while any real change of the drawing still fails.
const TOLERANCE: u8 = 2;

fn icon_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon")
}

fn svg() -> Vec<u8> {
    std::fs::read(icon_dir().join(SVG_NAME)).expect("assets/icon/recomp-hub.svg is committed")
}

fn decoded_png(bytes: &[u8]) -> Pixmap {
    Pixmap::decode_png(bytes).expect("valid PNG")
}

#[test]
fn render_makes_the_requested_size_and_is_not_empty() {
    let pixmap = render(&svg(), 32).unwrap();
    assert_eq!((pixmap.width(), pixmap.height()), (32, 32));
    let opaque = pixmap.pixels().iter().filter(|p| p.alpha() == 255).count();
    assert!(opaque > 32 * 32 / 2, "the icon should cover most of its square, {opaque} opaque pixels");
    // Rounded corners: the corner pixel is transparent.
    assert_eq!(pixmap.pixels()[0].alpha(), 0);
}

#[test]
fn render_rejects_a_non_square_svg() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32"><rect width="64" height="32"/></svg>"#;
    assert!(render(svg, 32).unwrap_err().contains("square"));
}

#[test]
fn render_rejects_invalid_svg() {
    assert!(render(b"not svg", 16).is_err());
}

#[test]
fn ico_round_trip_keeps_sizes_formats_and_pixels() {
    let svg = svg();
    let images: Vec<(u32, Pixmap)> = ICO_SIZES.iter().map(|s| (*s, render(&svg, *s).unwrap())).collect();
    let refs: Vec<(u32, &Pixmap)> = images.iter().map(|(s, p)| (*s, p)).collect();
    let ico = ico_bytes(&refs).unwrap();
    let entries = parse_ico(&ico).unwrap();
    assert_eq!(entries.iter().map(|e| e.size).collect::<Vec<_>>(), ICO_SIZES.to_vec());
    for (entry, (size, pixmap)) in entries.iter().zip(&images) {
        assert_eq!(entry.bit_count, 32);
        if *size == 256 {
            assert!(entry.is_png());
            assert_eq!(straight_rgba(&decoded_png(&entry.data)), straight_rgba(pixmap));
        } else {
            assert!(!entry.is_png());
            assert_eq!(entry.bmp_rgba().unwrap(), straight_rgba(pixmap), "size {size}");
        }
    }
}

#[test]
fn ico_rejects_sizes_above_256() {
    let p = render(&svg(), 512).unwrap();
    assert!(ico_bytes(&[(512, &p)]).is_err());
}

#[test]
fn parse_ico_rejects_truncated_files() {
    assert!(parse_ico(b"").is_err());
    assert!(parse_ico(&[0, 0, 1, 0, 1, 0]).is_err());
    let mut bad = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
    bad.extend_from_slice(&100u32.to_le_bytes());
    bad.extend_from_slice(&22u32.to_le_bytes());
    assert!(parse_ico(&bad).is_err());
}

#[test]
fn generate_lists_every_png_size_and_the_ico() {
    let files = generate(&svg()).unwrap();
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    let mut expected: Vec<String> = PNG_SIZES.iter().map(|s| png_name(*s)).collect();
    expected.push(ICO_NAME.to_string());
    assert_eq!(names, expected.iter().map(String::as_str).collect::<Vec<_>>());
}

/// The committed PNG and ICO files are what the generator makes from the committed SVG.
/// If this fails after changing the SVG, run `cargo run -p make-icons`.
#[test]
fn committed_files_match_the_generator() {
    let svg = svg();
    for size in PNG_SIZES {
        let path = icon_dir().join(png_name(size));
        let committed = std::fs::read(&path).unwrap_or_else(|e| panic!("{} is missing ({e}); run `cargo run -p make-icons`", path.display()));
        let committed = decoded_png(&committed);
        assert_eq!((committed.width(), committed.height()), (size, size), "{}", path.display());
        let diff = max_channel_difference(&straight_rgba(&committed), &straight_rgba(&render(&svg, size).unwrap())).unwrap();
        assert!(diff <= TOLERANCE, "{} differs from the SVG by {diff}; run `cargo run -p make-icons`", path.display());
    }

    let ico = std::fs::read(icon_dir().join(ICO_NAME)).expect("recomp-hub.ico is committed; run `cargo run -p make-icons`");
    let entries = parse_ico(&ico).unwrap();
    assert_eq!(entries.iter().map(|e| e.size).collect::<Vec<_>>(), ICO_SIZES.to_vec(), "the ICO holds every size");
    for entry in &entries {
        let committed = if entry.is_png() { straight_rgba(&decoded_png(&entry.data)) } else { entry.bmp_rgba().expect("32-bit BMP entry") };
        let diff = max_channel_difference(&committed, &straight_rgba(&render(&svg, entry.size).unwrap())).unwrap();
        assert!(diff <= TOLERANCE, "ICO entry {} differs from the SVG by {diff}; run `cargo run -p make-icons`", entry.size);
    }
}
