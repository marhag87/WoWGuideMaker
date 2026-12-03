//! Reading the WoW client's BLP2 textures, as addons ship them (OpenMap's baked map tiles):
//! DXT1, DXT3 and DXT5 compressed, or uncompressed BGRA. Only the full-size image (mipmap 0)
//! is read.

use image::Rgba;
use image::RgbaImage;

/// Bytes before the first mipmap's data can start: magic, type, four format bytes, width,
/// height, 16 mipmap offsets and 16 sizes, and a 256-colour palette.
const HEADER: usize = 1172;

/// DXT is stored in blocks of 4 × 4 pixels.
const BLOCK: u32 = 4;

/// How each block's alpha is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alpha {
    /// DXT1: none, or a colour index standing for transparent black.
    Dxt1,
    /// DXT3: four bits a pixel.
    Explicit,
    /// DXT5: two end values and three-bit indices between them.
    Interpolated,
}

/// The full-size image of a BLP2 file.
pub fn decode(data: &[u8]) -> Result<RgbaImage, String> {
    if data.len() < HEADER || &data[..4] != b"BLP2" {
        return Err("not a BLP2 texture".into());
    }
    let word = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    if word(4) != 1 {
        return Err(format!(
            "BLP2 type {} (only 1, compressed or plain)",
            word(4)
        ));
    }
    let (compression, alpha_type) = (data[8], data[10]);
    let (width, height) = (word(12), word(16));
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(format!("BLP2 of {width} × {height} pixels"));
    }
    let (offset, size) = (word(20) as usize, word(84) as usize);
    let pixels = offset
        .checked_add(size)
        .and_then(|end| data.get(offset..end))
        .ok_or("BLP2 mipmap 0 lies past the end of the file")?;
    match compression {
        2 => {
            let alpha = match alpha_type {
                0 => Alpha::Dxt1,
                1 => Alpha::Explicit,
                7 => Alpha::Interpolated,
                other => return Err(format!("BLP2 DXT alpha type {other}")),
            };
            dxt(pixels, width, height, alpha)
        }
        3 => {
            let needed = width as usize * height as usize * 4;
            let bytes = pixels.get(..needed).ok_or("BLP2 plain image too short")?;
            let mut image = RgbaImage::new(width, height);
            for (pixel, [b, g, r, a]) in image.pixels_mut().zip(bytes.as_chunks::<4>().0) {
                *pixel = Rgba([*r, *g, *b, *a]);
            }
            Ok(image)
        }
        other => Err(format!(
            "BLP2 compression {other} (only DXT and plain BGRA are read)"
        )),
    }
}

fn dxt(data: &[u8], width: u32, height: u32, alpha: Alpha) -> Result<RgbaImage, String> {
    let block_bytes = if alpha == Alpha::Dxt1 { 8 } else { 16 };
    let (across, down) = (width.div_ceil(BLOCK), height.div_ceil(BLOCK));
    let needed = across as usize * down as usize * block_bytes;
    if data.len() < needed {
        return Err(format!(
            "BLP2 DXT image has {} bytes, {needed} needed",
            data.len()
        ));
    }
    let mut image = RgbaImage::new(width, height);
    for (index, block) in data[..needed].chunks_exact(block_bytes).enumerate() {
        let (column, row) = (index as u32 % across, index as u32 / across);
        let pixels = match alpha {
            Alpha::Dxt1 => colours(block, true),
            Alpha::Explicit => {
                let mut pixels = colours(&block[8..], false);
                let bits = u64::from_le_bytes(block[..8].try_into().unwrap_or_default());
                for (k, pixel) in pixels.iter_mut().enumerate() {
                    pixel[3] = ((bits >> (4 * k)) & 0xf) as u8 * 17;
                }
                pixels
            }
            Alpha::Interpolated => {
                let mut pixels = colours(&block[8..], false);
                let values = alpha_values(block[0], block[1]);
                let mut bits = [0; 8];
                bits[..6].copy_from_slice(&block[2..8]);
                let bits = u64::from_le_bytes(bits);
                for (k, pixel) in pixels.iter_mut().enumerate() {
                    pixel[3] = values[((bits >> (3 * k)) & 7) as usize];
                }
                pixels
            }
        };
        for (k, pixel) in pixels.into_iter().enumerate() {
            let x = column * BLOCK + k as u32 % BLOCK;
            let y = row * BLOCK + k as u32 / BLOCK;
            if x < width && y < height {
                image.put_pixel(x, y, Rgba(pixel));
            }
        }
    }
    Ok(image)
}

/// A colour block's 16 pixels, row by row, opaque but for DXT1's transparent index.
fn colours(block: &[u8], dxt1: bool) -> [[u8; 4]; 16] {
    let first = u16::from_le_bytes([block[0], block[1]]);
    let second = u16::from_le_bytes([block[2], block[3]]);
    let (a, b) = (rgb(first), rgb(second));
    let mix = |weight_a: u16, weight_b: u16| -> [u8; 4] {
        let total = weight_a + weight_b;
        let channel =
            |i: usize| ((u16::from(a[i]) * weight_a + u16::from(b[i]) * weight_b) / total) as u8;
        [channel(0), channel(1), channel(2), 255]
    };
    let palette = if dxt1 && first <= second {
        [a, b, mix(1, 1), [0, 0, 0, 0]]
    } else {
        [a, b, mix(2, 1), mix(1, 2)]
    };
    let bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    std::array::from_fn(|k| palette[((bits >> (2 * k)) & 3) as usize])
}

