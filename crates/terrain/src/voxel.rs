//! Rasterizing triangles into solid spans per grid cell, as Recast does: each triangle is
//! clipped to every cell column it crosses, and the part inside fills that column from its
//! lowest to its highest point. Overlapping spans in a column merge. A span's top can be
//! stood on when the triangle that forms it is flat enough (walkable); steep rock faces and
//! walls can't be, however small the step between neighbouring cells.
//!
//! Each span also records, for each corner of its cell, from how low to how high its steep
//! triangles near that corner reach (walls, posts: a floor is stood on, not walked into): a
//! cell is about a yard, coarser than a doorway at an angle to the grid, whose open cells may
//! meet only at a corner between two cells of wall; whether the wall reaches that corner at a
//! body's height (not only the lintel over the door) tells a doorway from a wall through it.

/// A solid stretch of a cell column, from `low` to `high`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub low: f32,
    pub high: f32,
    /// The top can be stood on.
    pub walkable: bool,
    /// For each corner of the cell (north-west, north-east, south-west, south-east), the
    /// bottom and top of the steep solid near it (within the reach `rasterize` is given), or
    /// [`NOT_NEAR`] when none comes near.
    pub corners: [(f32, f32); 4],
}

/// No solid near a corner ([`Span::corners`]): an empty range.
pub const NOT_NEAR: (f32, f32) = (f32::INFINITY, f32::NEG_INFINITY);

/// Tops this close count as one surface when merging: walkable if either is.
const MERGE_TOPS: f32 = 1.0;

impl Span {
    /// A span with a walkable top, filling its whole cell (near every corner).
    pub fn solid(low: f32, high: f32) -> Self {
        Self {
            low,
            high,
            walkable: true,
            corners: [(low, high); 4],
        }
    }
}

/// Spans per cell of a square of `side` × `side` cells, `size` yards each. Points are
/// `(u, v, z)`: `u` yards south of the square's north edge, `v` east of its west edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    pub side: usize,
    pub size: f32,
    pub cells: Vec<Vec<Span>>,
}

impl Columns {
    pub fn new(side: usize, size: f32) -> Self {
        Self {
            side,
            size,
            cells: vec![Vec::new(); side * side],
        }
    }

    /// Adds a solid span to a cell, merging it with any it overlaps.
    pub fn add(&mut self, index: usize, span: Span) {
        let spans = &mut self.cells[index];
        let mut merged = span;
        spans.retain(|other| {
            let overlaps = other.low <= merged.high && other.high >= merged.low;
            if overlaps {
                if other.high > merged.high + MERGE_TOPS {
                    merged.walkable = other.walkable;
                } else if other.high >= merged.high - MERGE_TOPS {
                    merged.walkable |= other.walkable;
                }
                merged.low = merged.low.min(other.low);
                merged.high = merged.high.max(other.high);
                for (range, other) in merged.corners.iter_mut().zip(other.corners) {
                    *range = (range.0.min(other.0), range.1.max(other.1));
                }
            }
            !overlaps
        });
        let at = spans.partition_point(|other| other.low < merged.low);
        spans.insert(at, merged);
    }

    /// Fills the cells a triangle crosses; `walkable` when it is flat enough to stand on.
    /// Each cell's span records, for the corners the triangle's part in it comes within
    /// `reach` of (across), that part's bottom and top.
    pub fn rasterize(&mut self, triangle: [[f32; 3]; 3], walkable: bool, reach: f32) {
        let extent = self.side as f32 * self.size;
        let (low_u, high_u) = range(&triangle, 0);
        let (low_v, high_v) = range(&triangle, 1);
        if high_u < 0.0 || low_u >= extent || high_v < 0.0 || low_v >= extent {
            return;
        }
        let first_row = ((low_u / self.size).floor().max(0.0)) as usize;
        let last_row = ((high_u / self.size).floor() as usize).min(self.side - 1);
        let polygon = triangle.to_vec();
        for row in first_row..=last_row {
            let top = row as f32 * self.size;
            let band = clip(&clip(&polygon, 0, top, true), 0, top + self.size, false);
            if band.is_empty() {
                continue;
            }
            let (low_v, high_v) = range(&band, 1);
            if high_v < 0.0 || low_v >= extent {
                continue;
            }
            let first_column = ((low_v / self.size).floor().max(0.0)) as usize;
            let last_column = ((high_v / self.size).floor() as usize).min(self.side - 1);
            for column in first_column..=last_column {
                let left = column as f32 * self.size;
                let cell = clip(&clip(&band, 1, left, true), 1, left + self.size, false);
                if cell.is_empty() {
                    continue;
                }
                let (low, high) = range(&cell, 2);
                let span = Span {
                    low,
                    high,
                    walkable,
                    // A floor near a corner is stood on, not walked into.
                    corners: if walkable {
                        [NOT_NEAR; 4]
                    } else {
                        corners_near(&cell, (top, left), self.size, reach)
                    },
                };
                self.add(row * self.side + column, span);
            }
        }
    }
}

