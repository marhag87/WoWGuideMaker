//! A minimal layered Photoshop file (PSD) writer: RGB, 8 bits a channel, one pixel layer per
//! image with its own transparency, and the merged image every reader can show. Enough for
//! Photopea, Photoshop, GIMP and Krita to open the layers where they were placed
//! (`wgm stitch-maps`). And a reader of the merged image alone, for a file merged by hand and
//! saved again (`wgm web-data --continent`).
//!
//! Layout (Adobe's "Photoshop File Formats Specification"): the header, empty color mode data
//! and image resources, the layer and mask section (layer records bottom to top, each with its
//! Unicode name and locks, then each layer's channels), and the merged image. Channels are
//! PackBits-compressed row by row (compression 1), which shrinks the transparency and the empty
//! canvas to almost nothing.

use std::io::Result;
use std::io::Write;

use image::RgbImage;
use image::RgbaImage;

/// PSD's largest width or height.
pub const MAX_SIDE: u32 = 30_000;

/// One pixel layer: its image placed with its top left corner at (`left`, `top`) on the canvas.
pub struct Layer {
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub image: RgbaImage,
    pub visible: bool,
    /// Position locked: the move tool leaves the layer where it is; painting and masks still
    /// work.
    pub locked: bool,
}

/// Write a PSD of `composite`'s size with `layers` listed bottom to top. `composite` is the
/// merged image shown by readers that don't read layers (and by file browsers).
pub fn write(out: &mut impl Write, layers: &[Layer], composite: &RgbImage) -> Result<()> {
    let (width, height) = composite.dimensions();
    // Header.
    out.write_all(b"8BPS")?;
    out.write_all(&1u16.to_be_bytes())?;
    out.write_all(&[0; 6])?;
    out.write_all(&3u16.to_be_bytes())?;
    out.write_all(&height.to_be_bytes())?;
    out.write_all(&width.to_be_bytes())?;
    out.write_all(&8u16.to_be_bytes())?;
    out.write_all(&3u16.to_be_bytes())?; // RGB
    // Color mode data and image resources: none.
    out.write_all(&0u32.to_be_bytes())?;
    out.write_all(&0u32.to_be_bytes())?;
    // Layer and mask information.
    let mut info = Vec::new();
    info.extend_from_slice(
        &i16::try_from(layers.len())
            .unwrap_or(i16::MAX)
            .to_be_bytes(),
    );
    let channels: Vec<[Vec<u8>; 4]> = layers.iter().map(layer_channels).collect();
    for (layer, data) in layers.iter().zip(&channels) {
        layer_record(&mut info, layer, data);
    }
    for data in &channels {
        for channel in data {
            info.extend_from_slice(channel);
        }
    }
    if !info.len().is_multiple_of(2) {
        info.push(0);
    }
    let section = 4 + info.len() + 4;
    out.write_all(&u32::try_from(section).unwrap_or(u32::MAX).to_be_bytes())?;
    out.write_all(&u32::try_from(info.len()).unwrap_or(u32::MAX).to_be_bytes())?;
    out.write_all(&info)?;
    out.write_all(&0u32.to_be_bytes())?; // global layer mask: none
    // The merged image: compression, every row's byte count (red rows, green, blue), the rows.
    out.write_all(&1u16.to_be_bytes())?;
    let width = width as usize;
    let mut counts = Vec::new();
    let mut rows = Vec::new();
    for channel in 0..3 {
        let plane: Vec<u8> = composite.pixels().map(|pixel| pixel.0[channel]).collect();
        pack_plane(&plane, width, &mut counts, &mut rows);
    }
    out.write_all(&counts)?;
    out.write_all(&rows)?;
    Ok(())
}

/// A layer's channels as stored: transparency (-1), red, green, blue, each its compression
/// (PackBits), row byte counts and rows.
fn layer_channels(layer: &Layer) -> [Vec<u8>; 4] {
    let width = layer.image.width() as usize;
    [3, 0, 1, 2].map(|index| {
        let plane: Vec<u8> = layer.image.pixels().map(|pixel| pixel.0[index]).collect();
        let mut data = 1u16.to_be_bytes().to_vec();
        let mut rows = Vec::new();
        pack_plane(&plane, width, &mut data, &mut rows);
        data.extend_from_slice(&rows);
        data
    })
}

