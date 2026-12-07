//! Reading tiles' walk grids from the client, and keeping them on disk (the grid cache) so
//! that building them, the slow part of reading a tile, is done once per change of the grid
//! code, the walk rules or the client's build.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use terrain::adt::Tile;
use terrain::borders::Borders;
use terrain::casc::Storage;
use terrain::coords::TileId;
use terrain::doors::Wall;
use terrain::grid::TileGrid;
use terrain::grid::WalkRules;
use terrain::models;
use terrain::models::Mesh;
use terrain::objects;
use terrain::objects::ModelFile;
use terrain::objects::ModelKind;
use terrain::wdt::Wdt;

use crate::terrain::ClientArgs;

/// The code a tile's walk grid comes from: a change to any of it (even a comment) starts a
/// new set of stored grids. Reading the client (`casc`) isn't here: it gives the same bytes
/// or fails.
const GRID_SOURCES: [&str; 10] = [
    include_str!("tile_loader.rs"),
    include_str!("../../terrain/src/adt.rs"),
    include_str!("../../terrain/src/bytes.rs"),
    include_str!("../../terrain/src/chunks.rs"),
    include_str!("../../terrain/src/coords.rs"),
    include_str!("../../terrain/src/grid.rs"),
    include_str!("../../terrain/src/models.rs"),
    include_str!("../../terrain/src/objects.rs"),
    include_str!("../../terrain/src/voxel.rs"),
    include_str!("../../terrain/src/wdt.rs"),
];

/// A tile's walk grid, read from the client; `None` (with a warning) when it can't be.
/// Reads tiles and the collision meshes of their models, caching each model file, and with
/// [`Loader::cached`] keeps the grids on disk.
pub(crate) struct Loader<'a> {
    storage: &'a Storage,
    wdt: &'a Wdt,
    /// Leave the models out: terrain and water only.
    terrain_only: bool,
    rules: WalkRules,
    /// Model-space meshes by file; lookups only.
    meshes: HashMap<(ModelKind, ModelFile), Mesh>,
    /// Where grids are kept: this set's folder in the grid cache.
    cache: Option<PathBuf>,
    /// Locked doors to wall off in every grid handed out ([`Loader::walled`]).
    walls: Vec<Wall>,
    /// Land borders to shut in every grid handed out ([`Loader::bordered`]).
    borders: Option<Borders>,
}

impl<'a> Loader<'a> {
    pub(crate) fn new(
        storage: &'a Storage,
        wdt: &'a Wdt,
        terrain_only: bool,
        rules: WalkRules,
    ) -> Self {
        Self {
            storage,
            wdt,
            terrain_only,
            rules,
            meshes: HashMap::new(),
            cache: None,
            walls: Vec::new(),
            borders: None,
        }
    }

    /// Walls off these locked doors ([`terrain::doors`]) in the grids it hands out; the grids
    /// it keeps on disk are the client's own, without them.
    pub(crate) fn walled(mut self, walls: Vec<Wall>) -> Self {
        self.walls = walls;
        self
    }

    /// Shuts these land borders ([`terrain::borders`]) in the grids it hands out, as
    /// [`Loader::walled`] does the doors.
    pub(crate) fn bordered(mut self, borders: Option<Borders>) -> Self {
        self.borders = borders;
        self
    }

    /// Keeps grids in `client`'s grid cache (unless `--no-grid-cache`): read back when
    /// there, written when built. Each set of grids is a folder `<map>-<key>`, the key a hash
    /// of the client's build, the walk rules, terrain-only or not, and [`GRID_SOURCES`]; a
    /// new set removes the map's older ones.
    pub(crate) fn cached(mut self, client: &ClientArgs) -> Self {
        let Some(root) = client.grid_cache() else {
            return self;
        };
        match self.cache_set(&root, &client.map_label()) {
            Ok(dir) => self.cache = Some(dir),
            Err(error) => tracing::warn!("no grid cache in {}: {error}", root.display()),
        }
        self
    }

