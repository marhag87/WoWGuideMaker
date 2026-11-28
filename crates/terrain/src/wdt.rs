//! WDT: a continent's tile list.
//!
//! `MAIN` has 64 × 64 entries (row by row) whose flag bit 0 says the tile exists. `MAID`
//! (8.1 and later) gives each tile's files by FileDataID: root ADT, `_obj0`, `_obj1`,
//! `_tex0`, `_lod`, map texture, map normal texture and minimap texture.

use crate::Result;
use crate::bytes::Reader;
use crate::chunks::chunks;
use crate::coords::TILES;
use crate::coords::TileId;
use crate::format_error;

const WHAT: &str = "WDT";

/// The continents' WDT FileDataIDs. The root manifest no longer names these files (8.2 and
/// later drop most names); FileDataIDs stay the same across clients.
pub fn known_wdt(map: &str) -> Option<u32> {
    match map.to_ascii_lowercase().as_str() {
        "azeroth" => Some(775_971),
        "kalimdor" => Some(782_779),
        // Forever's own continent (map 2991). The client doesn't list its folder name; found
        // with `wgm terrain maps`.
        "zephras" => Some(7_198_644),
        _ => None,
    }
}

/// One existing tile and its files (0 when the WDT doesn't say).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WdtTile {
    pub id: TileId,
    pub root: u32,
    pub obj0: u32,
    pub obj1: u32,
    pub tex0: u32,
    pub lod: u32,
    pub minimap: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wdt {
    /// `MPHD` flags.
    pub flags: u32,
    /// Existing tiles, row by row.
    pub tiles: Vec<WdtTile>,
}

impl Wdt {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut flags = 0;
        let mut exists: Option<Vec<bool>> = None;
        let mut files: Option<Vec<[u32; 8]>> = None;
        for chunk in chunks(data, WHAT)? {
            match &chunk.tag {
                b"MPHD" => flags = Reader::new(chunk.body, WHAT).u32_le()?,
                b"MAIN" => {
                    let mut reader = Reader::new(chunk.body, WHAT);
                    let mut found = Vec::with_capacity(TILES * TILES);
                    for _ in 0..TILES * TILES {
                        found.push(reader.u32_le()? & 1 != 0);
                        reader.skip(4)?;
                    }
                    exists = Some(found);
                }
                b"MAID" => {
                    let mut reader = Reader::new(chunk.body, WHAT);
                    let mut found = Vec::with_capacity(TILES * TILES);
                    for _ in 0..TILES * TILES {
                        let mut ids = [0; 8];
                        for id in &mut ids {
                            *id = reader.u32_le()?;
                        }
                        found.push(ids);
                    }
                    files = Some(found);
                }
                _ => {}
            }
        }
        let exists = exists.ok_or_else(|| format_error(WHAT, "no MAIN chunk"))?;
        let tiles = exists
            .iter()
            .enumerate()
            .filter(|(_, exists)| **exists)
            .map(|(index, _)| {
                let ids = files.as_ref().map(|files| files[index]).unwrap_or_default();
                WdtTile {
                    id: TileId {
                        x: (index % TILES) as u8,
                        y: (index / TILES) as u8,
                    },
                    root: ids[0],
                    obj0: ids[1],
                    obj1: ids[2],
                    tex0: ids[3],
                    lod: ids[4],
                    minimap: ids[7],
                }
            })
            .collect();
        Ok(Self { flags, tiles })
    }

    pub fn tile(&self, id: TileId) -> Option<&WdtTile> {
        self.tiles.iter().find(|tile| tile.id == id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use testresult::TestResult;

    use super::Wdt;
    use crate::chunks::tests::chunk;
    use crate::coords::TILES;
    use crate::coords::TileId;

    /// A WDT with the given tiles, each root ADT numbered `1000 + row * 64 + column`.
    pub(crate) fn wdt_file(tiles: &[TileId]) -> Vec<u8> {
        let index = |tile: &TileId| usize::from(tile.y) * TILES + usize::from(tile.x);
        let mut main = vec![0; TILES * TILES * 8];
        let mut maid = vec![0; TILES * TILES * 32];
        for tile in tiles {
            main[index(tile) * 8] = 1;
            let root = 1000 + index(tile) as u32;
            maid[index(tile) * 32..index(tile) * 32 + 4].copy_from_slice(&root.to_le_bytes());
        }
        [
            chunk(b"MVER", &18u32.to_le_bytes()),
            chunk(b"MPHD", &[0x80, 0, 0, 0, 0, 0, 0, 0]),
            chunk(b"MAIN", &main),
            chunk(b"MAID", &maid),
        ]
        .concat()
    }

    #[test]
    fn lists_existing_tiles_with_their_files() -> TestResult {
        let ratchet = TileId { x: 39, y: 33 };
        let wdt = Wdt::parse(&wdt_file(&[TileId { x: 1, y: 0 }, ratchet]))?;
        assert_eq!(wdt.flags, 0x80);
        assert_eq!(wdt.tiles.len(), 2);
        assert_eq!(wdt.tiles[0].id, TileId { x: 1, y: 0 });
        assert_eq!(
            wdt.tile(ratchet).map(|tile| tile.root),
            Some(1000 + 33 * 64 + 39)
        );
        assert!(wdt.tile(TileId { x: 0, y: 0 }).is_none());
        Ok(())
    }
}
