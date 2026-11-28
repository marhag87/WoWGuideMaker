//! Model placements on a tile, from its `_obj0` file: M2 models (`MDDF`: rocks, trees,
//! fences, docks) and WMOs (`MODF`: buildings, caves, bridges, large rock formations).
//!
//! Each placement names its model by FileDataID (flag `0x40` for M2s, `0x8` for WMOs, 8.1 and
//! later) or by an index into the tile's file name list (`MMID`/`MMDX`, `MWID`/`MWMO`).
//! Positions are in placement space: `(y', z, x')` with `x' = 17066⅔ − world x` and
//! `y' = 17066⅔ − world y`, i.e. measured from the map's north-west corner.

use crate::Result;
use crate::bytes::Reader;
use crate::chunks::chunks;
use crate::coords::TILE_SIZE;
use crate::format_error;

const WHAT: &str = "ADT objects";
const M2_FILE_ID: u16 = 0x40;
const WMO_FILE_ID: u16 = 0x8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModelKind {
    M2,
    Wmo,
}

/// Which model file a placement uses.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModelFile {
    Id(u32),
    Path(String),
}

/// One model placed on a tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub kind: ModelKind,
    pub file: ModelFile,
    /// Shared by every tile the model overlaps, so a model is placed once.
    pub unique_id: u32,
    /// Placement-space position, as stored.
    pub position: [f32; 3],
    /// Rotation in degrees, as stored.
    pub rotation: [f32; 3],
    pub scale: f32,
    pub flags: u16,
    /// WMOs: the bounding box in placement space (min, max).
    pub extents: Option<[f32; 6]>,
    /// WMOs: which of its doodad sets is shown.
    pub doodad_set: u16,
}

impl Placement {
    /// World position `(x, y, z)`: x north, y west, z up.
    pub fn world(&self) -> [f32; 3] {
        let half = 32.0 * TILE_SIZE;
        [
            half - self.position[2],
            half - self.position[0],
            self.position[1],
        ]
    }
}

/// Parses a tile's `_obj0` file.
pub fn parse(data: &[u8]) -> Result<Vec<Placement>> {
    let mut m2_names = Vec::new();
    let mut m2_offsets = Vec::new();
    let mut wmo_names = Vec::new();
    let mut wmo_offsets = Vec::new();
    let mut m2s = None;
    let mut wmos = None;
    for chunk in chunks(data, WHAT)? {
        match &chunk.tag {
            b"MMDX" => m2_names = chunk.body.to_vec(),
            b"MMID" => m2_offsets = u32s(chunk.body)?,
            b"MWMO" => wmo_names = chunk.body.to_vec(),
            b"MWID" => wmo_offsets = u32s(chunk.body)?,
            b"MDDF" => m2s = Some(chunk.body.to_vec()),
            b"MODF" => wmos = Some(chunk.body.to_vec()),
            _ => {}
        }
    }
    let name = |names: &[u8], offsets: &[u32], index: u32| -> Result<String> {
        let offset = *offsets
            .get(index as usize)
            .ok_or_else(|| format_error(WHAT, format!("no model name {index}")))?
            as usize;
        let rest = names
            .get(offset..)
            .ok_or_else(|| format_error(WHAT, "model name offset out of range"))?;
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(rest.len());
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    };
    let mut out = Vec::new();
    if let Some(body) = m2s {
        let mut reader = Reader::new(&body, WHAT);
        while reader.remaining() >= 36 {
            let name_id = reader.u32_le()?;
            let unique_id = reader.u32_le()?;
            let position = vec3(&mut reader)?;
            let rotation = vec3(&mut reader)?;
            let scale = f32::from(reader.u16_le()?) / 1024.0;
            let flags = reader.u16_le()?;
            let file = if flags & M2_FILE_ID != 0 {
                ModelFile::Id(name_id)
            } else {
                ModelFile::Path(name(&m2_names, &m2_offsets, name_id)?)
            };
            out.push(Placement {
                kind: ModelKind::M2,
                file,
                unique_id,
                position,
                rotation,
                scale,
                flags,
                extents: None,
                doodad_set: 0,
            });
        }
    }
    if let Some(body) = wmos {
        let mut reader = Reader::new(&body, WHAT);
        while reader.remaining() >= 64 {
            let name_id = reader.u32_le()?;
            let unique_id = reader.u32_le()?;
            let position = vec3(&mut reader)?;
            let rotation = vec3(&mut reader)?;
            let low = vec3(&mut reader)?;
            let high = vec3(&mut reader)?;
            let flags = reader.u16_le()?;
            let doodad_set = reader.u16_le()?;
            let _name_set = reader.u16_le()?;
            let scale = reader.u16_le()?;
            let file = if flags & WMO_FILE_ID != 0 {
                ModelFile::Id(name_id)
            } else {
                ModelFile::Path(name(&wmo_names, &wmo_offsets, name_id)?)
            };
            out.push(Placement {
                kind: ModelKind::Wmo,
                file,
                unique_id,
                position,
                rotation,
                // Older files leave the scale 0, meaning 1.
                scale: if scale == 0 {
                    1.0
                } else {
                    f32::from(scale) / 1024.0
                },
                flags,
                extents: Some([low[0], low[1], low[2], high[0], high[1], high[2]]),
                doodad_set,
            });
        }
    }
    Ok(out)
}

