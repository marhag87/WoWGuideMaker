//! Ways of weighing travel, compared over whole routes (the player: "My intuition says that we
//! are travelling too much. Can we get some data on what happens if we tweak the travelling
//! costs?"). Plans every `plans/long/*.ron` under each [`variants`] entry (kinds of
//! [`planner::TravelCost`], and a few other options that keep the route close by) and writes
//! predicted time, travel, zone changes and more to `out/travel-costs.md`.
//!
//! Routes that stop short of their target (the planner ran dry: nothing worth doing within reach,
//! and nowhere to grind) aren't comparable by time; the summary adds up only the plans
//! every variant finished, and the time each variant took to the levels every one reached.
//!
//! An experiment, not a check: it asserts nothing. It needs a real dataset, best one with
//! navigation graphs, and each 1-60 plan takes minutes, so it is ignored by default:
//!
//! ```text
//! WGM_DATASET=out/dataset-nav.ron cargo test --release -p planner --test travel_costs -- --ignored --nocapture
//! ```
//!
//! `WGM_THREADS` plans that many at once (3 by default), each thread with its own copy of the
//! dataset. `WGM_PLANS` and `WGM_VARIANTS` (comma-separated plan file names and variant names)
//! pick some. `WGM_PLAN_DIR` plans another folder's plans (`plans` for the short ones; group
//! plans that start after others or apart are left out), and `WGM_REPORT` names the report
//! (`travel-costs.md` in `out/` by default).

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::create_dir_all;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::thread::Builder;
use std::thread::scope;
use std::time::Instant;

use model::Dataset;
use planner::PlanFile;
use planner::PlanOptions;
use planner::Strategy;
use planner::TravelCost;
use sim::Simulator;
use sim::Step;
use sim::StepReport;
use sim::TimeModel;
use sim::World;
use testresult::TestResult;

/// The levels the summary times every variant to.
const MARKS: [u8; 5] = [20, 30, 40, 50, 60];

/// A step with at least this much travel is a long trip.
const LONG_TRIP_SECONDS: f32 = 300.0;

/// What-if: travel in game takes this many times as long as predicted (getting lost, mobs on
/// the way, waiting for a boat). Each route's time with its travel scaled so.
const SLOWER_TRAVEL: f32 = 1.5;

/// One way of planning: a name, and what it changes in a plan's options.
struct Variant {
    name: &'static str,
    about: &'static str,
    change: fn(&mut PlanOptions),
}

