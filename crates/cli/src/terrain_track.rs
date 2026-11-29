//! `wgm terrain track`: runs recorded by the WoWGuideMakerPath addon, checked against the walk
//! grid: wherever the player moved between two positions that the grid has no short way
//! between, the grid is too strict there.

use std::error::Error;
use std::fs::read_to_string;
use std::path::PathBuf;

use ciborium::Value;
use clap::Args;
use model::MapId;
use model::Position;
use terrain::coords::TileId;
use terrain::grid::Grids;
use terrain::grid::WalkRules;
use terrain::path::find_path;

use crate::terrain::ClientArgs;
use crate::terrain::open;
use crate::terrain_path::Mark;
use crate::terrain_path::draw_on_zones;
use crate::terrain_path::path_marks;
use crate::terrain_path::read_routes;
use crate::tile_loader::Loader;

#[derive(Debug, Args)]
pub struct TrackArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// The addon's SavedVariables file, `WTF/Account/<account>/SavedVariables/WoWGuideMakerPath.lua`.
    #[arg(long)]
    saved: PathBuf,
    /// Which run, counting from 1 (the oldest kept); the latest by default. 0 lists them.
    #[arg(long)]
    run: Option<usize>,
    /// Routes, to draw the planned path beside the track.
    #[arg(long, default_value = "data/forever/path-checks.ron")]
    routes: PathBuf,
    /// Zone map images, the dataset that places them, and where to write: as for
    /// `wgm terrain path`. The track is cyan, the grid's path red, disagreements magenta and
    /// notes yellow.
    #[arg(long, requires_all = ["dataset", "overlay"])]
    maps: Option<PathBuf>,
    #[arg(long)]
    dataset: Option<PathBuf>,
    #[arg(long)]
    overlay: Option<PathBuf>,
    /// Steepest walkable slope to check with, in degrees (the default rules otherwise).
    #[arg(long)]
    max_slope: Option<f32>,
}

/// One recorded position.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    t: f32,
    x: f32,
    y: f32,
    swimming: bool,
    mounted: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Note {
    t: f32,
    x: f32,
    y: f32,
    text: String,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    path: String,
    planned: f32,
    finished: Option<f32>,
    samples: Vec<Sample>,
    notes: Vec<Note>,
}

/// A field of a Lua table (a CBOR map with string keys).
fn field<'a>(table: &'a Value, name: &str) -> Option<&'a Value> {
    table
        .as_map()?
        .iter()
        .find_map(|(key, value)| (key.as_text() == Some(name)).then_some(value))
}

/// The array part of a Lua table, in order.
fn items(table: &Value) -> Vec<&Value> {
    let mut items: Vec<(i128, &Value)> = table
        .as_map()
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| Some((i128::from(key.as_integer()?), value)))
                .collect()
        })
        .unwrap_or_default();
    items.sort_by_key(|(index, _)| *index);
    items.into_iter().map(|(_, value)| value).collect()
}

fn number(value: &Value) -> Option<f32> {
    match value {
        Value::Float(float) => Some(*float as f32),
        Value::Integer(int) => Some(i128::from(*int) as f32),
        _ => None,
    }
}

