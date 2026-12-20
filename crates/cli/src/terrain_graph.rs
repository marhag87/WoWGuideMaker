//! `wgm terrain graph`: the navigation graph for a continent, from the walk grid; and
//! `wgm terrain attach`: putting it into a dataset.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs::read;
use std::fs::read_to_string;
use std::fs::write;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use clap::Args;
use model::ClosedBorder;
use model::Dataset;
use model::LockedDoor;
use model::MapId;
use model::Pass;
use model::Standing;
use model::navigation::ANCHOR_YARDS;
use model::navigation::NavGraph;
use serde::Deserialize;
use terrain::borders::Borders;
use terrain::coords::TileId;
use terrain::doors::WALL_REACH;
use terrain::doors::Wall;
use terrain::grid::Grids;
use terrain::grid::TileGrid;
use terrain::grid::WalkRules;
use terrain::navgraph;

use crate::terrain::ClientArgs;
use crate::terrain::open;
use crate::tile_loader::Loader;

#[derive(Debug, Args)]
pub struct GraphArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Where to write the graph (binary).
    #[arg(long)]
    out: PathBuf,
    /// The map's id (1 for Kalimdor, 0 for the Eastern Kingdoms).
    #[arg(long, default_value_t = 1)]
    map_id: u16,
    /// Only the tiles from `X0_Y0` to `X1_Y1` (column_row, inclusive), for trying it out; with
    /// `--into`, the area to rebuild.
    #[arg(long, num_args = 2, value_names = ["FIRST", "LAST"])]
    tiles: Option<Vec<TileId>>,
    /// Rebuild only `--tiles` (and the clusters bordering them) into this graph of the whole
    /// map, built before, keeping the rest: a fix tried in one place in a minute. Places,
    /// docks and teleports' spots there are anchored again, as `terrain docks` does, from
    /// `--dataset`. Where nothing changed, the graph comes out as a full build's.
    #[arg(long, requires_all = ["tiles", "dataset"])]
    into: Option<PathBuf>,
    /// Widest opening between clusters one portal stands for, in cells (yards, about);
    /// narrower gives shorter, truer ways and a bigger graph.
    #[arg(long, default_value_t = navgraph::MAX_OPENING)]
    opening: u32,
    /// Smallest part of a cluster a crossing into it counts for, in cells: smaller ones
    /// (a cell up a steep face, a rock top) get no portal.
    #[arg(long, default_value_t = navgraph::MIN_PART)]
    min_part: u32,
    /// Keep what the walkable network can't reach or get back from (ledges, mountain tops);
    /// it's pruned by default.
    #[arg(long)]
    keep_cut_off: bool,
    /// Search every cluster, open ground too (to compare); open ground is built straight by
    /// default.
    #[arg(long)]
    no_open_ground: bool,
    /// Elevators to link (hand-made, RON); run from the repo root for the default.
    #[arg(long, default_value = "data/forever/elevators.ron")]
    elevators: PathBuf,
    /// Places over several floors and the one meant (hand-made, RON), anchored again where
    /// `--into` rebuilds; run from the repo root for the default.
    #[arg(long, default_value = "data/forever/floors.ron")]
    floors: PathBuf,
    /// Locked doors to wall off (hand-made, RON); run from the repo root for the default.
    #[arg(long, default_value = "data/forever/doors.ron")]
    doors: PathBuf,
    /// Land borders to shut (hand-made, RON): the hills into Moonglade and Winterspring; run
    /// from the repo root for the default.
    #[arg(long, default_value = "data/forever/borders.ron")]
    borders: PathBuf,
    /// The dataset (`wgm import`, with `--client`), for its zones' chunks: needed where a
    /// border on this map is shut; and with `--into`, for the places to anchor again.
    #[arg(long)]
    dataset: Option<PathBuf>,
    /// Threads working on clusters at once; by default half the logical processors less two,
    /// leaving the rest for other work (a game). Start it at below-normal priority too.
    #[arg(long)]
    threads: Option<usize>,
}

/// Threads for heavy work by default: half the logical processors less two, at least one.
pub fn gentle_threads() -> usize {
    let available = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    (available / 2).saturating_sub(2).max(1)
}

/// An elevator in `data/forever/elevators.ron`: the floors beside its shaft where it stops,
/// top and bottom, as world points with their heights (from the walk grid: `wgm terrain
/// cells`), and the seconds it takes either way, waiting included.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Elevator {
    name: String,
    map: u16,
    top: (f32, f32, f32),
    bottom: (f32, f32, f32),
    seconds: f32,
    /// How the floors and the time were found.
    #[serde(rename = "note")]
    _note: String,
}