/// The ways compared: today's first, then the player's three ideas (all travel costs more,
/// changing zones costs more, long trips cost more than their time), then others.
fn variants() -> Vec<Variant> {
    vec![
        // Each changes the defaults: since 2026-12-03 those count a step into another zone 2
        // minutes more.
        Variant {
            name: "today",
            about: "the current defaults (the zone sweep, zone +2 min)",
            change: |_| {},
        },
        Variant {
            name: "no zone cost",
            about: "travel counts as its time alone, as before 2026-12-03",
            change: |options| options.travel_cost = TravelCost::none(),
        },
        Variant {
            name: "travel x1.5",
            about: "every second travelled counts as 1.5",
            change: |options| options.travel_cost.factor = 1.5,
        },
        Variant {
            name: "travel x2",
            about: "every second travelled counts as 2",
            change: |options| options.travel_cost.factor = 2.0,
        },
        Variant {
            name: "zone +5 min",
            about: "a step that ends in another zone counts 5 minutes more",
            change: |options| options.travel_cost.zone_change = 300.0,
        },
        Variant {
            name: "long x2 at 10 min",
            about: "a step's travel t counts t x (1 + t / 10 min), and no zone cost",
            change: |options| {
                options.travel_cost.double_at = 600.0;
                options.travel_cost.zone_change = 0.0;
            },
        },
        Variant {
            name: "long x2 at 5 min",
            about: "a step's travel t counts t x (1 + t / 5 min), and no zone cost",
            change: |options| {
                options.travel_cost.double_at = 300.0;
                options.travel_cost.zone_change = 0.0;
            },
        },
        Variant {
            name: "ride +1 min",
            about: "each flight, boat or zeppelin counts a minute more",
            change: |options| options.travel_cost.ride = 60.0,
        },
        Variant {
            name: "wider nearby",
            about: "givers 150 s, work 200 s and turn-ins 240 s away count as nearby (90, 120, 150)",
            change: |options| {
                options.pickup_seconds = 150.0;
                options.work_travel_seconds = 200.0;
                options.turn_in_seconds = 240.0;
            },
        },
        Variant {
            name: "lower bar",
            about: "quests need 45% of grinding's XP per second, not 60%: more of those close by count",
            change: |options| options.min_efficiency = 0.45,
        },
        // Around the zone cost, after the player: "If we can cut the number of zone transfers
        // and keep the same time it's still worth it in my eyes. Staying in a zone for longer
        // feels better even if it's not faster".
        Variant {
            name: "zone +1 min",
            about: "a step that ends in another zone counts a minute more",
            change: |options| options.travel_cost.zone_change = 60.0,
        },
        Variant {
            name: "zone +3 min",
            about: "a step that ends in another zone counts 3 minutes more",
            change: |options| options.travel_cost.zone_change = 180.0,
        },
        Variant {
            name: "zone +4 min",
            about: "a step that ends in another zone counts 4 minutes more",
            change: |options| options.travel_cost.zone_change = 240.0,
        },
        Variant {
            name: "zone 2 + long 10",
            about: "zone +2 min and long x2 at 10 min together",
            change: |options| {
                options.travel_cost.zone_change = 120.0;
                options.travel_cost.double_at = 600.0;
            },
        },
        Variant {
            name: "zone 3 + long 10",
            about: "zone +3 min and long x2 at 10 min together",
            change: |options| {
                options.travel_cost.zone_change = 180.0;
                options.travel_cost.double_at = 600.0;
            },
        },
        // Not ways of weighing travel: rebuilding visits (the large neighbourhood search,
        // `PlanOptions::rebuild_passes`), one pass by default since 2026-12-08.
        Variant {
            name: "no rebuild",
            about: "no rebuilding of visits to zones the route comes back to, as before 2026-12-08",
            change: |options| options.rebuild_passes = 0,
        },
        Variant {
            name: "no town rebuild",
            about: "rebuilding visits to zones only, not visits to a town the route comes back to (`PlanOptions::rebuild_towns`)",
            change: |options| options.rebuild_towns = false,
        },
        Variant {
            name: "no camp rebuild",
            about: "rebuilding visits to zones and towns only, not visits to a camp the route comes back to (`PlanOptions::rebuild_camps`)",
            change: |options| options.rebuild_camps = false,
        },
        Variant {
            name: "hold hand-ins",
            about: "the zone sweep holds a hand-in while work is left in the zone, unless on the way to it (`Sweep::hold_hand_ins`)",
            change: |options| options.sweep.hold_hand_ins = true,
        },
        Variant {
            name: "rebuild x2",
            about: "two passes rebuilding visits",
            change: |options| options.rebuild_passes = 2,
        },
        // Nor these: what a return to a camp the route left counts when polishing
        // (`PlanOptions::revisit_seconds`), 2 minutes by default since 2026-12-11.
        Variant {
            name: "no camp weight",
            about: "a return to a camp counts its time alone, as before 2026-12-11",
            change: |options| options.revisit_seconds = 0.0,
        },
        Variant {
            name: "camp +4 min",
            about: "a return to a camp counts 4 minutes more",
            change: |options| options.revisit_seconds = 240.0,
        },
        // Not a way of weighing travel either: how the route is built (`PlanOptions::strategy`),
        // zone by zone by default since 2026-12-16. The player: "Assume you have to do every
        // single quest available to a character until the target level. Optimize for zone
        // efficiency".
        Variant {
            name: "greedy",
            about: "one step at a time, the work worth the most from where the route stands, as before 2026-12-16 (`Strategy::Greedy`)",
            change: |options| options.strategy = Strategy::Greedy,
        },
        Variant {
            name: "sweep no cut",
            about: "the zone sweep, every quest kept",
            change: |options| options.sweep.cut_bars = Vec::new(),
        },
        Variant {
            name: "sweep cut 0.9",
            about: "the zone sweep with a third cut, at 0.9 of the route's pace, as before 2026-12-16",
            change: |options| options.sweep.cut_bars = vec![0.5, 0.75, 0.9],
        },
        Variant {
            name: "sweep returns free",
            about: "the zone sweep, its polishing and its choice between routes counting a return to a zone as nothing more than its time (`Sweep::polish_seconds` 0)",
            change: |options| options.sweep.polish_seconds = 0.0,
        },
    ]
}

