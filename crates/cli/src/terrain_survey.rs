//! `wgm terrain survey`: how open the walk grid is, cluster by cluster (the navigation graph's
//! 256 × 256-cell clusters), to see where the graph could do with less: open ground crossed in
//! a straight line, sea, and walls nobody walks on.
//!
//! A cell is open when its lowest surface can be stood on and walked to and from all eight
//! neighbours; a swimming cell is water; anything else blocks (a cliff, a steep face, a trunk,
//! a building). Blocked patches up to `--speck` cells are run past without noticing (a tree, a
//! post), so a cluster whose other cells are all open is open ground.

use std::error::Error;

use clap::Args;
use terrain::coords::TileId;
use terrain::grid::CELL_SIZE;
use terrain::grid::Cell;
use terrain::grid::Grids;
use terrain::grid::WalkRules;
use terrain::grid::split;
use terrain::grid::step_cost;
use terrain::navgraph::CLUSTER_CELLS;
use terrain::navgraph::NotOpenReason;
use terrain::navgraph::open_ground_of;

use crate::terrain::ClientArgs;
use crate::terrain::open;
use crate::tile_loader::Loader;

#[derive(Debug, Args)]
pub struct SurveyArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// The tiles from `X0_Y0` to `X1_Y1` (column_row, inclusive).
    #[arg(long, num_args = 2, value_names = ["FIRST", "LAST"], required = true)]
    tiles: Vec<TileId>,
    /// Blocked patches up to this many cells (about square yards) are specks: a tree or a
    /// post, run past without noticing.
    #[arg(long, default_value_t = 300)]
    speck: usize,
    /// Also print each cluster's shares: blocked, in patches bigger than a speck, the
    /// largest patch, and why cells block.
    #[arg(long)]
    detail: bool,
    /// Sort clusters by the graph builder's own test for open ground instead, with why each
    /// isn't: water (~), crowded (#: more than 8% blocks), a long patch (-: a fence, a cliff),
    /// nothing to stand on (space).
    #[arg(long)]
    builder: bool,
}

/// What a cluster is, for the navigation graph.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Open ground: straight lines everywhere, round specks at most.
    Open,
    /// Open but for a few real obstacles (rocks, a hut, a short cliff).
    Mostly,
    /// Real obstacles, cliffs, buildings: needs the graph.
    Rough,
    /// Mostly blocked: mountain faces, cliffs.
    Wall,
    /// Mostly swum.
    Water,
}

impl Kind {
    fn mark(self) -> char {
        match self {
            Kind::Open => 'o',
            Kind::Mostly => '+',
            Kind::Rough => '.',
            Kind::Wall => '#',
            Kind::Water => '~',
        }
    }
}

struct Survey {
    kind: Kind,
    /// Shares of cells: blocked, in big patches; the largest patch; and why cells block:
    /// steep, a move refused, no surface.
    blocked: f32,
    big: f32,
    largest: usize,
    steep: usize,
    refused: usize,
    none: usize,
    /// Straight-line running length over flat length, over the open cells: what the hills add.
    hills: f32,
}