/// The elevators on a map, as the graph builder's rides.
fn rides(path: &PathBuf, map: u16) -> Result<Vec<navgraph::Ride>, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let elevators: Vec<Elevator> =
        ron::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(elevators
        .into_iter()
        .filter(|elevator| elevator.map == map)
        .map(|elevator| navgraph::Ride {
            name: elevator.name,
            ends: [elevator.top, elevator.bottom],
            seconds: elevator.seconds,
            pass: None,
        })
        .collect())
}

/// The closed land borders on a map (`data/forever/borders.ron`), with the zones' chunks from
/// `dataset`; `None` when the map has none.
fn borders(
    path: &PathBuf,
    map: u16,
    dataset: Option<&PathBuf>,
) -> Result<Option<Borders>, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let borders: Vec<ClosedBorder> =
        ron::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let borders: Vec<ClosedBorder> = borders
        .into_iter()
        .filter(|border| border.map == MapId(map))
        .collect();
    if borders.is_empty() {
        return Ok(None);
    }
    let Some(dataset) = dataset else {
        return Err(format!(
            "{}: borders on this map are shut along the zones' chunks: give --dataset",
            path.display()
        )
        .into());
    };
    let dataset = crate::simulate::load_dataset(dataset)?;
    let Some(zones) = dataset
        .zone_hints
        .terrain
        .into_iter()
        .find(|zones| zones.map == MapId(map))
    else {
        return Err(format!(
            "the dataset has no zones' chunks for map {map}: import it with --client"
        )
        .into());
    };
    for border in &borders {
        let names: Vec<&str> = border
            .zones
            .iter()
            .map(|zone| {
                dataset
                    .zones
                    .get(zone)
                    .map_or("an unknown zone", |zone| zone.name.as_str())
            })
            .collect();
        println!("{}: shut between {}", border.name, names.join(" and "));
    }
    Ok(Some(Borders::new(
        zones,
        borders.iter().map(|border| border.zones).collect(),
    )))
}

/// A locked door by name, as a wall, with what lets one through: its key, or a standing.
type Door = (String, Wall, Option<Pass>);

/// The locked doors on a map (`data/forever/doors.ron`).
fn doors(path: &PathBuf, map: u16) -> Result<Vec<Door>, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let doors: Vec<LockedDoor> =
        ron::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(doors
        .into_iter()
        .filter(|door| door.map == MapId(map))
        .map(|door| {
            let wall = Wall {
                from: door.from,
                to: door.to,
                z: door.z,
            };
            let pass = door.pass();
            (door.name, wall, pass)
        })
        .collect())
}

/// A place in `data/forever/floors.ron`: an NPC's spawn over several floors (caves stacked, a
/// building's storeys) and the floor meant there, seen in game, as its height (from the walk
/// grid: `wgm terrain cells`). QuestieDB's spawns have no height, and a place takes its
/// block's spot, on one floor only (`navgraph::anchor_floor`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloorHint {
    name: String,
    /// The NPC whose spawn it is, checked against the dataset.
    npc: u32,
    map: u16,
    at: (f32, f32),
    height: f32,
    /// How the floor was found.
    #[serde(rename = "note")]
    _note: String,
}

impl FloorHint {
    /// Whether `place` is this one's (as `travel` takes it: within a yard).
    fn at(&self, place: (f32, f32)) -> bool {
        (self.at.0 - place.0).hypot(self.at.1 - place.1) <= model::navigation::ANCHOR_YARDS
    }
}

/// The places over several floors on a map.
fn floors(path: &PathBuf, map: u16) -> Result<Vec<FloorHint>, Box<dyn Error>> {
    let text = read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let floors: Vec<FloorHint> =
        ron::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(floors
        .into_iter()
        .filter(|floor| floor.map == map)
        .collect())
}