/// One route's numbers.
#[derive(Debug, Clone)]
struct Measure {
    plan: usize,
    variant: usize,
    /// Predicted seconds to the end of the route.
    seconds: f32,
    level: u8,
    quests: usize,
    /// Seconds spent travelling.
    travel: f32,
    /// Steps that end in another zone than the step before.
    zone_changes: usize,
    /// Zone changes back into a zone the route was in before.
    returns: usize,
    /// Returns to work at a camp the route left ([`planner::camp_returns`]).
    camp_returns: usize,
    zones: usize,
    /// Stays in a zone to work quests there ([`planner::work_stays`]): training trips and the
    /// like left out.
    stays: usize,
    /// Of those, stays in a zone the route worked in before.
    stay_returns: usize,
    /// Zones the route stayed in to work three times or more.
    crowded: usize,
    /// The most stays in one zone.
    most: usize,
    /// The stays, "Elwynn Forest 1-11 > Westfall 11-14".
    stay_list: String,
    long_trips: usize,
    rides: usize,
    hearths: usize,
    /// Seconds the planning took.
    planning: f32,
    /// Why planning stopped.
    stop: String,
    /// Seconds into the route each level was reached, by the main.
    reached: BTreeMap<u8, f32>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dataset_path() -> TestResult<PathBuf> {
    let path = std::env::var("WGM_DATASET")
        .map_err(|_| "set WGM_DATASET to a dataset from `wgm import --out` (see CLAUDE.md)")?;
    // Relative paths are relative to the workspace root, not this crate.
    Ok(root().join(path))
}

/// The comma-separated names in the environment variable `name`, if set.
fn picked(name: &str) -> Option<BTreeSet<String>> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .split(',')
            .map(|piece| piece.trim().to_owned())
            .filter(|piece| !piece.is_empty())
            .collect(),
    )
}

/// The folder of the plans compared: `plans/long/`, or `WGM_PLAN_DIR`.
fn plan_dir() -> PathBuf {
    root().join(std::env::var("WGM_PLAN_DIR").unwrap_or_else(|_| "plans/long".to_owned()))
}

/// The plan files compared, by name.
fn plan_names() -> TestResult<Vec<String>> {
    let only = picked("WGM_PLANS");
    let mut names: Vec<String> = read_dir(plan_dir())?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".ron"))
        .filter(|name| only.as_ref().is_none_or(|only| only.contains(name)))
        .collect();
    names.sort();
    Ok(names)
}

/// Plan `request` with its options changed by `variant`, and measure the route.
fn measure(
    world: &World<'_>,
    request: &PlanFile,
    variant: &Variant,
    plan: usize,
    index: usize,
) -> Result<Measure, String> {
    let mut options = request.options.clone();
    (variant.change)(&mut options);
    let simulator = Simulator::new(world, request.settings.clone(), TimeModel::default());
    let start = planner::start_state(world, &TimeModel::default(), request, &mut |file| {
        Err(format!(
            "{file}: plans that start after others aren't compared"
        ))
    })
    .map_err(|error| error.to_string())?;
    let began = Instant::now();
    let planned = planner::plan(&simulator, start.clone(), &options);
    let planning = began.elapsed().as_secs_f32();
    let zones = zone_runs(world.data, &planned.reports);
    let mut reached = BTreeMap::new();
    let mut level = start.main().level;
    for report in &planned.reports {
        while level < report.level {
            level += 1;
            reached.insert(level, report.time - start.time);
        }
    }
    let mut seen = BTreeSet::new();
    let returns = zones.iter().filter(|zone| !seen.insert(**zone)).count();
    let stays = planner::work_stays(world.data, &planned.reports);
    let mut entries: BTreeMap<model::UiMapId, usize> = BTreeMap::new();
    for stay in &stays {
        *entries.entry(stay.zone).or_default() += 1;
    }
    let stay_list = stays
        .iter()
        .map(|stay| {
            let name = world
                .data
                .zones
                .get(&stay.zone)
                .map_or("?", |zone| zone.name.as_str());
            let from = planned.reports[stay.first].level;
            let to = planned.reports[stay.last].level;
            if from == to {
                format!("{name} {from}")
            } else {
                format!("{name} {from}-{to}")
            }
        })
        .collect::<Vec<_>>()
        .join(" > ");
    Ok(Measure {
        plan,
        variant: index,
        seconds: planned.state.time - start.time,
        level: planned
            .state
            .members
            .iter()
            .map(|character| character.level)
            .min()
            .unwrap_or(1),
        quests: planned.state.main().completed.len() - start.main().completed.len(),
        travel: planned
            .reports
            .iter()
            .map(|report| report.travel_seconds)
            .sum(),
        zone_changes: zones.len().saturating_sub(1),
        returns,
        camp_returns: planner::camp_returns(&planned.reports),
        zones: seen.len(),
        stays: stays.len(),
        stay_returns: stays.len() - entries.len(),
        crowded: entries.values().filter(|count| **count >= 3).count(),
        most: entries.values().copied().max().unwrap_or(0),
        stay_list,
        long_trips: planned
            .reports
            .iter()
            .filter(|report| report.travel_seconds >= LONG_TRIP_SECONDS)
            .count(),
        rides: planned
            .reports
            .iter()
            .map(|report| report.rides.len())
            .sum(),
        hearths: planned
            .reports
            .iter()
            .filter(|report| matches!(report.step, Step::Hearth))
            .count(),
        planning,
        stop: format!("{:?}", planned.stop),
        reached,
    })
}

