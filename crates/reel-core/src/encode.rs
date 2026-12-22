//! Pixels to PNG bytes, and to the raw RGB bytes an encoder pipe takes.

use tiny_skia::Pixmap;

/// The pixmap as a PNG file. Pixels are stored premultiplied and are
/// converted to straight alpha on the way out.
pub fn png(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    let mut rgba = Vec::with_capacity(pixmap.width() as usize * pixmap.height() as usize * 4);
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, pixmap.width(), pixmap.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// The pixmap as raw RGB bytes, three per pixel, rows top to bottom with no
/// padding: what the video adapter streams to its encoder. The alpha is
/// dropped after the same demultiplication the PNG path applies, so a
/// translucent frame's colors match what `png` writes.
pub fn rgb24(pixmap: &Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixmap.width() as usize * pixmap.height() as usize * 3);
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        out.extend_from_slice(&[c.red(), c.green(), c.blue()]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    fn pixmap(color: Color) -> Pixmap {
        let mut pixmap = Pixmap::new(4, 3).unwrap();
        pixmap.fill(color);
        pixmap
    }

    #[test]
    fn the_output_is_a_png_with_the_right_size() {
        let bytes = png(&pixmap(Color::from_rgba8(1, 2, 3, 255))).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        let decoded = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        assert_eq!((decoded.info().width, decoded.info().height), (4, 3));
    }

    #[test]
    fn the_same_pixmap_gives_the_same_bytes() {
        let pixmap = pixmap(Color::from_rgba8(9, 8, 7, 255));
        assert_eq!(png(&pixmap).unwrap(), png(&pixmap).unwrap());
    }

    #[test]
    fn the_first_pixel_is_the_fill_color() {
        let bytes = png(&pixmap(Color::from_rgba8(201, 12, 66, 255))).unwrap();
        let mut out = vec![0u8; 4 * 3 * 4];
        let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        reader.next_frame(&mut out).unwrap();
        assert_eq!(&out[..4], &[201, 12, 66, 255]);
    }

    #[test]
    fn a_translucent_pixmap_round_trips_to_its_straight_channels() {
        let bytes = png(&pixmap(Color::from_rgba8(201, 12, 66, 128))).unwrap();
        let mut out = vec![0u8; 4 * 3 * 4];
        let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        reader.next_frame(&mut out).unwrap();
        assert_eq!(&out[..4], &[201, 12, 66, 128]);
    }

    #[test]
    fn the_rgb_bytes_are_the_rows_without_alpha() {
        let bytes = rgb24(&pixmap(Color::from_rgba8(9, 8, 7, 255)));
        assert_eq!(bytes.len(), 4 * 3 * 3);
        for pixel in bytes.chunks(3) {
            assert_eq!(pixel, [9, 8, 7]);
        }
    }

    #[test]
    fn a_translucent_pixel_demultiplies_like_the_png_path() {
        let bytes = rgb24(&pixmap(Color::from_rgba8(201, 12, 66, 128)));
        assert_eq!(bytes.len(), 4 * 3 * 3);
        for pixel in bytes.chunks(3) {
            assert_eq!(pixel, [201, 12, 66]);
        }
    }

    #[test]
    fn the_same_pixmap_gives_the_same_rgb_bytes() {
        let pixmap = pixmap(Color::from_rgba8(9, 8, 7, 255));
        assert_eq!(rgb24(&pixmap), rgb24(&pixmap));
    }
}