pub fn graph(args: GraphArgs) -> Result<(), Box<dyn Error>> {
    let rules = WalkRules::default();
    let (storage, wdt) = open(&args.client)?;
    let tiles: Vec<TileId> = wdt
        .tiles
        .iter()
        .map(|tile| tile.id)
        .filter(|id| match &args.tiles {
            Some(range) => {
                let (first, last) = (range[0], range[1]);
                (first.x..=last.x).contains(&id.x) && (first.y..=last.y).contains(&id.y)
            }
            None => true,
        })
        .collect();
    let doors = doors(&args.doors, args.map_id)?;
    let borders = borders(&args.borders, args.map_id, args.dataset.as_ref())?;
    let mut loader = Loader::new(&storage, &wdt, false, rules)
        .cached(&args.client)
        .walled(doors.iter().map(|(_, wall, _)| *wall).collect())
        .bordered(borders);
    // Time spent reading tiles and building their walk grids, apart from the graph's own.
    let loading = std::cell::Cell::new(std::time::Duration::ZERO);
    // Rebuilding an area reads the tiles round it too.
    let mut grids = Grids::new(|id: TileId| {
        if args.into.is_some() || tiles.contains(&id) {
            let started = Instant::now();
            let grid = loader.grid(id);
            loading.set(loading.get() + started.elapsed());
            grid
        } else {
            None
        }
    });
    // Where each elevator's ends land on the walk grid, and each locked door's sides where a
    // key opens it (or a standing lets one through): a ride through for those with it.
    let mut rides = rides(&args.elevators, args.map_id)?;
    rides.extend(
        doors
            .iter()
            .filter_map(|(name, wall, pass)| pass.map(|pass| wall.ride(name, pass))),
    );
    for ride in &rides {
        let ends: Vec<String> = ride
            .ends
            .iter()
            .map(|end| match navgraph::ride_end(&mut grids, *end, &rules) {
                Some((gx, gy, _, z)) => {
                    let (x, y) = terrain::grid::cell_centre(gx, gy);
                    format!("{x:.1}, {y:.1}, {z:.1}")
                }
                None => "no floor".to_owned(),
            })
            .collect();
        println!("{}: {}", ride.name, ends.join(" and "));
    }
    // Each locked door's middle in the tiles built is shut on its floor: else its height is off.
    for (name, wall, _) in &doors {
        let middle = (
            (wall.from.0 + wall.to.0) / 2.0,
            (wall.from.1 + wall.to.1) / 2.0,
        );
        if !TileId::containing(middle.0, middle.1).is_some_and(|id| tiles.contains(&id)) {
            continue;
        }
        let shut = terrain::grid::cell_at(middle.0, middle.1).is_some_and(|(gx, gy)| {
            (0..grids.layers(gx, gy)).any(|layer| {
                grids.cell(gx, gy, layer).is_some_and(|cell| {
                    (cell.ground - wall.z).abs() <= WALL_REACH && cell.ceiling <= cell.ground
                })
            })
        });
        if shut {
            println!("{name}: walled off at {:.1}, {:.1}", middle.0, middle.1);
        } else {
            println!(
                "{name}: no floor within {WALL_REACH} yards of {:.1} at {:.1}, {:.1}: check its height",
                wall.z, middle.0, middle.1
            );
        }
    }
    let threads = args.threads.unwrap_or_else(gentle_threads);
    eprintln!("building with {threads} threads");
    let started = Instant::now();
    let (mut graph, rebuilt) = match &args.into {
        Some(whole) => {
            let mut graph = read_graph(whole)?;
            if graph.map != MapId(args.map_id) {
                return Err(format!(
                    "{} is map {}'s graph, not map {}'s (--map-id)",
                    whole.display(),
                    graph.map.0,
                    args.map_id
                )
                .into());
            }
            let rebuilt = navgraph::rebuild_area(
                &mut grids,
                &mut graph,
                &tiles,
                &rules,
                args.opening,
                args.min_part,
                !args.no_open_ground,
                &rides,
                threads,
            )?;
            println!(
                "rebuilt {} clusters and the {} bordering them into {}: {} nodes there, {} \
                 before",
                rebuilt.area,
                rebuilt.ring,
                whole.display(),
                rebuilt.nodes_after,
                rebuilt.nodes_before
            );
            (graph, Some((rebuilt.clusters, rebuilt.anchors)))
        }
        None => {
            let graph = navgraph::build_with(
                &mut grids,
                MapId(args.map_id),
                &tiles,
                &rules,
                args.opening,
                args.min_part,
                !args.no_open_ground,
                &rides,
                threads,
                |done, total| {
                    eprint!(
                        "\rrows of clusters: {done}/{total} ({:.0} s)",
                        started.elapsed().as_secs_f32()
                    );
                    let _ = std::io::stderr().flush();
                },
            );
            eprintln!();
            (graph, None)
        }
    };
    if !args.keep_cut_off {
        let pruned = graph.prune();
        println!(
            "pruned {} nodes and {} edges the walkable network can't use; {} spots cut off",
            pruned.nodes, pruned.edges, pruned.spots
        );
    }
    // The places, docks and teleports' spots in the rebuilt clusters, on their floors again
    // (as `terrain docks`).
    if let Some((clusters, before)) = &rebuilt {
        let dataset = crate::simulate::load_dataset(
            args.dataset
                .as_ref()
                .ok_or("--into needs --dataset, for the places to anchor again")?,
        )?;
        let floors = floors(&args.floors, args.map_id)?;
        let anchored = anchor_all(
            &mut grids,
            &mut graph,
            &rules,
            &dataset,
            &floors,
            navgraph::BOARDING_YARDS,
            Some(RebuiltArea { clusters, before }),
        );
        println!(
            "{} of {} spawns there anchored on their own floor; {} of {} floors, {} of {} docks \
             and {} of {} teleport spots",
            anchored.places.anchored,
            anchored.places.checked,
            anchored.floors.0,
            anchored.floors.1,
            anchored.docks.0,
            anchored.docks.1,
            anchored.spots.0,
            anchored.spots.1
        );
    }
    let bytes = graph.encode();
    write(&args.out, &bytes)?;
    println!(
        "{} tiles: {} clusters ({} open ground), {} nodes, {} edges, {} elevators, {:.1} MB, in {:.0} s ({:.0} s reading tiles); wrote {}",
        tiles.len(),
        graph.clusters.len(),
        graph
            .clusters
            .values()
            .filter(|cluster| cluster.open.is_some())
            .count(),
        graph.nodes.len(),
        graph.edges.len(),
        graph.links.len() / 2,
        bytes.len() as f64 / 1_000_000.0,
        started.elapsed().as_secs_f32(),
        loading.get().as_secs_f32(),
        args.out.display()
    );
    Ok(())
}