    fn cache_set(&self, root: &Path, map: &str) -> Result<PathBuf, Box<dyn Error>> {
        let rules = format!("{:?}", self.rules);
        let terrain_only = [u8::from(self.terrain_only)];
        let mut parts: Vec<&[u8]> = vec![
            &self.storage.build.build_key,
            map.as_bytes(),
            rules.as_bytes(),
            &terrain_only,
        ];
        parts.extend(GRID_SOURCES.iter().map(|source| source.as_bytes()));
        let name = format!("{map}-{:016x}", fnv(&parts));
        let dir = root.join(&name);
        if !dir.is_dir() {
            fs::create_dir_all(&dir)?;
            // The map's older sets were built by other code, rules or builds.
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                let other = entry.file_name().to_string_lossy().into_owned();
                let stale = other
                    .strip_prefix(map)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|key| key.len() == 16 && u64::from_str_radix(key, 16).is_ok());
                if stale && other != name && entry.path().is_dir() {
                    fs::remove_dir_all(entry.path())?;
                    eprintln!("removed the older walk grids {}", entry.path().display());
                }
            }
        }
        Ok(dir)
    }

    /// A tile's walk grid, read from the client, with the locked doors walled off and the
    /// closed borders shut; `None` (with a warning) when it can't be.
    pub(crate) fn grid(&mut self, id: TileId) -> Option<TileGrid> {
        let mut grid = self.client_grid(id)?;
        for wall in &self.walls {
            wall.shut(&mut grid);
        }
        if let Some(borders) = &self.borders {
            borders.shut(&mut grid);
        }
        Some(grid)
    }

    /// A tile's walk grid as the client has it: from the grid cache, else built and kept.
    fn client_grid(&mut self, id: TileId) -> Option<TileGrid> {
        let stored = self
            .cache
            .as_ref()
            .map(|dir| dir.join(format!("{}_{}.grid", id.x, id.y)));
        if let Some(path) = &stored
            && let Ok(data) = fs::read(path)
        {
            match TileGrid::decode(&data) {
                Ok(grid) if grid.id == id => return Some(grid),
                Ok(_) => tracing::warn!("{}: another tile's grid", path.display()),
                Err(error) => tracing::warn!("{}: {error}", path.display()),
            }
        }
        let grid = self.build(id)?;
        if let Some(path) = &stored {
            // Written aside and moved into place, so a reader never sees half of it.
            let aside = path.with_extension(format!("{}.part", std::process::id()));
            let kept = fs::write(&aside, grid.encode()).and_then(|()| fs::rename(&aside, path));
            if let Err(error) = kept {
                tracing::warn!("{}: {error}", path.display());
                let _ = fs::remove_file(&aside);
            }
        }
        Some(grid)
    }

    /// A tile's walk grid built from the client's files.
    fn build(&mut self, id: TileId) -> Option<TileGrid> {
        let entry = self.wdt.tile(id)?;
        let tile = match self
            .storage
            .read_file(entry.root)
            .and_then(|data| Tile::parse(id, &data))
        {
            Ok(tile) => tile,
            Err(error) => {
                tracing::warn!("tile {id}: {error}");
                return None;
            }
        };
        if self.terrain_only {
            return Some(TileGrid::from_tile(&tile));
        }
        let placements = match self
            .storage
            .read_file(entry.obj0)
            .and_then(|data| objects::parse(&data))
        {
            Ok(placements) => placements,
            Err(error) => {
                tracing::warn!("tile {id} models: {error}");
                Vec::new()
            }
        };
        let mut seen = BTreeSet::new();
        let mut meshes = Vec::new();
        for placement in &placements {
            if !seen.insert(placement.unique_id) {
                continue;
            }
            let mesh = self.mesh(placement.kind, &placement.file);
            if !mesh.is_empty() {
                meshes.push(placement.place(mesh));
            }
        }
        Some(TileGrid::build(&tile, &meshes, &self.rules))
    }

    fn mesh(&mut self, kind: ModelKind, file: &ModelFile) -> &Mesh {
        let key = (kind, file.clone());
        if !self.meshes.contains_key(&key) {
            let mesh = self.read_mesh(kind, file).unwrap_or_else(|error| {
                tracing::warn!("model {file:?}: {error}");
                Mesh::default()
            });
            self.meshes.insert(key.clone(), mesh);
        }
        &self.meshes[&key]
    }

    fn read_mesh(&self, kind: ModelKind, file: &ModelFile) -> Result<Mesh, Box<dyn Error>> {
        let id = match file {
            ModelFile::Id(id) => *id,
            ModelFile::Path(path) => {
                // Placements may name the old .mdx; the file is the .m2.
                let path = path.replace(".mdx", ".m2").replace(".MDX", ".m2");
                self.storage
                    .file_id(&path)
                    .ok_or_else(|| format!("no file {path}"))?
            }
        };
        let data = self.storage.read_file(id)?;
        Ok(match kind {
            ModelKind::M2 => models::m2_collision(&data)?,
            ModelKind::Wmo => {
                let mut mesh = Mesh::default();
                for group in models::wmo_groups(&data)? {
                    let (part, _flags) =
                        models::wmo_group_collision(&self.storage.read_file(group)?)?;
                    mesh.extend(&part);
                }
                mesh
            }
        })
    }
}

/// FNV-1a over the parts, each followed by a separator: the same everywhere, unlike
/// `std`'s hashers.
fn fnv(parts: &[&[u8]]) -> u64 {
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.iter().chain(&[0xff]) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    }
    hash
}