/// RGB 5:6:5 widened to 8 bits a channel.
fn rgb(colour: u16) -> [u8; 4] {
    let (r, g, b) = ((colour >> 11) & 31, (colour >> 5) & 63, colour & 31);
    [
        ((r << 3) | (r >> 2)) as u8,
        ((g << 2) | (g >> 4)) as u8,
        ((b << 3) | (b >> 2)) as u8,
        255,
    ]
}

/// DXT5's eight alpha values from a block's two end values.
fn alpha_values(first: u8, second: u8) -> [u8; 8] {
    let (a, b) = (u16::from(first), u16::from(second));
    let mut values = [first, second, 0, 0, 0, 0, 0, 0];
    if first > second {
        for (i, value) in values.iter_mut().enumerate().skip(2) {
            let i = i as u16;
            *value = (((8 - i) * a + (i - 1) * b) / 7) as u8;
        }
    } else {
        for (i, value) in values.iter_mut().enumerate().take(6).skip(2) {
            let i = i as u16;
            *value = (((6 - i) * a + (i - 1) * b) / 5) as u8;
        }
        values[7] = 255;
    }
    values
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    /// A BLP2 file around one mipmap's bytes.
    fn blp(compression: u8, alpha_type: u8, width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"BLP2");
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&[compression, 8, alpha_type, 0]);
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        let mut offsets = [0u32; 16];
        let mut sizes = [0u32; 16];
        offsets[0] = HEADER as u32;
        sizes[0] = pixels.len() as u32;
        for offset in offsets {
            data.extend_from_slice(&offset.to_le_bytes());
        }
        for size in sizes {
            data.extend_from_slice(&size.to_le_bytes());
        }
        data.resize(HEADER, 0);
        data.extend_from_slice(pixels);
        data
    }

    #[test]
    fn dxt5_blocks_give_colours_and_alpha() -> TestResult {
        let mut block = Vec::new();
        // Alpha from 255 to 0: index 0 is 255, 1 is 0, 2 is 218 (six sevenths of 255).
        block.extend_from_slice(&[255, 0]);
        // Pixel 0 index 0, pixel 1 index 1, pixel 2 index 2, the rest 0.
        let alpha_bits: u64 = 1 << 3 | 2 << 6;
        block.extend_from_slice(&alpha_bits.to_le_bytes()[..6]);
        // Red and blue, pixel 0 red, 1 blue, 2 two thirds red, 3 one third red.
        block.extend_from_slice(&0xf800u16.to_le_bytes());
        block.extend_from_slice(&0x001fu16.to_le_bytes());
        let colour_bits: u32 = 1 << 2 | 2 << 4 | 3 << 6;
        block.extend_from_slice(&colour_bits.to_le_bytes());
        let image = decode(&blp(2, 7, 4, 4, &block))?;
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 0, 255, 0]);
        assert_eq!(image.get_pixel(2, 0).0, [170, 0, 85, 218]);
        assert_eq!(image.get_pixel(3, 0).0, [85, 0, 170, 255]);
        assert_eq!(image.get_pixel(3, 3).0, [255, 0, 0, 255]);
        Ok(())
    }

    #[test]
    fn blocks_are_laid_row_by_row_and_cut_to_the_size() -> TestResult {
        // Three blocks across one row of a 10 × 2 image: black, white, green, all opaque.
        let mut pixels = Vec::new();
        for colour in [0x0000u16, 0xffff, 0x07e0] {
            pixels.extend_from_slice(&[255, 255, 0, 0, 0, 0, 0, 0]);
            pixels.extend_from_slice(&colour.to_le_bytes());
            pixels.extend_from_slice(&colour.to_le_bytes());
            pixels.extend_from_slice(&[0; 4]);
        }
        let image = decode(&blp(2, 7, 10, 2, &pixels))?;
        assert_eq!(image.dimensions(), (10, 2));
        assert_eq!(image.get_pixel(3, 1).0, [0, 0, 0, 255]);
        assert_eq!(image.get_pixel(4, 0).0, [255, 255, 255, 255]);
        assert_eq!(image.get_pixel(9, 1).0, [0, 255, 0, 255]);
        Ok(())
    }

    #[test]
    fn dxt1_and_plain_images_are_read() -> TestResult {
        // DXT1 with the first colour not above the second: index 3 is transparent.
        let mut block = Vec::new();
        block.extend_from_slice(&0x0000u16.to_le_bytes());
        block.extend_from_slice(&0xffffu16.to_le_bytes());
        block.extend_from_slice(&(2u32 | 3 << 2).to_le_bytes());
        let image = decode(&blp(2, 0, 4, 4, &block))?;
        assert_eq!(image.get_pixel(0, 0).0, [127, 127, 127, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 0, 0, 0]);
        let image = decode(&blp(3, 8, 1, 1, &[10, 20, 30, 40]))?;
        assert_eq!(image.get_pixel(0, 0).0, [30, 20, 10, 40]);
        assert!(decode(b"BLP1").is_err());
        assert!(decode(&blp(1, 8, 1, 1, &[0])).is_err());
        Ok(())
    }
}