#[derive(Debug, Args)]
pub struct AttachArgs {
    /// The dataset (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Navigation graphs (`wgm terrain graph`); each replaces any for its map.
    #[arg(long = "navigation", required = true)]
    navigation: Vec<PathBuf>,
    /// Where to write the dataset; the input is overwritten when omitted.
    #[arg(long)]
    out: Option<PathBuf>,
}

pub fn attach(args: AttachArgs) -> Result<(), Box<dyn Error>> {
    let mut dataset = crate::simulate::load_dataset(&args.dataset)?;
    for file in &args.navigation {
        let graph = read_graph(file)?;
        dataset.navigation.retain(|known| known.map != graph.map);
        dataset.navigation.push(std::rc::Rc::new(graph));
    }
    dataset.navigation.sort_by_key(|graph| graph.map);
    let out = args.out.unwrap_or(args.dataset);
    write(&out, ron::ser::to_string(&dataset)?)?;
    println!(
        "wrote {} with navigation for maps {:?}",
        out.display(),
        dataset
            .navigation
            .iter()
            .map(|graph| graph.map.0)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[derive(Debug, Args)]
pub struct DocksArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// The navigation graph (`wgm terrain graph`) of the continent `--map` names.
    #[arg(long)]
    navigation: PathBuf,
    /// The dataset whose transports to find the docks of (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Where to write the graph; the input is overwritten when omitted.
    #[arg(long)]
    out: Option<PathBuf>,
    /// How far from where it stops a zeppelin or airship can be boarded, in yards.
    #[arg(long, default_value_t = navgraph::BOARDING_YARDS)]
    radius: f32,
    /// Places over several floors and the one meant (hand-made, RON); run from the repo root
    /// for the default.
    #[arg(long, default_value = "data/forever/floors.ron")]
    floors: PathBuf,
}

/// What [`anchor_all`] did: places on their own floor, and of the floors file's places, the
/// docks and the teleports' spots, how many were anchored of how many.
struct Anchored {
    places: navgraph::PlacesAnchored,
    floors: (usize, usize),
    docks: (usize, usize),
    spots: (usize, usize),
}

/// Where `terrain graph --into` rebuilt: the clusters searched again, and the places anchored
/// there before (a dock boarded across a cluster's border).
struct RebuiltArea<'a> {
    clusters: &'a BTreeSet<u32>,
    before: &'a [(f32, f32)],
}