/// The zones the route ends its steps in, in order, a stay in one zone counted once.
fn zone_runs(data: &Dataset, reports: &[StepReport]) -> Vec<model::UiMapId> {
    let mut runs: Vec<model::UiMapId> = Vec::new();
    for report in reports {
        let Some((zone, ..)) = data.zone_at(&report.position) else {
            continue;
        };
        if runs.last() != Some(&zone.id) {
            runs.push(zone.id);
        }
    }
    runs
}

/// `seconds` as hours and minutes, "12:05".
fn clock(seconds: f32) -> String {
    let minutes = (seconds / 60.0).round();
    format!("{}:{:02}", (minutes / 60.0).floor(), minutes % 60.0)
}

/// `value` against `today` in percent, "+4.2%".
fn change(value: f32, today: f32) -> String {
    if today <= 0.0 {
        return "-".to_owned();
    }
    format!("{:+.1}%", (value / today - 1.0) * 100.0)
}

/// Totals of some measures, for the summary.
#[derive(Debug, Default, Clone, Copy)]
struct Sum {
    seconds: f32,
    travel: f32,
    zone_changes: usize,
    returns: usize,
    camp_returns: usize,
    stays: usize,
    stay_returns: usize,
    crowded: usize,
    most: usize,
    long_trips: usize,
    rides: usize,
    hearths: usize,
    quests: usize,
    planning: f32,
}

fn table_head(out: &mut String, first: &str) {
    let _ = writeln!(
        out,
        "| {first} | Time | vs today | if travel x{SLOWER_TRAVEL} | vs today | Travel | Travel % | Zone changes | Back to a zone | Back to a camp | Work stays | Back to work a zone | Zones worked 3+ times | Most stays in one | Trips >= 5 min | Rides | Hearths | Quests | Planning |"
    );
    let _ = writeln!(
        out,
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
}

/// A row of the table: `short` says how a route stopped short of its target.
fn table_row(out: &mut String, name: &str, sum: &Sum, today: &Sum, short: &str) {
    let slower = |sum: &Sum| sum.seconds + (SLOWER_TRAVEL - 1.0) * sum.travel;
    let _ = writeln!(
        out,
        "| {name}{short} | {} | {} | {} | {} | {} | {:.1}% | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {:.0} s |",
        clock(sum.seconds),
        change(sum.seconds, today.seconds),
        clock(slower(sum)),
        change(slower(sum), slower(today)),
        clock(sum.travel),
        100.0 * sum.travel / sum.seconds.max(1.0),
        sum.zone_changes,
        sum.returns,
        sum.camp_returns,
        sum.stays,
        sum.stay_returns,
        sum.crowded,
        sum.most,
        sum.long_trips,
        sum.rides,
        sum.hearths,
        sum.quests,
        sum.planning,
    );
}

fn sum_of<'a>(measures: impl Iterator<Item = &'a Measure>) -> Sum {
    let mut sum = Sum::default();
    for measure in measures {
        sum.seconds += measure.seconds;
        sum.travel += measure.travel;
        sum.zone_changes += measure.zone_changes;
        sum.returns += measure.returns;
        sum.camp_returns += measure.camp_returns;
        sum.stays += measure.stays;
        sum.stay_returns += measure.stay_returns;
        sum.crowded += measure.crowded;
        sum.most = sum.most.max(measure.most);
        sum.long_trips += measure.long_trips;
        sum.rides += measure.rides;
        sum.hearths += measure.hearths;
        sum.quests += measure.quests;
        sum.planning += measure.planning;
    }
    sum
}