/// For each corner of the cell whose north-west corner is `(top, left)`, the bottom and top
/// of a convex polygon in it when it comes within `reach` of the corner, across
/// ([`Span::corners`]).
fn corners_near(
    polygon: &[[f32; 3]],
    (top, left): (f32, f32),
    size: f32,
    reach: f32,
) -> [(f32, f32); 4] {
    let corners = [
        (top, left),
        (top, left + size),
        (top + size, left),
        (top + size, left + size),
    ];
    let heights = range(polygon, 2);
    corners.map(|(u, v)| {
        if distance_across(polygon, u, v) <= reach {
            heights
        } else {
            NOT_NEAR
        }
    })
}

/// How far the point `(u, v)` is from a convex polygon, across (heights aside): 0 inside it.
/// A polygon seen edge on (a wall) is a line, its edges back and forth along it.
fn distance_across(polygon: &[[f32; 3]], u: f32, v: f32) -> f32 {
    let count = polygon.len();
    let mut nearest = f32::INFINITY;
    let mut side = 0.0f32;
    let mut inside = count >= 3;
    for index in 0..count {
        let (a, b) = (polygon[index], polygon[(index + 1) % count]);
        let (edge_u, edge_v) = (b[0] - a[0], b[1] - a[1]);
        let (to_u, to_v) = (u - a[0], v - a[1]);
        let cross = edge_u * to_v - edge_v * to_u;
        if cross.abs() > 1e-6 {
            if side == 0.0 {
                side = cross.signum();
            } else if cross.signum() != side {
                inside = false;
            }
        }
        let length = edge_u * edge_u + edge_v * edge_v;
        let along = if length > 0.0 {
            ((to_u * edge_u + to_v * edge_v) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        nearest = nearest.min((to_u - along * edge_u).hypot(to_v - along * edge_v));
    }
    if inside && side != 0.0 { 0.0 } else { nearest }
}

fn range(points: &[[f32; 3]], axis: usize) -> (f32, f32) {
    points
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), point| {
            (low.min(point[axis]), high.max(point[axis]))
        })
}