/// Puts places on their floors. Every NPC's and object's spawn on the graph's map stands on
/// its own floor where its block's spot is on other ground, in a cave the cave's floor and not
/// the hill over it (`navgraph::anchor_places`). Then the places in the floors file stand on
/// the floor seen in game there (`navgraph::anchor_floor`); every zeppelin's and airship's dock
/// gets an anchor on its boarding floor (`navgraph::anchor_boarding`; boats are boarded from
/// piers, the lowest floor there, which a point stands on already); and every NPC teleport's
/// two spots (where the NPC stands, where the teleport puts you) one on the floor there
/// (`navgraph::anchor_standing`), though the rest of the graph may not walk there. Those come
/// after the spawns, so they win where a spawn is there too, and the floors file's first, so
/// that a dock at the same place keeps its own. `only`: the clusters `terrain graph --into`
/// rebuilt and the places anchored there before (a dock boarded across a cluster's border);
/// everywhere without.
fn anchor_all<F: FnMut(TileId) -> Option<TileGrid>>(
    grids: &mut Grids<F>,
    graph: &mut NavGraph,
    rules: &WalkRules,
    dataset: &Dataset,
    floors: &[FloorHint],
    radius: f32,
    only: Option<RebuiltArea>,
) -> Anchored {
    let map = graph.map;
    let near = |graph: &NavGraph, place: (f32, f32)| {
        only.as_ref()
            .is_none_or(|RebuiltArea { clusters, before }| {
                graph
                    .locate(place.0, place.1)
                    .is_some_and(|(index, _)| clusters.contains(&index))
                    || before
                        .iter()
                        .any(|known| (known.0 - place.0).hypot(known.1 - place.1) <= ANCHOR_YARDS)
            })
    };
    let spawns: Vec<(f32, f32)> = dataset
        .npcs
        .values()
        .flat_map(|npc| &npc.spawns)
        .chain(dataset.objects.values().flat_map(|object| &object.spawns))
        .filter(|at| at.map == map)
        .map(|at| (at.x, at.y))
        .collect();
    let places = navgraph::anchor_places(
        grids,
        graph,
        rules,
        &spawns,
        only.as_ref().map(|area| area.clusters),
    );
    let mut floored = 0;
    let floors: Vec<&FloorHint> = floors
        .iter()
        .filter(|floor| near(graph, floor.at))
        .collect();
    for floor in &floors {
        let spawned = dataset.npc(model::NpcId(floor.npc)).is_some_and(|npc| {
            npc.spawns
                .iter()
                .any(|spawn| spawn.map == graph.map && floor.at((spawn.x, spawn.y)))
        });
        if !spawned {
            println!(
                "{} at {:.1}, {:.1}: NPC {} has no spawn there in the dataset; the floors file \
                 needs its place again",
                floor.name, floor.at.0, floor.at.1, floor.npc
            );
        }
        match navgraph::anchor_floor(grids, graph, rules, floor.at, floor.height) {
            Some((x, y, z)) => {
                floored += 1;
                println!(
                    "{} at {:.1}, {:.1}: stands at {x:.1}, {y:.1}, {z:.1}",
                    floor.name, floor.at.0, floor.at.1
                );
            }
            None => println!(
                "{} at {:.1}, {:.1}: no floor there joined to the graph; keeps its block's spot",
                floor.name, floor.at.0, floor.at.1
            ),
        }
    }
    let mut docks: Vec<(&str, model::Position)> = dataset
        .transports
        .iter()
        .filter(|transport| {
            matches!(
                transport.kind,
                model::TransportKind::Zeppelin | model::TransportKind::Airship
            )
        })
        .flat_map(|transport| {
            [
                (transport.route.as_str(), transport.from),
                (transport.route.as_str(), transport.to),
            ]
        })
        .filter(|(_, at)| at.map == map && near(graph, (at.x, at.y)))
        .collect();
    by_place(&mut docks);
    let mut anchored = 0;
    for (route, at) in &docks {
        // The ground under the stop, its cell's lowest surface.
        let ground = terrain::grid::cell_at(at.x, at.y)
            .and_then(|(gx, gy)| grids.cell(gx, gy, 0))
            .map(|cell| cell.ground);
        match navgraph::anchor_boarding(grids, graph, rules, (at.x, at.y), radius) {
            Some((x, y, z)) => {
                anchored += 1;
                println!(
                    "{route} at {:.1}, {:.1}: boards at {x:.1}, {y:.1}, {z:.1} ({:.0} yards off, {})",
                    at.x,
                    at.y,
                    (x - at.x).hypot(y - at.y),
                    ground.map_or("no ground below".to_owned(), |ground| format!(
                        "{:.0} above the ground there",
                        z - ground
                    )),
                );
            }
            None => println!(
                "{route} at {:.1}, {:.1}: no raised floor to board from within {:.0} yards; keeps the ground",
                at.x, at.y, radius
            ),
        }
    }
    let mut spots: Vec<(&str, model::Position)> = dataset
        .transports
        .iter()
        .filter(|transport| transport.npc.is_some())
        .flat_map(|transport| {
            [
                (transport.route.as_str(), transport.from),
                (transport.route.as_str(), transport.to),
            ]
        })
        .filter(|(_, at)| at.map == map && near(graph, (at.x, at.y)))
        .collect();
    by_place(&mut spots);
    let mut standing = 0;
    for (route, at) in &spots {
        match navgraph::anchor_standing(grids, graph, rules, (at.x, at.y)) {
            Some((x, y, z)) => {
                standing += 1;
                println!(
                    "{route} at {:.1}, {:.1}: stands at {x:.1}, {y:.1}, {z:.1}",
                    at.x, at.y
                );
            }
            None => println!(
                "{route} at {:.1}, {:.1}: no single floor to stand on; keeps its block's spot",
                at.x, at.y
            ),
        }
    }
    Anchored {
        places,
        floors: (floored, floors.len()),
        docks: (anchored, docks.len()),
        spots: (standing, spots.len()),
    }
}