pub fn survey(args: SurveyArgs) -> Result<(), Box<dyn Error>> {
    let rules = WalkRules::default();
    let (storage, wdt) = open(&args.client)?;
    let (first, last) = (args.tiles[0], args.tiles[1]);
    let inside =
        |id: TileId| (first.x..=last.x).contains(&id.x) && (first.y..=last.y).contains(&id.y);
    let tiles: Vec<TileId> = wdt
        .tiles
        .iter()
        .map(|tile| tile.id)
        .filter(|id| inside(*id))
        .collect();
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| {
        if tiles.contains(&id) {
            loader.grid(id)
        } else {
            None
        }
    });
    let per_tile = 512 / CLUSTER_CELLS;
    if args.builder {
        return builder(&mut grids, first, last, &tiles, &rules);
    }
    let mut rows: Vec<Vec<Option<Survey>>> = Vec::new();
    for ty in first.y..=last.y {
        for j in 0..per_tile {
            let cy = u32::from(ty) * per_tile + j;
            let mut row = Vec::new();
            for tx in first.x..=last.x {
                for i in 0..per_tile {
                    let cx = u32::from(tx) * per_tile + i;
                    let id = TileId { x: tx, y: ty };
                    row.push(
                        tiles
                            .contains(&id)
                            .then(|| cluster(&mut grids, &tiles, cx, cy, &rules, args.speck)),
                    );
                }
            }
            rows.push(row);
        }
        grids.unload(|id| id.y < ty);
    }
    println!("o open ground (specks only)  + mostly open  . rough  # wall  ~ water");
    for row in &rows {
        let line: String = row
            .iter()
            .map(|survey| survey.as_ref().map_or(' ', |survey| survey.kind.mark()))
            .collect();
        println!("  {line}");
    }
    if args.detail {
        println!(
            "per cluster: blocked % / in big patches % / largest patch (cells) / steep, refused, no surface"
        );
        for (index, row) in rows.iter().enumerate() {
            let line: Vec<String> = row
                .iter()
                .map(|survey| {
                    survey.as_ref().map_or("-".to_owned(), |s| {
                        format!(
                            "{}{:.0}/{:.0}/{}/{},{},{}",
                            s.kind.mark(),
                            100.0 * s.blocked,
                            100.0 * s.big,
                            s.largest,
                            s.steep,
                            s.refused,
                            s.none
                        )
                    })
                })
                .collect();
            println!("  row {index}: {}", line.join("  "));
        }
    }
    let all: Vec<&Survey> = rows.iter().flatten().flatten().collect();
    let count = |kind: Kind| all.iter().filter(|survey| survey.kind == kind).count();
    let total = all.len().max(1);
    let share = |kind: Kind| {
        format!(
            "{} ({:.0}%)",
            count(kind),
            100.0 * count(kind) as f32 / total as f32
        )
    };
    println!(
        "{} clusters: open {}, mostly open {}, rough {}, wall {}, water {}",
        all.len(),
        share(Kind::Open),
        share(Kind::Mostly),
        share(Kind::Rough),
        share(Kind::Wall),
        share(Kind::Water)
    );
    let mut hills: Vec<f32> = all
        .iter()
        .filter(|survey| matches!(survey.kind, Kind::Open | Kind::Mostly))
        .map(|survey| survey.hills)
        .collect();
    hills.sort_by(f32::total_cmp);
    if let (Some(median), Some(high)) =
        (hills.get(hills.len() / 2), hills.get(hills.len() * 9 / 10))
    {
        println!(
            "open ground: running over the hills is {median:.3} times the flat length (median; 90th percentile {high:.3})"
        );
    }
    Ok(())
}