fn parse_runs(source: &str) -> Result<Vec<Run>, Box<dyn Error>> {
    let assignments = importer::lua_literal::assignments(source)?;
    let db = assignments
        .iter()
        .find(|assignment| assignment.target == "WoWGuideMakerPathDB" && assignment.keys.is_empty())
        .ok_or("no WoWGuideMakerPathDB in the file")?;
    let mut runs = Vec::new();
    for run in field(&db.value, "runs").map(items).unwrap_or_default() {
        let track: Vec<f32> = field(run, "track")
            .map(items)
            .unwrap_or_default()
            .into_iter()
            .filter_map(number)
            .collect();
        let samples = track
            .as_chunks::<4>()
            .0
            .iter()
            .map(|[t, x, y, flags]| {
                let flags = *flags as u32;
                Sample {
                    t: *t,
                    x: *x,
                    y: *y,
                    swimming: flags & 1 != 0,
                    mounted: flags & 4 != 0,
                }
            })
            .collect();
        let notes = field(run, "notes")
            .map(items)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|note| {
                Some(Note {
                    t: field(note, "t").and_then(number)?,
                    x: field(note, "x").and_then(number)?,
                    y: field(note, "y").and_then(number)?,
                    text: field(note, "text")
                        .and_then(Value::as_text)
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .collect();
        runs.push(Run {
            path: field(run, "path")
                .and_then(Value::as_text)
                .unwrap_or("?")
                .to_owned(),
            planned: field(run, "planned").and_then(number).unwrap_or(0.0),
            finished: field(run, "finished").and_then(number),
            samples,
            notes,
        });
    }
    Ok(runs)
}

/// Where the player went between two positions and the grid has no short way: no path within
/// a small search, or one more than twice as long (and 15 yards longer) than the line.
#[derive(Clone, Debug, PartialEq)]
struct Disagreement {
    from: Sample,
    to: Sample,
    grid_yards: Option<f32>,
}

pub fn run(args: TrackArgs) -> Result<(), Box<dyn Error>> {
    let source = read_to_string(&args.saved)
        .map_err(|error| format!("{}: {error}", args.saved.display()))?;
    let runs = parse_runs(&source)?;
    if runs.is_empty() {
        return Err("no runs recorded yet (/reload in game writes them)".into());
    }
    if args.run == Some(0) {
        for (number, run) in runs.iter().enumerate() {
            println!(
                "{}. {}: {} positions, {}",
                number + 1,
                run.path,
                run.samples.len(),
                run.finished
                    .map_or("not finished".to_owned(), |seconds| format!(
                        "{seconds:.0} s"
                    ))
            );
        }
        return Ok(());
    }
    let number = args.run.unwrap_or(runs.len());
    let run = runs
        .get(number.wrapping_sub(1))
        .ok_or_else(|| format!("no run {number}; there are {}", runs.len()))?;
    let mounted = run.samples.iter().filter(|sample| sample.mounted).count();
    let swimming = run.samples.iter().filter(|sample| sample.swimming).count();
    println!(
        "run {number}: {}, {} (planned {:.0} s), {} positions ({mounted} mounted, {swimming} swimming)",
        run.path,
        run.finished
            .map_or("not finished".to_owned(), |seconds| format!(
                "{seconds:.0} s"
            )),
        run.planned,
        run.samples.len()
    );

    let defaults = WalkRules::default();
    // What can be done, not what players prefer: no climb or steep costs.
    let rules = WalkRules {
        max_slope: args.max_slope.unwrap_or(defaults.max_slope),
        ..defaults.plain()
    };
    let (storage, wdt) = open(&args.client)?;
    let mut loader = Loader::new(&storage, &wdt, false, rules).cached(&args.client);
    let mut grids = Grids::new(|id: TileId| loader.grid(id));
    let mut disagreements = Vec::new();
    for pair in run.samples.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let straight = (to.x - from.x).hypot(to.y - from.y);
        if straight < 1.0 {
            continue;
        }
        let path = find_path(
            &mut grids,
            (from.x, from.y, None),
            (to.x, to.y, None),
            &rules,
            40_000,
        );
        let grid_yards = path.ok().map(|path| path.length);
        let agrees = grid_yards.is_some_and(|yards| yards <= (2.0 * straight).max(straight + 15.0));
        if !agrees {
            disagreements.push(Disagreement {
                from,
                to,
                grid_yards,
            });
        }
    }
    let dataset = args
        .dataset
        .as_ref()
        .map(|path| crate::simulate::load_dataset(path))
        .transpose()?;
    let place = |x: f32, y: f32| {
        dataset
            .as_ref()
            .and_then(|dataset| dataset.zone_at(&Position::new(MapId(1), x, y)))
            .map_or(String::new(), |(zone, u, v)| {
                format!(" ({} {u:.1}, {v:.1})", zone.name)
            })
    };
    if disagreements.is_empty() {
        println!("the grid has a way for every step of the track");
    } else {
        println!(
            "the grid has no short way for {} steps of the track:",
            disagreements.len()
        );
    }
    for disagreement in &disagreements {
        let (from, to) = (disagreement.from, disagreement.to);
        let straight = (to.x - from.x).hypot(to.y - from.y);
        println!(
            "  {:6.1} s: {:.1}, {:.1}{} to {:.1}, {:.1}: {straight:.0} yards walked, grid {}{}",
            from.t,
            from.x,
            from.y,
            place(from.x, from.y),
            to.x,
            to.y,
            disagreement
                .grid_yards
                .map_or("no way nearby".to_owned(), |yards| format!(
                    "{yards:.0} yards"
                )),
            if from.swimming || to.swimming {
                ", swimming"
            } else {
                ""
            }
        );
    }
    for note in &run.notes {
        println!(
            "  note at {:6.1} s: {:.1}, {:.1}{}: {}",
            note.t,
            note.x,
            note.y,
            place(note.x, note.y),
            note.text
        );
    }

    if let (Some(maps), Some(dataset), Some(overlay)) = (&args.maps, &dataset, &args.overlay) {
        let mut marks = Vec::new();
        // The grid's own path for the route, if it's one of the checks.
        let route = read_routes(&args.routes)
            .ok()
            .and_then(|routes| routes.into_iter().find(|route| route.name == run.path));
        if let Some(route) = route {
            let from = (route.from.0, route.from.1, None);
            let to = (route.to.0, route.to.1, None);
            // As the addon got it: with the players' preferences.
            let planned = WalkRules {
                max_slope: rules.max_slope,
                ..defaults
            };
            if let Ok(path) = find_path(&mut grids, from, to, &planned, 20_000_000) {
                marks.extend(
                    path_marks(&path)
                        .into_iter()
                        .filter(|mark| mark.radius <= 2)
                        .map(|mark| Mark { radius: 1, ..mark }),
                );
            }
        }
        for (radius, colour) in [(3, [20, 20, 20]), (2, [40, 230, 230])] {
            marks.extend(run.samples.iter().map(|sample| Mark {
                x: sample.x,
                y: sample.y,
                radius,
                colour,
            }));
        }
        for disagreement in &disagreements {
            for sample in [disagreement.from, disagreement.to] {
                marks.push(Mark {
                    x: sample.x,
                    y: sample.y,
                    radius: 5,
                    colour: [230, 30, 230],
                });
            }
        }
        marks.extend(run.notes.iter().map(|note| Mark {
            x: note.x,
            y: note.y,
            radius: 6,
            colour: [255, 220, 0],
        }));
        for file in draw_on_zones(dataset, &marks, maps, overlay)? {
            println!("wrote {}", file.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::parse_runs;

    #[test]
    fn reads_runs_from_saved_variables() -> TestResult {
        let source = r#"
WoWGuideMakerPathDB = {
["runs"] = {
{
["track"] = { 0.1, -714.6, -3967.7, 4, 1.1, -717.4, -3959.7, 1, },
["path"] = "Ratchet to Sen'jin",
["planned"] = 203,
["finished"] = 197.1,
["notes"] = { { ["t"] = 5.5, ["x"] = -1.5, ["y"] = 2, ["waypoint"] = 3, ["text"] = "rocks" }, },
},
},
}
"#;
        let runs = parse_runs(source)?;
        assert_eq!(runs.len(), 1);
        let run = &runs[0];
        assert_eq!(run.path, "Ratchet to Sen'jin");
        assert_eq!(run.finished, Some(197.1));
        assert_eq!(run.samples.len(), 2);
        assert!(run.samples[0].mounted && !run.samples[0].swimming);
        assert!(run.samples[1].swimming);
        assert_eq!(run.notes[0].text, "rocks");
        Ok(())
    }
}