/// Puts the graph's places on their floors ([`anchor_all`]), and marks the mobs that attack
/// on sight with no way round them.
pub fn docks(args: DocksArgs) -> Result<(), Box<dyn Error>> {
    let rules = WalkRules::default();
    let mut graph = read_graph(&args.navigation)?;
    let dataset = crate::simulate::load_dataset(&args.dataset)?;
    let (storage, wdt) = open(&args.client)?;
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let floors = floors(&args.floors, graph.map.0)?;
    let anchored = anchor_all(
        &mut grids,
        &mut graph,
        &rules,
        &dataset,
        &floors,
        args.radius,
        None,
    );
    // The mobs that attack on sight with no way round them: a run past one fights it.
    let world = sim::World::new(&dataset);
    let places: Vec<(f32, f32)> = world
        .hostile_places(graph.map)
        .iter()
        .map(|place| (place.x, place.y))
        .collect();
    let reach = sim::TimeModel::default().aggro_yards;
    let found = terrain::blocking::no_way_round(&mut grids, &rules, &places, reach);
    graph.blocking = places
        .iter()
        .zip(&found)
        .filter(|(_, blocks)| **blocks)
        .map(|((x, y), _)| [*x, *y])
        .collect();
    let out = args.out.unwrap_or(args.navigation);
    write(&out, graph.encode())?;
    let Anchored {
        places: spawns,
        floors: (floored, floors),
        docks: (docked, docks),
        spots: (standing, spots),
    } = anchored;
    println!(
        "{} of {} spawns anchored on their own floor ({} with no floor near joined to the \
         graph); {floored} of {floors} floors, {docked} of {docks} docks and {standing} of \
         {spots} teleport spots anchored; {} of {} spawns of mobs that attack on sight have \
         no way round; wrote {}",
        spawns.anchored,
        spawns.checked,
        spawns.no_floor,
        graph.blocking.len(),
        places.len(),
        out.display()
    );
    Ok(())
}