/// Keeps the part of a convex polygon on one side of `axis = line` (Sutherland-Hodgman):
/// at or above it when `above`, at or below it otherwise.
fn clip(polygon: &[[f32; 3]], axis: usize, line: f32, above: bool) -> Vec<[f32; 3]> {
    let inside = |point: &[f32; 3]| {
        if above {
            point[axis] >= line
        } else {
            point[axis] <= line
        }
    };
    let mut out = Vec::with_capacity(polygon.len() + 2);
    for (index, current) in polygon.iter().enumerate() {
        let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
        let (now_in, before_in) = (inside(current), inside(&previous));
        if now_in != before_in {
            let t = (line - previous[axis]) / (current[axis] - previous[axis]);
            out.push([
                previous[0] + (current[0] - previous[0]) * t,
                previous[1] + (current[1] - previous[1]) * t,
                previous[2] + (current[2] - previous[2]) * t,
            ]);
        }
        if now_in {
            out.push(*current);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::Columns;
    use super::NOT_NEAR;
    use super::Span;

    #[test]
    fn a_diagonal_wall_reaches_the_corners_it_passes_and_a_doorway_not() {
        let mut columns = Columns::new(4, 1.0);
        let wall = |columns: &mut Columns, from: [f32; 2], to: [f32; 2]| {
            let ([u0, v0], [u1, v1]) = (from, to);
            columns.rasterize([[u0, v0, 0.0], [u1, v1, 0.0], [u1, v1, 3.0]], false, 0.35);
            columns.rasterize([[u0, v0, 0.0], [u1, v1, 3.0], [u0, v0, 3.0]], false, 0.35);
        };
        // A wall corner to corner through the cells on the diagonal. A step across it, from
        // (1, 2) to (2, 1), passes the corner between (1, 1) and (2, 2): both near it.
        wall(&mut columns, [0.0, 0.0], [4.0, 4.0]);
        let corners = |row: usize, column: usize| {
            columns.cells[row * 4 + column].first().map_or(0, |span| {
                (0..4).fold(0u8, |bits, corner| {
                    bits | u8::from(span.corners[corner] == (0.0, 3.0)) << corner
                })
            })
        };
        // Corner to corner through its own cell: near those two, 0.7 yards from the others.
        assert_eq!(corners(1, 1), 0b1001);
        assert_ne!(corners(2, 2) & 0b0001, 0, "north-west of (2, 2)");
        // Two jambs of a doorway, parallel to that diagonal and 0.8 yards either side of it,
        // stay clear of the corner the doorway's middle passes.
        let mut columns = Columns::new(4, 1.0);
        let off = 0.8 / std::f32::consts::SQRT_2;
        wall(&mut columns, [off, -off], [4.0 + off, 4.0 - off]);
        wall(&mut columns, [-off, off], [4.0 - off, 4.0 + off]);
        let corners = |row: usize, column: usize| {
            columns.cells[row * 4 + column].first().map_or(0, |span| {
                (0..4).fold(0u8, |bits, corner| {
                    bits | u8::from(span.corners[corner] == (0.0, 3.0)) << corner
                })
            })
        };
        // The corner (2, 2) between cells (1, 1) and (2, 2): (1, 2)'s south-west, (2, 1)'s
        // north-east.
        assert_eq!(corners(1, 2) & 0b0100, 0, "{:04b}", corners(1, 2));
        assert_eq!(corners(2, 1) & 0b0010, 0, "{:04b}", corners(2, 1));
    }

    #[test]
    fn merges_overlapping_spans() {
        let mut columns = Columns::new(1, 2.0);
        columns.add(0, Span::solid(0.0, 1.0));
        columns.add(0, Span::solid(5.0, 6.0));
        columns.add(0, Span::solid(0.5, 2.0));
        assert_eq!(
            columns.cells[0],
            vec![Span::solid(0.0, 2.0), Span::solid(5.0, 6.0)]
        );
        columns.add(0, Span::solid(1.5, 5.5));
        assert_eq!(columns.cells[0], vec![Span::solid(0.0, 6.0)]);
    }

    #[test]
    fn the_highest_top_decides_whether_it_can_be_stood_on() {
        let mut columns = Columns::new(1, 2.0);
        columns.add(0, Span::solid(0.0, 1.0));
        // A steep rock face rising past it: not walkable.
        let face = Span {
            walkable: false,
            ..Span::solid(0.5, 6.0)
        };
        columns.add(0, face);
        assert!(!columns.cells[0][0].walkable);
        // A flat ledge near the top: walkable again.
        columns.add(0, Span::solid(5.5, 5.8));
        assert!(columns.cells[0][0].walkable);
        assert_eq!(columns.cells[0][0].high, 6.0);
    }

    #[test]
    fn a_flat_triangle_fills_the_cells_under_it() {
        let mut columns = Columns::new(4, 2.0);
        // Covers the north-west half of the square, at height 3.
        columns.rasterize(
            [[0.0, 0.0, 3.0], [8.0, 0.0, 3.0], [0.0, 8.0, 3.0]],
            true,
            0.4,
        );
        let filled = |row: usize, column: usize| !columns.cells[row * 4 + column].is_empty();
        assert!(filled(0, 0) && filled(0, 3) && filled(3, 0) && filled(1, 2));
        assert!(!filled(3, 3) && !filled(2, 3));
        // A floor isn't near any corner: it's stood on, not walked into.
        let floor = Span {
            corners: [NOT_NEAR; 4],
            ..Span::solid(3.0, 3.0)
        };
        assert_eq!(columns.cells[0], vec![floor]);
        // As a steep face, the cell its long edge cuts corner to corner (north-east to
        // south-west): near three corners, the south-east one 1.4 yards off.
        let mut columns = Columns::new(4, 2.0);
        columns.rasterize(
            [[0.0, 0.0, 3.0], [8.0, 0.0, 3.0], [0.0, 8.0, 3.0]],
            false,
            0.4,
        );
        let corners = columns.cells[3].first().map(|span| span.corners);
        let flat = (3.0, 3.0);
        assert_eq!(corners, Some([flat, flat, flat, NOT_NEAR]));
    }

    #[test]
    fn a_wall_fills_a_thin_line_of_cells_to_its_full_height() {
        let mut columns = Columns::new(4, 2.0);
        // A vertical wall along v = 3 (column 1), from u 1 to 7, 0 to 5 high.
        columns.rasterize(
            [[1.0, 3.0, 0.0], [7.0, 3.0, 0.0], [7.0, 3.0, 5.0]],
            false,
            0.4,
        );
        columns.rasterize(
            [[1.0, 3.0, 0.0], [7.0, 3.0, 5.0], [1.0, 3.0, 5.0]],
            false,
            0.4,
        );
        for row in 0..4 {
            // Down the middle of 2-yard cells: a yard or more from every corner.
            let wall = Span {
                walkable: false,
                corners: [NOT_NEAR; 4],
                ..Span::solid(0.0, 5.0)
            };
            assert_eq!(columns.cells[row * 4 + 1], vec![wall], "row {row}");
            assert!(columns.cells[row * 4].is_empty());
        }
    }

    #[test]
    fn a_sloped_triangle_spans_its_rise_within_each_cell() {
        let mut columns = Columns::new(2, 2.0);
        // Rises 1 yard per yard eastwards.
        columns.rasterize(
            [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 4.0]],
            true,
            0.4,
        );
        let ramp = |low: f32, high: f32| Span {
            corners: [NOT_NEAR; 4],
            ..Span::solid(low, high)
        };
        assert_eq!(columns.cells[0], vec![ramp(0.0, 2.0)]);
        assert_eq!(columns.cells[1], vec![ramp(2.0, 4.0)]);
    }
}
