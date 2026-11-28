//! Rasterizing triangles into solid spans per grid cell, as Recast does: each triangle is
//! clipped to every cell column it crosses, and the part inside fills that column from its
//! lowest to its highest point. Overlapping spans in a column merge. A span's top can be
//! stood on when the triangle that forms it is flat enough (walkable); steep rock faces and
//! walls can't be, however small the step between neighbouring cells.

/// A solid stretch of a cell column, from `low` to `high`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub low: f32,
    pub high: f32,
    /// The top can be stood on.
    pub walkable: bool,
}

/// Tops this close count as one surface when merging: walkable if either is.
const MERGE_TOPS: f32 = 1.0;

impl Span {
    /// A span with a walkable top.
    pub fn solid(low: f32, high: f32) -> Self {
        Self {
            low,
            high,
            walkable: true,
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
            }
            !overlaps
        });
        let at = spans.partition_point(|other| other.low < merged.low);
        spans.insert(at, merged);
    }

    /// Fills the cells a triangle crosses; `walkable` when it is flat enough to stand on.
    pub fn rasterize(&mut self, triangle: [[f32; 3]; 3], walkable: bool) {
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
                };
                self.add(row * self.side + column, span);
            }
        }
    }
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
    use super::Span;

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
        columns.rasterize([[0.0, 0.0, 3.0], [8.0, 0.0, 3.0], [0.0, 8.0, 3.0]], true);
        let filled = |row: usize, column: usize| !columns.cells[row * 4 + column].is_empty();
        assert!(filled(0, 0) && filled(0, 3) && filled(3, 0) && filled(1, 2));
        assert!(!filled(3, 3) && !filled(2, 3));
        assert_eq!(columns.cells[0], vec![Span::solid(3.0, 3.0)]);
    }

    #[test]
    fn a_wall_fills_a_thin_line_of_cells_to_its_full_height() {
        let mut columns = Columns::new(4, 2.0);
        // A vertical wall along v = 3 (column 1), from u 1 to 7, 0 to 5 high.
        columns.rasterize([[1.0, 3.0, 0.0], [7.0, 3.0, 0.0], [7.0, 3.0, 5.0]], false);
        columns.rasterize([[1.0, 3.0, 0.0], [7.0, 3.0, 5.0], [1.0, 3.0, 5.0]], false);
        for row in 0..4 {
            let wall = Span {
                walkable: false,
                ..Span::solid(0.0, 5.0)
            };
            assert_eq!(columns.cells[row * 4 + 1], vec![wall]);
            assert!(columns.cells[row * 4].is_empty());
        }
    }

    #[test]
    fn a_sloped_triangle_spans_its_rise_within_each_cell() {
        let mut columns = Columns::new(2, 2.0);
        // Rises 1 yard per yard eastwards.
        columns.rasterize([[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 4.0]], true);
        assert_eq!(columns.cells[0], vec![Span::solid(0.0, 2.0)]);
        assert_eq!(columns.cells[1], vec![Span::solid(2.0, 4.0)]);
    }
}
