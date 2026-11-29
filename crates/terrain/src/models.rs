//! Collision geometry of placed models, and putting it in the world.
//!
//! - **M2** (chunked `MD21` wrapping `MD20`, or bare `MD20`): the header's collision triangles
//!   (`u16` indices at `0xD8`) and positions (`0xE0`), offsets from the `MD20` start. Only
//!   models with these collide; grass and small props have none.
//! - **WMO**: the root lists its groups' FileDataIDs (`GFID`, `MOHD` gives the count); each
//!   group file holds `MOGP` (a 0x44-byte header, then `MOPY` triangle flags, `MOVI` indices,
//!   `MOVT` vertices; newer groups, as all of this client's, have `MPY2` flags, a `u16` each,
//!   and may have `MOVX` indices, a `u32` each). A triangle collides when flagged collision
//!   (`0x08`), or rendered (`0x20`) and not detail (`0x04`), as TrinityCore's extractor reads
//!   it.
//!
//! Model space is `x`, `y`, `z` up. A placement scales it, rotates it by `Rz(b)·Ry(a)·Rx(c)`
//! for stored degrees `(a, b, c)`, and moves it to its position; in that frame `x` points
//! south and `y` east, from the map's north-west corner.

use crate::Result;
use crate::bytes::Reader;
use crate::chunks::chunks;
use crate::coords::TILE_SIZE;
use crate::format_error;
use crate::objects::Placement;

const WHAT_M2: &str = "M2";
const WHAT_WMO: &str = "WMO";
const MOGP_HEADER_LEN: usize = 0x44;
const MOPY_DETAIL: u8 = 0x04;
const MOPY_COLLISION: u8 = 0x08;
const MOPY_RENDER: u8 = 0x20;
/// WMO group flags.
pub const GROUP_EXTERIOR: u32 = 0x8;
pub const GROUP_INTERIOR: u32 = 0x2000;

/// Triangles in model space (or world space, after [`Placement::place`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Adds another mesh's triangles.
    pub fn extend(&mut self, other: &Mesh) {
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&other.vertices);
        self.triangles.extend(
            other
                .triangles
                .iter()
                .map(|[a, b, c]| [a + base, b + base, c + base]),
        );
    }

    /// The smallest box holding every vertex: `(low, high)`.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.vertices.first()?;
        Some(self.vertices.iter().fold((first, first), |(low, high), v| {
            (
                [low[0].min(v[0]), low[1].min(v[1]), low[2].min(v[2])],
                [high[0].max(v[0]), high[1].max(v[1]), high[2].max(v[2])],
            )
        }))
    }

    fn checked(self, what: &'static str) -> Result<Self> {
        let count = self.vertices.len() as u32;
        if self.triangles.iter().flatten().any(|index| *index >= count) {
            return Err(format_error(what, "collision index past the vertices"));
        }
        Ok(self)
    }
}

/// An M2's collision mesh (empty when it has none).
pub fn m2_collision(data: &[u8]) -> Result<Mesh> {
    let body = if data.starts_with(b"MD21") {
        let size = Reader::at(data, 4, WHAT_M2).u32_le()? as usize;
        data.get(8..8 + size)
            .ok_or_else(|| format_error(WHAT_M2, "MD21 chunk runs past the file"))?
    } else {
        data
    };
    if !body.starts_with(b"MD20") {
        return Err(format_error(WHAT_M2, "no MD20 header"));
    }
    let array = |offset: usize| -> Result<(usize, usize)> {
        let mut reader = Reader::at(body, offset, WHAT_M2);
        Ok((reader.u32_le()? as usize, reader.u32_le()? as usize))
    };
    let (index_count, index_at) = array(0xD8)?;
    let (vertex_count, vertex_at) = array(0xE0)?;
    let mut mesh = Mesh::default();
    let mut reader = Reader::at(body, vertex_at, WHAT_M2);
    for _ in 0..vertex_count {
        mesh.vertices
            .push([reader.f32_le()?, reader.f32_le()?, reader.f32_le()?]);
    }
    let mut reader = Reader::at(body, index_at, WHAT_M2);
    for _ in 0..index_count / 3 {
        mesh.triangles.push([
            u32::from(reader.u16_le()?),
            u32::from(reader.u16_le()?),
            u32::from(reader.u16_le()?),
        ]);
    }
    mesh.checked(WHAT_M2)
}

/// A WMO root: its groups' FileDataIDs.
pub fn wmo_groups(data: &[u8]) -> Result<Vec<u32>> {
    let mut count = None;
    let mut ids = Vec::new();
    for chunk in chunks(data, WHAT_WMO)? {
        match &chunk.tag {
            b"MOHD" => count = Some(Reader::at(chunk.body, 4, WHAT_WMO).u32_le()? as usize),
            b"GFID" => {
                let mut reader = Reader::new(chunk.body, WHAT_WMO);
                while reader.remaining() >= 4 {
                    ids.push(reader.u32_le()?);
                }
            }
            _ => {}
        }
    }
    let count = count.ok_or_else(|| format_error(WHAT_WMO, "no MOHD chunk"))?;
    // Lower levels of detail follow the first set of groups.
    ids.truncate(count);
    Ok(ids)
}