fn layer_record(out: &mut Vec<u8>, layer: &Layer, channels: &[Vec<u8>; 4]) {
    let (width, height) = layer.image.dimensions();
    let bottom = layer.top + i32::try_from(height).unwrap_or(i32::MAX);
    let right = layer.left + i32::try_from(width).unwrap_or(i32::MAX);
    for edge in [layer.top, layer.left, bottom, right] {
        out.extend_from_slice(&edge.to_be_bytes());
    }
    out.extend_from_slice(&4u16.to_be_bytes());
    for (id, data) in [-1i16, 0, 1, 2].iter().zip(channels) {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
    }
    out.extend_from_slice(b"8BIMnorm");
    out.push(255); // opacity
    out.push(0); // clipping: base
    out.push(if layer.visible { 0 } else { 2 }); // flags: bit 1 hides the layer
    out.push(0);
    let mut extra = Vec::new();
    extra.extend_from_slice(&0u32.to_be_bytes()); // layer mask: none
    extra.extend_from_slice(&0u32.to_be_bytes()); // blending ranges: none
    // The name as a Pascal string padded to four bytes, ASCII only; the full name follows as
    // Unicode ("luni"), which readers prefer.
    let ascii: Vec<u8> = layer
        .name
        .chars()
        .take(255)
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .collect();
    extra.push(u8::try_from(ascii.len()).unwrap_or(255));
    extra.extend_from_slice(&ascii);
    while !extra.len().is_multiple_of(4) {
        extra.push(0);
    }
    let units: Vec<u16> = layer.name.encode_utf16().collect();
    extra.extend_from_slice(b"8BIMluni");
    extra.extend_from_slice(
        &u32::try_from(4 + 2 * units.len())
            .unwrap_or(0)
            .to_be_bytes(),
    );
    extra.extend_from_slice(&u32::try_from(units.len()).unwrap_or(0).to_be_bytes());
    for unit in units {
        extra.extend_from_slice(&unit.to_be_bytes());
    }
    if layer.locked {
        // Protection flags ("lspf"): bit 2 locks the position.
        extra.extend_from_slice(b"8BIMlspf");
        extra.extend_from_slice(&4u32.to_be_bytes());
        extra.extend_from_slice(&4u32.to_be_bytes());
    }
    out.extend_from_slice(&u32::try_from(extra.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(&extra);
}

/// PackBits every row of a plane `width` wide: each row's byte count (u16) to `counts`, the
/// rows to `rows`.
fn pack_plane(plane: &[u8], width: usize, counts: &mut Vec<u8>, rows: &mut Vec<u8>) {
    if width == 0 {
        return;
    }
    for row in plane.chunks(width) {
        let start = rows.len();
        pack_bits(row, rows);
        let count = u16::try_from(rows.len() - start).unwrap_or(u16::MAX);
        counts.extend_from_slice(&count.to_be_bytes());
    }
}

/// PackBits: runs of three to 128 equal bytes as (1 - n, byte), everything else as literal
/// stretches of up to 128 bytes (n - 1, bytes). At most one byte in 128 longer than the row.
fn pack_bits(row: &[u8], out: &mut Vec<u8>) {
    let mut literal_start = 0;
    let mut i = 0;
    let flush = |out: &mut Vec<u8>, from: usize, to: usize| {
        for chunk in row[from..to].chunks(128) {
            out.push(u8::try_from(chunk.len() - 1).unwrap_or(127));
            out.extend_from_slice(chunk);
        }
    };
    while i < row.len() {
        let run = row[i..]
            .iter()
            .take(128)
            .take_while(|&&b| b == row[i])
            .count();
        if run >= 3 {
            flush(out, literal_start, i);
            out.push((1 - run as i16) as u8);
            out.push(row[i]);
            i += run;
            literal_start = i;
        } else {
            i += run;
        }
    }
    flush(out, literal_start, row.len());
}

/// Undo [`pack_bits`] onto the end of `out`.
fn unpack_bits(mut data: &[u8], out: &mut Vec<u8>) -> std::result::Result<(), String> {
    let short = || "a compressed row ends early".to_string();
    while let Some((&header, rest)) = data.split_first() {
        let header = header as i8;
        if header >= 0 {
            let count = header as usize + 1;
            out.extend_from_slice(rest.get(..count).ok_or_else(short)?);
            data = &rest[count..];
        } else if header > -128 {
            let count = (1 - i16::from(header)) as usize;
            out.extend(std::iter::repeat_n(*rest.first().ok_or_else(short)?, count));
            data = &rest[1..];
        } else {
            data = rest;
        }
    }
    Ok(())
}

/// Reads a file's bytes in order, big-endian as PSD stores them.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> std::result::Result<&'a [u8], String> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or("the file ends early")?;
        let slice = &self.data[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u16(&mut self) -> std::result::Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> std::result::Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// A section given by its length.
    fn skip_section(&mut self) -> std::result::Result<(), String> {
        let length = self.u32()? as usize;
        self.take(length).map(|_| ())
    }
}

/// The merged image of a PSD saved in 8-bit RGB (raw or PackBits), as RGBA; the layers aren't
/// read. A fourth channel is the transparency: Photopea and Photoshop save one when the canvas
/// has transparent parts. Without one the image is opaque.
pub fn read_merged(data: &[u8]) -> std::result::Result<RgbaImage, String> {
    let mut bytes = Bytes { data, at: 0 };
    if bytes.take(4)? != b"8BPS" {
        return Err("not a Photoshop file".into());
    }
    if bytes.u16()? != 1 {
        return Err("a large document (PSB): only PSD is read".into());
    }
    bytes.take(6)?;
    let channels = usize::from(bytes.u16()?);
    let height = bytes.u32()?;
    let width = bytes.u32()?;
    let depth = bytes.u16()?;
    let mode = bytes.u16()?;
    if depth != 8 || mode != 3 || channels < 3 {
        return Err(format!(
            "{channels} channels of {depth} bits in color mode {mode}: only 8-bit RGB is read"
        ));
    }
    // Color mode data, image resources, layers and masks.
    for _ in 0..3 {
        bytes.skip_section()?;
    }
    let (columns, rows) = (width as usize, height as usize);
    let kept = channels.min(4);
    let mut planes: Vec<Vec<u8>> = Vec::new();
    match bytes.u16()? {
        0 => {
            for _ in 0..kept {
                planes.push(bytes.take(columns * rows)?.to_vec());
            }
        }
        1 => {
            let counts = (0..channels * rows)
                .map(|_| bytes.u16().map(usize::from))
                .collect::<std::result::Result<Vec<usize>, String>>()?;
            for channel in 0..kept {
                let mut plane = Vec::with_capacity(columns * rows);
                for row in 0..rows {
                    unpack_bits(bytes.take(counts[channel * rows + row])?, &mut plane)?;
                    if plane.len() != (row + 1) * columns {
                        return Err(format!(
                            "row {row} of channel {channel} isn't {columns} wide"
                        ));
                    }
                }
                planes.push(plane);
            }
        }
        other => {
            return Err(format!(
                "compression {other}: only raw and PackBits are read"
            ));
        }
    }
    let mut image = RgbaImage::new(width, height);
    for (index, pixel) in image.pixels_mut().enumerate() {
        pixel.0 = [
            planes[0][index],
            planes[1][index],
            planes[2][index],
            planes.get(3).map_or(255, |alpha| alpha[index]),
        ];
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use image::Rgb;
    use image::Rgba;
    use testresult::TestResult;

    use super::*;

    struct Reader<'a> {
        data: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn bytes(&mut self, count: usize) -> &[u8] {
            let slice = &self.data[self.at..self.at + count];
            self.at += count;
            slice
        }
        fn u16(&mut self) -> u16 {
            let b = self.bytes(2);
            u16::from_be_bytes([b[0], b[1]])
        }
        fn u32(&mut self) -> u32 {
            let b = self.bytes(4);
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
        fn i32(&mut self) -> i32 {
            self.u32() as i32
        }
        /// A channel's rows (row counts, then rows) unpacked.
        fn rows(&mut self, counts: &[usize]) -> Vec<u8> {
            let mut plane = Vec::new();
            for &count in counts {
                let row = self.bytes(count).to_vec();
                unpack_bits(&row, &mut plane).expect("a whole row");
            }
            plane
        }
    }

    #[test]
    fn pack_bits_round_trips() {
        let mut rows: Vec<Vec<u8>> = vec![
            vec![],
            vec![7],
            vec![1, 2],
            vec![5; 300],
            (0..=255).collect(),
            vec![1, 1, 2, 2, 2, 3, 4, 4, 4, 4, 9],
        ];
        rows.push((0..1000u32).map(|i| (i * 7 % 13 / 4) as u8).collect());
        for row in rows {
            let mut packed = Vec::new();
            pack_bits(&row, &mut packed);
            assert!(packed.len() <= row.len() + row.len().div_ceil(128));
            let mut unpacked = Vec::new();
            unpack_bits(&packed, &mut unpacked).expect("a whole row");
            assert_eq!(unpacked, row);
        }
    }

    #[test]
    fn layers_are_placed_and_named() -> TestResult {
        let mut first = RgbaImage::new(3, 2);
        for (x, y, pixel) in first.enumerate_pixels_mut() {
            *pixel = Rgba([x as u8 * 50, y as u8 * 90, 7, 255]);
        }
        let second = RgbaImage::from_pixel(2, 4, Rgba([200, 100, 0, 128]));
        let layers = [
            Layer {
                name: "Durotar".into(),
                left: 1,
                top: 0,
                image: first.clone(),
                visible: true,
                locked: true,
            },
            Layer {
                name: "Shen'dralas — ü".into(),
                left: 4,
                top: 1,
                image: second,
                visible: false,
                locked: false,
            },
        ];
        let composite = RgbImage::from_pixel(6, 5, Rgb([9, 8, 7]));
        let mut file = Vec::new();
        write(&mut file, &layers, &composite)?;

        let mut reader = Reader { data: &file, at: 0 };
        assert_eq!(reader.bytes(4), b"8BPS");
        assert_eq!(reader.u16(), 1);
        reader.bytes(6);
        assert_eq!(reader.u16(), 3);
        assert_eq!((reader.u32(), reader.u32()), (5, 6));
        assert_eq!((reader.u16(), reader.u16()), (8, 3));
        assert_eq!((reader.u32(), reader.u32()), (0, 0));
        let section = reader.u32() as usize;
        let section_start = reader.at;
        let info = reader.u32() as usize;
        assert!(info.is_multiple_of(2));
        let info_start = reader.at;
        assert_eq!(reader.u16(), 2);
        let mut records = Vec::new();
        for _ in 0..2 {
            let rect = [reader.i32(), reader.i32(), reader.i32(), reader.i32()];
            assert_eq!(reader.u16(), 4);
            let channels: Vec<(i16, u32)> = (0..4)
                .map(|_| (reader.u16() as i16, reader.u32()))
                .collect();
            assert_eq!(reader.bytes(8), b"8BIMnorm");
            let fields = reader.bytes(4).to_vec();
            assert_eq!((fields[0], fields[1]), (255, 0)); // opacity, clipping
            let flags = fields[2];
            let extra = reader.u32() as usize;
            let extra_end = reader.at + extra;
            assert_eq!((reader.u32(), reader.u32()), (0, 0));
            let length = reader.bytes(1)[0] as usize;
            let ascii = String::from_utf8(reader.bytes(length).to_vec())?;
            while !(reader.at - (extra_end - extra)).is_multiple_of(4) {
                reader.bytes(1);
            }
            // Additional layer information: the Unicode name, and the locks if any.
            let mut units = Vec::new();
            let mut locks = None;
            while reader.at < extra_end {
                assert_eq!(reader.bytes(4), b"8BIM");
                let key = reader.bytes(4).to_vec();
                let length = reader.u32() as usize;
                let end = reader.at + length;
                match key.as_slice() {
                    b"luni" => units = (0..reader.u32()).map(|_| reader.u16()).collect(),
                    b"lspf" => locks = Some(reader.u32()),
                    _ => unreachable!(),
                }
                assert_eq!(reader.at, end);
            }
            assert_eq!(reader.at, extra_end);
            let name = String::from_utf16(&units)?;
            records.push((rect, channels, flags, ascii, name, locks));
        }
        assert_eq!(records[0].0, [0, 1, 2, 4]);
        assert_eq!(records[1].0, [1, 4, 5, 6]);
        assert_eq!((records[0].2, records[1].2), (0, 2));
        assert_eq!(records[0].3, "Durotar");
        assert_eq!(records[1].3, "Shen'dralas ? ?");
        assert_eq!(records[1].4, "Shen'dralas — ü");
        assert_eq!((records[0].5, records[1].5), (Some(4), None));
        // The first layer's channels: transparency, red, green, blue.
        let ids: Vec<i16> = records[0].1.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [-1, 0, 1, 2]);
        for (index, (_, length)) in records[0].1.iter().enumerate() {
            let start = reader.at;
            assert_eq!(reader.u16(), 1);
            let counts: Vec<usize> = (0..2).map(|_| reader.u16() as usize).collect();
            let plane = reader.rows(&counts);
            assert_eq!(reader.at - start, *length as usize);
            let source = [3, 0, 1, 2][index];
            let expected: Vec<u8> = first.pixels().map(|pixel| pixel.0[source]).collect();
            assert_eq!(plane, expected);
        }
        for (_, length) in &records[1].1 {
            reader.bytes(*length as usize);
        }
        assert!(reader.at - info_start <= info && info - (reader.at - info_start) < 2);
        reader.at = info_start + info;
        assert_eq!(reader.u32(), 0);
        assert_eq!(reader.at - section_start, section);
        // The merged image.
        assert_eq!(reader.u16(), 1);
        let counts: Vec<usize> = (0..15).map(|_| reader.u16() as usize).collect();
        let planes = reader.rows(&counts);
        assert_eq!(planes.len(), 90);
        assert!(planes[..30].iter().all(|&b| b == 9));
        assert!(planes[60..].iter().all(|&b| b == 7));
        assert_eq!(reader.at, file.len());
        // Read back, the merged image is the composite, opaque.
        let merged = read_merged(&file)?;
        assert_eq!(merged.dimensions(), (6, 5));
        assert!(merged.pixels().all(|pixel| pixel.0 == [9, 8, 7, 255]));
        Ok(())
    }

    #[test]
    fn a_merged_image_with_transparency_is_read() -> TestResult {
        // As Photopea saves one: four channels, the fourth the transparency, here raw.
        let mut file = b"8BPS".to_vec();
        file.extend_from_slice(&1u16.to_be_bytes());
        file.extend_from_slice(&[0; 6]);
        file.extend_from_slice(&4u16.to_be_bytes());
        file.extend_from_slice(&1u32.to_be_bytes()); // height
        file.extend_from_slice(&2u32.to_be_bytes()); // width
        file.extend_from_slice(&8u16.to_be_bytes());
        file.extend_from_slice(&3u16.to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes());
        file.extend_from_slice(&6u32.to_be_bytes());
        file.extend_from_slice(b"skip!!");
        file.extend_from_slice(&0u32.to_be_bytes());
        file.extend_from_slice(&0u16.to_be_bytes());
        file.extend_from_slice(&[10, 11, 20, 21, 30, 31, 255, 0]);
        let merged = read_merged(&file)?;
        assert_eq!(merged.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(merged.get_pixel(1, 0).0, [11, 21, 31, 0]);
        // Cut short, it says so.
        assert!(read_merged(&file[..file.len() - 1]).is_err());
        assert!(read_merged(b"GIF89a").is_err());
        Ok(())
    }
}