/// Places in order, each once.
fn by_place(places: &mut Vec<(&str, model::Position)>) {
    places.sort_by(|a, b| {
        (a.1.x, a.1.y)
            .partial_cmp(&(b.1.x, b.1.y))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    places.dedup_by(|a, b| a.1 == b.1);
}

#[derive(Debug, Args)]
pub struct WayArgs {
    /// The navigation graph (`wgm terrain graph`).
    #[arg(long)]
    navigation: PathBuf,
    /// Start, as a world point `x,y`.
    #[arg(long, value_parser = crate::terrain::parse_point, allow_hyphen_values = true)]
    from: (f32, f32),
    /// Goal, as a world point `x,y`.
    #[arg(long, value_parser = crate::terrain::parse_point, allow_hyphen_values = true)]
    to: (f32, f32),
    /// Give up past this cost in yards; by default 4 times the straight line (at least 1000),
    /// plus 500. The planner searches without a limit.
    #[arg(long)]
    limit: Option<f32>,
    /// A key held (an item id: 5396 for the Key to Searing Gorge): the locked doors it opens
    /// are gone through. Without, they stay shut.
    #[arg(long)]
    key: Vec<u32>,
    /// A faction's standing held, as `faction=standing` (`576=Unfriendly` for Timbermaw
    /// Hold): the tunnels it lets one through are gone through. Without, they stay shut.
    #[arg(long, value_parser = parse_standing)]
    standing: Vec<(u32, Standing)>,
}

/// `576=Unfriendly`: a faction's id and a standing's name.
fn parse_standing(text: &str) -> Result<(u32, Standing), String> {
    let (faction, standing) = text
        .split_once('=')
        .ok_or_else(|| format!("{text}: expected faction=standing"))?;
    let faction = faction
        .trim()
        .parse()
        .map_err(|error| format!("{faction}: {error}"))?;
    let standing = Standing::ALL
        .into_iter()
        .find(|known| known.name().eq_ignore_ascii_case(standing.trim()))
        .ok_or_else(|| format!("{standing}: not a standing"))?;
    Ok((faction, standing))
}

/// The graph's way between two points: its length and turns, or where each end is in the
/// graph when it has none.
pub fn way(args: WayArgs) -> Result<(), Box<dyn Error>> {
    let graph = read_graph(&args.navigation)?;
    let (from, to) = (args.from, args.to);
    let straight = (to.0 - from.0).hypot(to.1 - from.1);
    println!("straight: {straight:.0} yards");
    println!("from: {}", travel::walk_describe(&graph, from.0, from.1));
    println!("to: {}", travel::walk_describe(&graph, to.0, to.1));
    let limit = args.limit.unwrap_or((straight * 4.0).max(1000.0) + 500.0);
    let opened = graph.opened(|pass| match pass {
        Pass::Key(item) => args.key.contains(&item.0),
        Pass::Standing(faction, needed) => args
            .standing
            .iter()
            .any(|(held, standing)| *held == faction.0 && *standing >= needed),
    });
    match travel::walk_way(&graph, from, to, limit, opened) {
        Some((walk, turns)) => {
            let riding = if walk.riding > 0.0 {
                format!(" and {:.0} seconds riding", walk.riding)
            } else {
                String::new()
            };
            println!(
                "way: {:.0} yards{riding}, {} turns",
                walk.length,
                turns.len()
            );
            for (x, y) in turns {
                println!("  {x:.1}, {y:.1}");
            }
        }
        None => println!("way: none within {limit:.0} yards"),
    }
    // The goal's cluster: each portal, whether the goal is reached from it, and its edges.
    if let Some((cluster, sample)) = graph.locate(to.0, to.1)
        && let Some(found) = graph.clusters.get(&cluster)
    {
        let spot = &found.samples[sample];
        println!("goal cluster {cluster} portals:");
        for (index, node) in found.portals.iter().enumerate() {
            let at = graph.nodes[*node as usize];
            let inward = (0..graph.nodes.len() as u32)
                .filter(|from| graph.edges_of(*from).iter().any(|edge| edge.to == *node))
                .count();
            println!(
                "  {index:2} node {node} at {:.1}, {:.1}, {:.1}: to goal {:?}, from goal {:?}, {} edges out, {inward} in",
                at.x,
                at.y,
                at.z,
                spot.from_portal(index).map(|cost| cost.round()),
                spot.to_portal(index).map(|cost| cost.round()),
                graph.edges_of(*node).len(),
            );
        }
    }
    Ok(())
}

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// A navigation graph (`wgm terrain graph`).
    #[arg(long)]
    navigation: PathBuf,
    /// The graph to compare it with.
    #[arg(long)]
    against: PathBuf,
    /// Clusters that differ to list.
    #[arg(long, default_value_t = 20)]
    show: usize,
}

pub fn diff(args: DiffArgs) -> Result<(), Box<dyn Error>> {
    let (first, second) = (read_graph(&args.navigation)?, read_graph(&args.against)?);
    let (a, b) = (
        navgraph::fingerprint(&first),
        navgraph::fingerprint(&second),
    );
    // How many of each sorted list aren't in the other.
    let apart = |x: &[u64], y: &[u64]| {
        let (mut i, mut j, mut only) = (0, 0, (0, 0));
        while i < x.len() || j < y.len() {
            match (x.get(i), y.get(j)) {
                (Some(p), Some(q)) if p == q => (i, j) = (i + 1, j + 1),
                (Some(p), Some(q)) if p < q => (i, only.0) = (i + 1, only.0 + 1),
                (Some(_), None) => (i, only.0) = (i + 1, only.0 + 1),
                _ => (j, only.1) = (j + 1, only.1 + 1),
            }
        }
        only
    };
    for (what, x, y) in [
        ("nodes", &a.nodes, &b.nodes),
        ("edges", &a.edges, &b.edges),
        ("links", &a.links, &b.links),
    ] {
        let (first_only, second_only) = apart(x, y);
        println!(
            "{what}: {} and {}; {first_only} only in the first, {second_only} only in the second",
            x.len(),
            y.len()
        );
    }
    let indices: std::collections::BTreeSet<u32> = a
        .clusters
        .keys()
        .chain(b.clusters.keys())
        .copied()
        .collect();
    let differ: Vec<u32> = indices
        .into_iter()
        .filter(|index| a.clusters.get(index) != b.clusters.get(index))
        .collect();
    println!("clusters: {} differ", differ.len());
    let side = first.clusters_per_side;
    let cells = navgraph::CLUSTER_CELLS;
    for index in differ.iter().take(args.show) {
        let (cx, cy) = (index % side, index / side);
        let (x, y) = terrain::grid::cell_centre(cx * cells + cells / 2, cy * cells + cells / 2);
        let (tile, _) = terrain::grid::split(cx * cells, cy * cells);
        let which = match (
            a.clusters.contains_key(index),
            b.clusters.contains_key(index),
        ) {
            (true, false) => " (only in the first)",
            (false, true) => " (only in the second)",
            _ => "",
        };
        println!("  cluster {index}, tile {tile}, around {x:.0}, {y:.0}{which}");
    }
    if a == b {
        println!("the same graph, numbering aside");
    }
    Ok(())
}

pub(crate) fn read_graph(file: &std::path::Path) -> Result<NavGraph, Box<dyn Error>> {
    let bytes = read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(NavGraph::decode(&bytes).map_err(|error| format!("{}: {error}", file.display()))?)
}

#[derive(Debug, Args)]
pub struct CompareArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// The navigation graph (`wgm terrain graph`).
    #[arg(long)]
    navigation: PathBuf,
    /// Routes to compare (`data/forever/path-checks.ron`).
    #[arg(long, default_value = "data/forever/path-checks.ron")]
    routes: PathBuf,
    /// Instead of the routes: this many pairs of NPC spawns from the dataset on the graph's
    /// map, 100 to 1500 yards apart (every NPC taken in order, so the sample is repeatable).
    #[arg(long, requires = "dataset")]
    pairs: Option<usize>,
    #[arg(long)]
    dataset: Option<PathBuf>,
}