/// One WMO group's colliding triangles, and its flags (exterior, interior).
pub fn wmo_group_collision(data: &[u8]) -> Result<(Mesh, u32)> {
    let mogp = chunks(data, WHAT_WMO)?
        .into_iter()
        .find(|chunk| &chunk.tag == b"MOGP")
        .ok_or_else(|| format_error(WHAT_WMO, "no MOGP chunk"))?;
    let flags = Reader::at(mogp.body, 8, WHAT_WMO).u32_le()?;
    let sub = mogp
        .body
        .get(MOGP_HEADER_LEN..)
        .ok_or_else(|| format_error(WHAT_WMO, "MOGP shorter than its header"))?;
    // Triangle flags: `MOPY` (a byte of flags and a byte of material per triangle), or in
    // newer groups `MPY2` (a `u16` of each); indices `MOVI` (`u16`), or `MOVX` (`u32`).
    let mut materials: (&[u8], usize) = (&[], 2);
    let mut indices: (&[u8], usize) = (&[], 2);
    let mut vertices: &[u8] = &[];
    for chunk in chunks(sub, WHAT_WMO)? {
        match &chunk.tag {
            b"MOPY" => materials = (chunk.body, 2),
            b"MPY2" => materials = (chunk.body, 4),
            b"MOVI" => indices = (chunk.body, 2),
            b"MOVX" => indices = (chunk.body, 4),
            b"MOVT" => vertices = chunk.body,
            _ => {}
        }
    }
    let mut mesh = Mesh::default();
    let mut reader = Reader::new(vertices, WHAT_WMO);
    while reader.remaining() >= 12 {
        mesh.vertices
            .push([reader.f32_le()?, reader.f32_le()?, reader.f32_le()?]);
    }
    let (index_data, index_size) = indices;
    let mut reader = Reader::new(index_data, WHAT_WMO);
    let mut index = || -> Result<u32> {
        if index_size == 4 {
            reader.u32_le()
        } else {
            reader.u16_le().map(u32::from)
        }
    };
    for triangle in 0..index_data.len() / (3 * index_size) {
        let corners = [index()?, index()?, index()?];
        // The flags' low byte; a triangle without one collides.
        let (flag_data, stride) = materials;
        let flag = flag_data
            .get(triangle * stride)
            .copied()
            .unwrap_or(MOPY_COLLISION);
        let rendered = flag & MOPY_RENDER != 0 && flag & MOPY_DETAIL == 0;
        if flag & MOPY_COLLISION != 0 || rendered {
            mesh.triangles.push(corners);
        }
    }
    Ok((mesh.checked(WHAT_WMO)?, flags))
}

impl Placement {
    /// Puts a model-space mesh in the world: `(x, y, z)` with x north, y west.
    pub fn place(&self, mesh: &Mesh) -> Mesh {
        let [a, b, c] = self.rotation.map(f32::to_radians);
        let rotation = multiply(multiply(rotate_z(b), rotate_y(a)), rotate_x(c));
        let half = 32.0 * TILE_SIZE;
        let origin = [self.position[2], self.position[0], self.position[1]];
        let vertices = mesh
            .vertices
            .iter()
            .map(|vertex| {
                let scaled = vertex.map(|value| value * self.scale);
                let turned = apply(&rotation, scaled);
                let placed = [
                    turned[0] + origin[0],
                    turned[1] + origin[1],
                    turned[2] + origin[2],
                ];
                [half - placed[0], half - placed[1], placed[2]]
            })
            .collect();
        Mesh {
            vertices,
            triangles: mesh.triangles.clone(),
        }
    }
}

type Matrix = [[f32; 3]; 3];

fn rotate_x(angle: f32) -> Matrix {
    let (sin, cos) = angle.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]]
}

fn rotate_y(angle: f32) -> Matrix {
    let (sin, cos) = angle.sin_cos();
    [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]]
}

fn rotate_z(angle: f32) -> Matrix {
    let (sin, cos) = angle.sin_cos();
    [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]]
}

fn multiply(a: Matrix, b: Matrix) -> Matrix {
    let mut out = [[0.0; 3]; 3];
    for (row, out_row) in out.iter_mut().enumerate() {
        for (column, value) in out_row.iter_mut().enumerate() {
            *value = (0..3).map(|k| a[row][k] * b[k][column]).sum();
        }
    }
    out
}