fn vec3(reader: &mut Reader) -> Result<[f32; 3]> {
    Ok([reader.f32_le()?, reader.f32_le()?, reader.f32_le()?])
}

fn u32s(body: &[u8]) -> Result<Vec<u32>> {
    let mut reader = Reader::new(body, WHAT);
    let mut out = Vec::with_capacity(body.len() / 4);
    while reader.remaining() >= 4 {
        out.push(reader.u32_le()?);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::ModelFile;
    use super::ModelKind;
    use super::parse;
    use crate::chunks::tests::chunk;
    use crate::coords::TILE_SIZE;

    /// An `_obj0` with one M2 by FileDataID, one M2 by name and one WMO by FileDataID.
    pub(crate) fn obj_file() -> Vec<u8> {
        let mut m2s = Vec::new();
        for (name_id, flags) in [(5000u32, 0x40u16), (0, 0)] {
            m2s.extend(name_id.to_le_bytes());
            m2s.extend(7u32.to_le_bytes());
            for value in [100.0f32, 20.0, 300.0, 0.0, 90.0, 0.0] {
                m2s.extend(value.to_le_bytes());
            }
            m2s.extend(2048u16.to_le_bytes());
            m2s.extend(flags.to_le_bytes());
        }
        let mut wmos = Vec::new();
        wmos.extend(6000u32.to_le_bytes());
        wmos.extend(8u32.to_le_bytes());
        for value in [
            1.0f32, 2.0, 3.0, 0.0, 0.0, 0.0, -1.0, -1.0, -1.0, 5.0, 5.0, 5.0,
        ] {
            wmos.extend(value.to_le_bytes());
        }
        wmos.extend([8, 0, 1, 0, 0, 0, 0, 0]);
        [
            chunk(b"MVER", &18u32.to_le_bytes()),
            chunk(b"MMDX", b"world\\rock.m2\0"),
            chunk(b"MMID", &0u32.to_le_bytes()),
            chunk(b"MDDF", &m2s),
            chunk(b"MODF", &wmos),
        ]
        .concat()
    }

    #[test]
    fn reads_m2_and_wmo_placements() -> TestResult {
        let placements = parse(&obj_file())?;
        assert_eq!(placements.len(), 3);
        assert_eq!(placements[0].file, ModelFile::Id(5000));
        assert_eq!(placements[0].scale, 2.0);
        assert_eq!(
            placements[1].file,
            ModelFile::Path("world\\rock.m2".to_owned())
        );
        let wmo = &placements[2];
        assert_eq!(wmo.kind, ModelKind::Wmo);
        assert_eq!(wmo.file, ModelFile::Id(6000));
        assert_eq!(wmo.scale, 1.0);
        assert_eq!(wmo.doodad_set, 1);
        let world = placements[0].world();
        assert_eq!(
            world,
            [32.0 * TILE_SIZE - 300.0, 32.0 * TILE_SIZE - 100.0, 20.0]
        );
        Ok(())
    }
}