/// One cluster's cells: open, water or blocked, the blocked patches' sizes, and the hills.
fn cluster<F: FnMut(TileId) -> Option<terrain::grid::TileGrid>>(
    grids: &mut Grids<F>,
    tiles: &[TileId],
    cx: u32,
    cy: u32,
    rules: &WalkRules,
    speck: usize,
) -> Survey {
    let side = CLUSTER_CELLS as usize;
    let (gx0, gy0) = (cx * CLUSTER_CELLS, cy * CLUSTER_CELLS);
    let mut blocked = vec![false; side * side];
    let (mut water, mut open) = (0usize, 0usize);
    let (mut steep, mut refused, mut none) = (0usize, 0usize, 0usize);
    let (mut walked, mut flat) = (0.0f64, 0.0f64);
    for r in 0..side {
        for c in 0..side {
            let (gx, gy) = (gx0 + c as u32, gy0 + r as u32);
            let Some(here) = grids.cell(gx, gy, 0) else {
                blocked[r * side + c] = true;
                none += 1;
                continue;
            };
            if here.swims(rules) {
                water += 1;
                continue;
            }
            let mut fine = !here.steep;
            for (dx, dy) in [
                (-1i32, -1i32),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                if !fine {
                    break;
                }
                let (nx, ny) = (gx as i64 + i64::from(dx), gy as i64 + i64::from(dy));
                if nx < 0 || ny < 0 {
                    continue;
                }
                let (nx, ny) = (nx as u32, ny as u32);
                if !tiles.contains(&split(nx, ny).0) {
                    continue;
                }
                let distance = if dx != 0 && dy != 0 {
                    CELL_SIZE * std::f32::consts::SQRT_2
                } else {
                    CELL_SIZE
                };
                let there: Option<Cell> = grids.cell(nx, ny, 0);
                fine = there.is_some_and(|there| {
                    step_cost(&here, &there, distance, rules).is_some()
                        && step_cost(&there, &here, distance, rules).is_some()
                });
                if fine
                    && dx == 1
                    && dy == 0
                    && let Some(there) = there
                    && !there.swims(rules)
                {
                    walked += f64::from(CELL_SIZE.hypot(there.ground - here.ground));
                    flat += f64::from(CELL_SIZE);
                }
            }
            if fine {
                open += 1;
            } else {
                blocked[r * side + c] = true;
                if here.steep {
                    steep += 1;
                } else {
                    refused += 1;
                }
            }
        }
    }
    let cells = side * side;
    let blocked_cells = cells - open - water;
    // Blocked patches bigger than a speck (4-connected).
    let mut seen = vec![false; cells];
    let mut big = 0usize;
    let mut largest = 0usize;
    for start in 0..cells {
        if !blocked[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![start];
        let mut size = 0usize;
        while let Some(at) = stack.pop() {
            size += 1;
            let (r, c) = (at / side, at % side);
            let mut push = |r: usize, c: usize| {
                let next = r * side + c;
                if blocked[next] && !seen[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            };
            if r > 0 {
                push(r - 1, c);
            }
            if r + 1 < side {
                push(r + 1, c);
            }
            if c > 0 {
                push(r, c - 1);
            }
            if c + 1 < side {
                push(r, c + 1);
            }
        }
        if size > speck {
            big += size;
        }
        largest = largest.max(size);
    }
    let share = |n: usize| n as f32 / cells as f32;
    let kind = if share(water) >= 0.5 {
        Kind::Water
    } else if share(blocked_cells) >= 0.5 {
        Kind::Wall
    } else if big == 0 {
        Kind::Open
    } else if share(big) <= 0.05 {
        Kind::Mostly
    } else {
        Kind::Rough
    };
    Survey {
        kind,
        blocked: share(blocked_cells),
        big: share(big),
        largest,
        steep,
        refused,
        none,
        hills: if flat > 0.0 {
            (walked / flat) as f32
        } else {
            1.0
        },
    }
}

/// The graph builder's test for open ground, cluster by cluster, and why not.
fn builder<F: FnMut(TileId) -> Option<terrain::grid::TileGrid>>(
    grids: &mut Grids<F>,
    first: TileId,
    last: TileId,
    tiles: &[TileId],
    rules: &WalkRules,
) -> Result<(), Box<dyn Error>> {
    let per_tile = 512 / CLUSTER_CELLS;
    let mut counts = [0usize; 5];
    let (mut layered, mut steep, mut refused) = (0usize, 0usize, 0usize);
    println!("o open ground  ~ water  # crowded (over 8% blocks)  - a long patch  (space) nothing");
    for ty in first.y..=last.y {
        for j in 0..per_tile {
            let mut line = String::new();
            for tx in first.x..=last.x {
                let id = TileId { x: tx, y: ty };
                for i in 0..per_tile {
                    let (cx, cy) = (u32::from(tx) * per_tile + i, u32::from(ty) * per_tile + j);
                    let found = if tiles.contains(&id) {
                        grids.tile(id)
                    } else {
                        None
                    };
                    let mark = match found {
                        None => ' ',
                        Some(grid) => match open_ground_of(grid, cx, cy, rules) {
                            Ok(_) => {
                                counts[0] += 1;
                                'o'
                            }
                            Err(not) => {
                                layered += not.layered;
                                steep += not.steep;
                                refused += not.refused;
                                let (index, mark) = match not.reason {
                                    NotOpenReason::Water => (1, '~'),
                                    NotOpenReason::Crowded => (2, '#'),
                                    NotOpenReason::Long => (3, '-'),
                                    NotOpenReason::Empty => (4, ' '),
                                };
                                counts[index] += 1;
                                mark
                            }
                        },
                    };
                    line.push(mark);
                }
            }
            println!("  {line}");
        }
        grids.unload(|id| id.y < ty);
    }
    println!(
        "open {}, water {}, crowded {}, long patch {}, nothing {}; blocking cells seen: {layered} with several surfaces, {steep} steep, {refused} moves refused",
        counts[0], counts[1], counts[2], counts[3], counts[4]
    );
    Ok(())
}