fn apply(matrix: &Matrix, vector: [f32; 3]) -> [f32; 3] {
    matrix.map(|row| row[0] * vector[0] + row[1] * vector[1] + row[2] * vector[2])
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::Mesh;
    use super::m2_collision;
    use super::wmo_group_collision;
    use super::wmo_groups;
    use crate::chunks::tests::chunk;
    use crate::coords::TILE_SIZE;
    use crate::objects::ModelFile;
    use crate::objects::ModelKind;
    use crate::objects::Placement;

    /// A bare MD20 with one collision triangle.
    fn m2(wrap: bool) -> Vec<u8> {
        let mut body = b"MD20".to_vec();
        body.resize(0x100, 0);
        let indices_at = body.len() as u32;
        for index in [0u16, 1, 2] {
            body.extend(index.to_le_bytes());
        }
        let vertices_at = body.len() as u32;
        for value in [0.0f32, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0, 3.0] {
            body.extend(value.to_le_bytes());
        }
        body[0xD8..0xDC].copy_from_slice(&3u32.to_le_bytes());
        body[0xDC..0xE0].copy_from_slice(&indices_at.to_le_bytes());
        body[0xE0..0xE4].copy_from_slice(&3u32.to_le_bytes());
        body[0xE4..0xE8].copy_from_slice(&vertices_at.to_le_bytes());
        if !wrap {
            return body;
        }
        let mut out = b"MD21".to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.extend(b"SFID\0\0\0\0");
        out
    }

    #[test]
    fn reads_m2_collision_bare_or_chunked() -> TestResult {
        for wrap in [false, true] {
            let mesh = m2_collision(&m2(wrap))?;
            assert_eq!(mesh.triangles, vec![[0, 1, 2]]);
            assert_eq!(mesh.vertices[2], [0.0, 1.0, 3.0]);
        }
        assert!(m2_collision(b"MD21\x04\0\0\0MD20").is_err());
        Ok(())
    }

    #[test]
    fn reads_wmo_groups_and_their_colliding_triangles() -> TestResult {
        let mut mohd = vec![0u8; 64];
        mohd[4..8].copy_from_slice(&2u32.to_le_bytes());
        let root = [
            chunk(b"MVER", &17u32.to_le_bytes()),
            chunk(b"MOHD", &mohd),
            chunk(b"GFID", &[10u32, 11, 12, 13].map(u32::to_le_bytes).concat()),
        ]
        .concat();
        assert_eq!(wmo_groups(&root)?, vec![10, 11]);

        let mut header = vec![0u8; 0x44];
        header[8..12].copy_from_slice(&0x8u32.to_le_bytes());
        let vertices: Vec<u8> = [
            0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0,
        ]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
        // Three triangles: collision, render (detail: skipped), render.
        let materials = [0x08, 0, 0x24, 0, 0x20, 0];
        let indices: Vec<u8> = [0u16, 1, 2, 1, 2, 3, 0, 2, 3]
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        let mut mogp = header;
        mogp.extend(chunk(b"MOPY", &materials));
        mogp.extend(chunk(b"MOVI", &indices));
        mogp.extend(chunk(b"MOVT", &vertices));
        let group = [chunk(b"MVER", &17u32.to_le_bytes()), chunk(b"MOGP", &mogp)].concat();
        let (mesh, flags) = wmo_group_collision(&group)?;
        assert_eq!(flags, 0x8);
        assert_eq!(mesh.triangles, vec![[0, 1, 2], [0, 2, 3]]);
        Ok(())
    }

    #[test]
    fn places_meshes_in_the_world() {
        let mesh = Mesh {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            triangles: vec![[0, 1, 2]],
        };
        let half = 32.0 * TILE_SIZE;
        let placement = |rotation: [f32; 3]| Placement {
            kind: ModelKind::M2,
            file: ModelFile::Id(1),
            unique_id: 1,
            // Placement space: (y', z, x').
            position: [half + 100.0, 5.0, half - 200.0],
            rotation,
            scale: 2.0,
            flags: 0,
            extents: None,
            doodad_set: 0,
        };
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        let placed = placement([0.0, 0.0, 0.0]).place(&mesh);
        // The origin lands on the position: world x 200, y -100, z 5.
        assert!(near(placed.vertices[0], [200.0, -100.0, 5.0]));
        // Model x points south; scaled by 2.
        assert!(near(placed.vertices[1], [198.0, -100.0, 5.0]));
        assert!(near(placed.vertices[2], [200.0, -100.0, 7.0]));
        // A quarter turn about the vertical turns model x to the east.
        let turned = placement([0.0, 90.0, 0.0]).place(&mesh);
        assert!(near(turned.vertices[1], [200.0, -102.0, 5.0]));
        assert_eq!(placed.bounds().map(|(low, _)| low[2]), Some(5.0));
    }
}