#[test]
#[ignore = "needs WGM_DATASET (a real dataset, best with navigation graphs) and takes long; run with --ignored"]
fn compare_travel_costs() -> TestResult {
    let path = dataset_path()?;
    let mut names = plan_names()?;
    let mut requests: Vec<PlanFile> = Vec::new();
    names.retain(|name| {
        let request: PlanFile = match read_to_string(plan_dir().join(name))
            .map_err(|error| error.to_string())
            .and_then(|text| ron::from_str(&text).map_err(|error| error.to_string()))
        {
            Ok(request) => request,
            Err(error) => {
                eprintln!("{name}: {error}");
                return false;
            }
        };
        // A group's plan that starts after others or apart plans differently.
        if !request.after.is_empty() || request.split.is_some() {
            eprintln!("{name}: left out, it starts after other plans or apart");
            return false;
        }
        requests.push(request);
        true
    });
    let only = picked("WGM_VARIANTS");
    let variants: Vec<Variant> = variants()
        .into_iter()
        .filter(|variant| only.as_ref().is_none_or(|only| only.contains(variant.name)))
        .collect();
    let threads: usize = std::env::var("WGM_THREADS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);
    // Plans first, so each plan's variants finish together.
    let jobs: Vec<(usize, usize)> = (0..requests.len())
        .flat_map(|plan| (0..variants.len()).map(move |variant| (plan, variant)))
        .collect();
    eprintln!(
        "{} plans x {} variants on {threads} threads",
        requests.len(),
        variants.len()
    );
    let next = AtomicUsize::new(0);
    let (sender, receiver) = channel::<Result<Measure, String>>();
    let mut measures = Vec::new();
    let version = OnceLock::new();
    let began = Instant::now();
    scope(|scope| -> TestResult {
        for _ in 0..threads.min(jobs.len()).max(1) {
            let sender = sender.clone();
            let (path, next, jobs, requests, variants, version) =
                (&path, &next, &jobs, &requests, &variants, &version);
            Builder::new()
                .stack_size(16 << 20)
                .spawn_scoped(scope, move || {
                    // The dataset's graphs are shared by `Rc`: one copy per thread.
                    let data: Dataset = match read_to_string(path)
                        .map_err(|error| error.to_string())
                        .and_then(|text| ron::from_str(&text).map_err(|error| error.to_string()))
                    {
                        Ok(data) => data,
                        Err(error) => {
                            let _ = sender.send(Err(error));
                            return;
                        }
                    };
                    version.get_or_init(|| data.meta.version.clone());
                    let world = World::new(&data);
                    loop {
                        let job = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(plan, variant)) = jobs.get(job) else {
                            break;
                        };
                        let result =
                            measure(&world, &requests[plan], &variants[variant], plan, variant);
                        if sender.send(result).is_err() {
                            break;
                        }
                    }
                })?;
        }
        drop(sender);
        for result in &receiver {
            let measure = result?;
            eprintln!(
                "[{:>5.0} s] {} / {}: {} to level {}, travel {}, {} zone changes, {} work stays ({:.0} s planning)",
                began.elapsed().as_secs_f32(),
                names[measure.plan],
                variants[measure.variant].name,
                clock(measure.seconds),
                measure.level,
                clock(measure.travel),
                measure.zone_changes,
                measure.stays,
                measure.planning,
            );
            measures.push(measure);
        }
        Ok(())
    })?;
    let version = version.get().cloned().unwrap_or_default();
    measures.sort_by_key(|measure| (measure.plan, measure.variant));
    let targets: Vec<u8> = requests
        .iter()
        .map(|request| request.options.target_level)
        .collect();

    let mut out = String::new();
    let _ = writeln!(out, "# Travel costs compared\n");
    let _ = writeln!(
        out,
        "Dataset {} ({version}); {} plans, {} variants. Times are the simulator's predictions; \"if travel x{SLOWER_TRAVEL}\" is the same route with every second of travel taking {SLOWER_TRAVEL} times as long. Written by `crates/planner/tests/travel_costs.rs`.\n",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        requests.len(),
        variants.len()
    );
    let _ = writeln!(out, "## Variants\n");
    for variant in &variants {
        let _ = writeln!(out, "- **{}**: {}", variant.name, variant.about);
    }
    // Only the plans every variant finished add up comparably.
    let finished: Vec<usize> = (0..requests.len())
        .filter(|&plan| {
            (0..variants.len()).all(|variant| {
                measures.iter().any(|measure| {
                    measure.plan == plan
                        && measure.variant == variant
                        && measure.level >= targets[plan]
                })
            })
        })
        .collect();
    let _ = writeln!(out, "\n## The plans every variant finished\n");
    let left_out: Vec<&str> = (0..requests.len())
        .filter(|plan| !finished.contains(plan))
        .map(|plan| names[plan].as_str())
        .collect();
    if !left_out.is_empty() {
        let _ = writeln!(
            out,
            "Left out, a variant stopped short: {}.\n",
            left_out.join(", ")
        );
    }
    let together = |variant: usize| {
        sum_of(
            measures
                .iter()
                .filter(|measure| measure.variant == variant && finished.contains(&measure.plan)),
        )
    };
    if !finished.is_empty() {
        table_head(&mut out, "Variant");
        let today = together(0);
        for (index, variant) in variants.iter().enumerate() {
            table_row(&mut out, variant.name, &together(index), &today, "");
        }
    }
    // Every plan, as far as every variant got.
    let _ = writeln!(
        out,
        "\n## Time to each level\n\nAdded up over the plans every variant took that far (how many in brackets), against today.\n"
    );
    let marks: Vec<(u8, Vec<usize>)> = MARKS
        .iter()
        .map(|&mark| {
            let plans = (0..requests.len())
                .filter(|&plan| {
                    (0..variants.len()).all(|variant| {
                        measures.iter().any(|measure| {
                            measure.plan == plan
                                && measure.variant == variant
                                && measure.reached.contains_key(&mark)
                        })
                    })
                })
                .collect();
            (mark, plans)
        })
        .filter(|(_, plans): &(u8, Vec<usize>)| !plans.is_empty())
        .collect();
    let _ = writeln!(
        out,
        "| Variant | {} |",
        marks
            .iter()
            .map(|(mark, plans)| format!("Level {mark} ({})", plans.len()))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let _ = writeln!(out, "|---|{}", "---:|".repeat(marks.len()));
    let to_mark = |variant: usize, mark: u8, plans: &[usize]| -> f32 {
        measures
            .iter()
            .filter(|measure| measure.variant == variant && plans.contains(&measure.plan))
            .filter_map(|measure| measure.reached.get(&mark))
            .sum()
    };
    for (index, variant) in variants.iter().enumerate() {
        let cells: Vec<String> = marks
            .iter()
            .map(|(mark, plans)| {
                let time = to_mark(index, *mark, plans);
                format!(
                    "{} ({})",
                    clock(time),
                    change(time, to_mark(0, *mark, plans))
                )
            })
            .collect();
        let _ = writeln!(out, "| {} | {} |", variant.name, cells.join(" | "));
    }
    for (plan, name) in names.iter().enumerate() {
        let _ = writeln!(out, "\n## {name}\n");
        table_head(&mut out, "Variant");
        let of_plan = |index: usize| {
            measures
                .iter()
                .find(|measure| measure.plan == plan && measure.variant == index)
        };
        let Some(today) = of_plan(0).map(|measure| sum_of(std::iter::once(measure))) else {
            continue;
        };
        for (index, variant) in variants.iter().enumerate() {
            if let Some(measure) = of_plan(index) {
                let sum = sum_of(std::iter::once(measure));
                let short = if measure.level < targets[plan] {
                    format!(" (level {}, {})", measure.level, measure.stop)
                } else {
                    String::new()
                };
                table_row(&mut out, variant.name, &sum, &today, &short);
            }
        }
        let zones = of_plan(0).map_or(0, |measure| measure.zones);
        let _ = writeln!(out, "\nToday's route visits {zones} zones.");
        for (index, variant) in variants.iter().enumerate() {
            if let Some(measure) = of_plan(index) {
                let _ = writeln!(
                    out,
                    "\nWork stays, {}: {}.",
                    variant.name, measure.stay_list
                );
            }
        }
    }
    let target = root().join("out");
    create_dir_all(&target)?;
    let report = std::env::var("WGM_REPORT").unwrap_or_else(|_| "travel-costs.md".to_owned());
    write(target.join(report), &out)?;
    println!("{out}");
    Ok(())
}