/// The walk grid's length and the graph's for each route, to see how close the graph is.
pub fn compare(args: CompareArgs) -> Result<(), Box<dyn Error>> {
    let graph = read_graph(&args.navigation)?;
    let rules = WalkRules::default();
    let (storage, wdt) = open(&args.client)?;
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let routes = match (args.pairs, &args.dataset) {
        (Some(count), Some(dataset)) => spawn_pairs(dataset, graph.map, count)?,
        _ => crate::terrain_path::read_routes(&args.routes)?,
    };
    println!("route: walk grid yards (plain, at run speed), graph yards, straight");
    let mut ratios = Vec::new();
    for route in routes {
        let (from, to) = (route.from, route.to);
        let started = Instant::now();
        let walked = terrain::path::find_path(
            &mut grids,
            (from.0, from.1, None),
            (to.0, to.1, None),
            &rules,
            20_000_000,
        );
        // In yards at run speed, as the graph counts: swimming counts as longer.
        let walked = walked.ok().map(|path| path.seconds * rules.run_speed);
        let grid_time = started.elapsed().as_secs_f32();
        let started = Instant::now();
        let graphed = travel::walk_length(&graph, from, to, 1.0e6, 0).map(|walk| walk.length);
        let graph_time = started.elapsed().as_secs_f64() * 1000.0;
        let straight = (to.0 - from.0).hypot(to.1 - from.1);
        if walked.is_some() && graphed.is_none() {
            println!("  from: {}", travel::walk_describe(&graph, from.0, from.1));
            println!("  to: {}", travel::walk_describe(&graph, to.0, to.1));
        }
        if let (Some(walked), Some(graphed)) = (walked, graphed) {
            ratios.push((graphed / walked, walked / straight));
        }
        println!(
            "{}: {} ({grid_time:.1} s), {} ({graph_time:.2} ms), {straight:.0}",
            route.name,
            walked.map_or("none".to_owned(), |yards| format!("{yards:.0}")),
            graphed.map_or("none".to_owned(), |yards| format!("{yards:.0}")),
        );
    }
    if !ratios.is_empty() {
        let mut graph_ratio: Vec<f32> = ratios.iter().map(|(graph, _)| *graph).collect();
        let mut winding: Vec<f32> = ratios.iter().map(|(_, winding)| *winding).collect();
        graph_ratio.sort_by(f32::total_cmp);
        winding.sort_by(f32::total_cmp);
        let quartiles = |values: &[f32]| {
            let at = |q: f32| values[((values.len() - 1) as f32 * q).round() as usize];
            format!("{:.2} / {:.2} / {:.2}", at(0.25), at(0.5), at(0.75))
        };
        println!(
            "{} pairs; graph ÷ walk grid, quartiles {}; walk grid ÷ straight, quartiles {}",
            ratios.len(),
            quartiles(&graph_ratio),
            quartiles(&winding)
        );
    }
    Ok(())
}

/// Pairs of NPC spawns on the map, 100 to 1500 yards apart, taken in id order.
fn spawn_pairs(
    dataset: &std::path::Path,
    map: MapId,
    count: usize,
) -> Result<Vec<crate::terrain_path::Route>, Box<dyn Error>> {
    let dataset = crate::simulate::load_dataset(dataset)?;
    let spawns: Vec<(f32, f32)> = dataset
        .npcs
        .values()
        .filter_map(|npc| npc.spawns.first())
        .filter(|spawn| spawn.map == map)
        .map(|spawn| (spawn.x, spawn.y))
        .collect();
    let mut routes = Vec::new();
    // A fixed stride through the list, pairing each spawn with one further on.
    let stride = (spawns.len() / count.max(1)).max(1);
    let mut index = 0;
    while routes.len() < count && index + 1 < spawns.len() {
        let from = spawns[index];
        if let Some(to) = spawns[index + 1..]
            .iter()
            .find(|to| (100.0..1500.0).contains(&(to.0 - from.0).hypot(to.1 - from.1)))
        {
            routes.push(crate::terrain_path::Route {
                name: format!("spawn {index}"),
                from,
                to: *to,
                check: String::new(),
            });
        }
        index += stride;
    }
    Ok(routes)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use testresult::TestResult;

    #[test]
    fn the_floors_file_reads() -> TestResult {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/forever/floors.ron");
        let floors = super::floors(&path, 1)?;
        assert!(
            floors.iter().any(|floor| floor.npc == 264_082),
            "Broodmother Valraxx"
        );
        Ok(())
    }
}
