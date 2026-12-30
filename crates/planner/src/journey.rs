//! A group whose characters start apart, each in its own race's starting area (see
//! `docs/groups.md`, starting apart). Each levels alone at first, then the others run to one of
//! them and they go on together. Which level they meet at, and at whose place, is the planner's
//! choice: it tries them all and keeps the quickest that isn't dangerous. One player plays them
//! all, so the time apart counts for each character, one after the other.

use std::collections::BTreeSet;

use model::Faction;
use model::NpcId;
use model::Position;
use serde::Deserialize;
use serde::Serialize;
use sim::Settings;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::TimeModel;
use sim::World;

use crate::Plan;
use crate::PlanOptions;
use crate::Progress;
use crate::Stage;
use crate::StopReason;
use crate::plan;
use crate::plan_with_progress;

/// Where a split group's characters start, and when they may meet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split {
    /// Each character's own start, in the settings' order: its race's starting area.
    pub starts: Vec<Position>,
    /// The levels to try meeting at, everyone alone until then (1: at once).
    #[serde(default = "default_meet_levels")]
    pub levels: Vec<u8>,
}

impl Split {
    /// From these starts, meeting at the usual levels.
    pub fn new(starts: Vec<Position>) -> Self {
        Self {
            starts,
            levels: default_meet_levels(),
        }
    }
}

fn default_meet_levels() -> Vec<u8> {
    vec![1, 2, 4, 6, 8, 10]
}

/// Mobs this many levels above a runner, near its way to the meeting, make the way dangerous
/// **(verify)**: they see it coming and hit hard. The simulator doesn't fight them on the way
/// either ([`sim::simulator::DANGER_LEVELS`], the same).
pub const DANGER_LEVELS: u8 = sim::simulator::DANGER_LEVELS;
/// Near the way: at most this many yards off it.
const DANGER_YARDS: f32 = 20.0;
/// A way past this many such spawns is too dangerous to plan **(verify)**: a few strays near a
/// long run can be steered around, a road lined with them can't. Tauren Druid and Orc Rogue,
/// Mulgore to Durotar through the Barrens: about 45 at level 1 or 2, 20 at 6 or 8, 3 at 10.
pub const DANGER_SPAWNS: usize = 10;

/// A meeting the planner tried: at a level, at a character's place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meeting {
    pub level: u8,
    /// The character the others run to, where it is when it reaches the level.
    pub host: usize,
    pub place: Position,
    /// Seconds: everyone alone (one after the other), the runs to the meeting, and together to
    /// the target (planned quickly to compare; the chosen meeting's in full).
    pub alone: f32,
    pub run: f32,
    pub together: f32,
    /// Spawns of mobs `DANGER_LEVELS` above the runners near their ways.
    pub danger: usize,
    /// Which mobs, with their spawns near the way: the most first.
    pub dangers: Vec<(NpcId, usize)>,
    /// Why it couldn't be planned, if it couldn't.
    pub failed: Option<String>,
}

impl Meeting {
    pub fn seconds(&self) -> f32 {
        self.alone + self.run + self.together
    }

    pub fn safe(&self) -> bool {
        self.danger < DANGER_SPAWNS
    }
}

/// A split group's whole way: everyone alone, the meeting, then together.
#[derive(Debug, Clone)]
pub struct Journey {
    /// Each character alone, in the settings' order: its settings (its own start) and its route
    /// to the meeting. The others' routes end with the run to the host.
    pub alone: Vec<(Settings, Plan)>,
    /// The group from the meeting: its settings (starting at the meeting place, each character
    /// at its level there) and its route.
    pub together: (Settings, Plan),
    /// The chosen meeting, with its full plan's time together.
    pub meeting: Meeting,
    /// Every meeting tried, in order, each planned together quickly to compare (the chosen one
    /// too).
    pub tried: Vec<Meeting>,
}

impl Journey {
    /// Seconds in all: everyone alone, the runs, and together.
    pub fn seconds(&self) -> f32 {
        self.meeting.seconds()
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum JourneyError {
    #[error("{starts} starts for {characters} characters")]
    Starts { starts: usize, characters: usize },
    #[error("no meeting could be planned: {0}")]
    NoMeeting(String),
    /// A route given to [`replay_journey`] doesn't run: step `step` (from 1) of `part`.
    #[error("step {step} of {part} doesn't run: {error}")]
    Replay {
        part: String,
        step: usize,
        error: sim::StepError,
    },
}

/// Plan a split group's way to the target level: each alone from its own start, then the
/// meeting the planner finds quickest and safe, then together. `progress` hears how far it has
/// got: the meetings tried first, then the chosen one's full plan.
pub fn plan_journey(
    world: &World<'_>,
    model: &TimeModel,
    settings: &Settings,
    split: &Split,
    options: &PlanOptions,
    progress: &mut dyn FnMut(Progress),
) -> Result<Journey, JourneyError> {
    let members = &settings.members;
    if split.starts.len() != members.len() {
        return Err(JourneyError::Starts {
            starts: split.starts.len(),
            characters: members.len(),
        });
    }
    let target = options.target_level;
    let mut levels: Vec<u8> = split
        .levels
        .iter()
        .copied()
        .filter(|level| *level < target)
        .collect();
    levels.sort_unstable();
    levels.dedup();
    if levels.is_empty() {
        levels.push(1);
    }
    let highest = levels.last().copied().unwrap_or(1);

    // Everyone alone, from their own start, as far as the highest meeting level.
    let alone_settings = alone_settings(settings, split);
    let simulators: Vec<Simulator<'_>> = alone_settings
        .iter()
        .map(|settings| Simulator::new(world, settings.clone(), model.clone()))
        .collect();
    // Alone, group quests only when asked for alone: the group's "on" is for the group.
    let alone_options = PlanOptions {
        target_level: highest,
        group_quests: options.group_quests.filter(|on| !on),
        ..options.clone()
    };
    let characters = simulators.len() as f32;
    let alone_plans: Vec<Plan> = simulators
        .iter()
        .enumerate()
        .map(|(index, simulator)| {
            plan_with_progress(
                simulator,
                simulator.start(),
                &alone_options,
                &mut |inner: Progress| {
                    progress(Progress {
                        done: (index as f32 + inner.done) / characters * ALONE_SHARE,
                        ..inner
                    });
                },
            )
        })
        .collect();

    let faction = members.faction();
    let givers = quest_npcs(world);
    let quick = PlanOptions {
        improve_passes: 0,
        ..options.clone()
    };
    let of = levels.len() * members.len();
    let mut tried = Vec::with_capacity(of);
    let mut candidates = Vec::with_capacity(of);
    for &level in &levels {
        for host in 0..members.len() {
            progress(Progress {
                from_level: 1,
                to_level: target,
                level,
                stage: Stage::Meetings {
                    tried: u8::try_from(tried.len()).unwrap_or(u8::MAX),
                    of: u8::try_from(of).unwrap_or(u8::MAX),
                },
                done: ALONE_SHARE + tried.len() as f32 / of.max(1) as f32 * MEETINGS_SHARE,
            });
            let meeting = meet(
                world,
                &simulators,
                &alone_plans,
                level,
                host,
                (faction, &givers),
            );
            let (meeting, ends) = match meeting {
                Ok(found) => found,
                Err(failed) => {
                    tried.push(failed);
                    continue;
                }
            };
            let together = Simulator::new(
                world,
                together_settings(settings, &meeting, &ends),
                model.clone(),
            );
            let start = together.meet(&ends);
            let planned = plan(&together, start, &quick);
            let mut meeting = meeting;
            meeting.together = planned.state.time;
            if planned.stop != StopReason::TargetLevel {
                meeting.failed = Some(format!(
                    "together the plan stops short of level {target} ({:?})",
                    planned.stop
                ));
            }
            candidates.push((tried.len(), ends));
            tried.push(meeting);
        }
    }

    // The quickest planned meeting that is safe; the least dangerous when none is.
    let chosen = candidates
        .iter()
        .filter(|(index, _)| tried[*index].failed.is_none())
        .min_by(|(a, _), (b, _)| {
            let (a, b) = (&tried[*a], &tried[*b]);
            let risk = |meeting: &Meeting| {
                if meeting.safe() {
                    (false, 0)
                } else {
                    (true, meeting.danger)
                }
            };
            risk(a)
                .cmp(&risk(b))
                .then(a.seconds().total_cmp(&b.seconds()))
                .then(a.level.cmp(&b.level))
                .then(a.host.cmp(&b.host))
        })
        .map(|(index, ends)| (*index, ends.clone()));
    let Some((index, ends)) = chosen else {
        let why = tried
            .iter()
            .filter_map(|meeting| meeting.failed.clone())
            .next()
            .unwrap_or_else(|| "nothing to try".to_owned());
        return Err(JourneyError::NoMeeting(why));
    };

    // The chosen meeting in full, and everyone's way there.
    let mut meeting = tried[index].clone();
    let settings_together = together_settings(settings, &meeting, &ends);
    let together = Simulator::new(world, settings_together.clone(), model.clone());
    let start = together.meet(&ends);
    let together_plan = plan_with_progress(&together, start, options, &mut |inner: Progress| {
        progress(Progress {
            done: ALONE_SHARE + MEETINGS_SHARE + inner.done * (1.0 - ALONE_SHARE - MEETINGS_SHARE),
            ..inner
        });
    });
    meeting.together = together_plan.state.time;
    let mut alone = Vec::with_capacity(members.len());
    for (member, (simulator, planned)) in simulators.iter().zip(&alone_plans).enumerate() {
        let mut steps = prefix(simulator, planned, meeting.level)
            .map(|(steps, _)| steps)
            .unwrap_or_default();
        if member != meeting.host {
            steps.push(Step::GoTo(meeting.place));
        }
        let (state, reports) = simulator
            .run(&steps)
            .map_err(|(step, error)| JourneyError::NoMeeting(format!("step {step}: {error}")))?;
        alone.push((
            alone_settings[member].clone(),
            Plan {
                steps,
                reports,
                state,
                stop: StopReason::TargetLevel,
                improved_by: None,
            },
        ));
    }
    Ok(Journey {
        alone,
        together: (settings_together, together_plan),
        meeting,
        tried,
    })
}

/// A split group's journey again from its routes, as [`plan_journey`] planned them (a guide
/// shared from the web app): each character alone along its steps from its own start, then
/// the group from the meeting along its steps. The meetings are as they were tried: nothing is
/// planned. Fails when a step doesn't run, on a dataset other than the one it was planned with.
#[allow(clippy::too_many_arguments)]
pub fn replay_journey(
    world: &World<'_>,
    model: &TimeModel,
    settings: &Settings,
    split: &Split,
    alone: &[Vec<Step>],
    together: &[Step],
    meeting: Meeting,
    tried: Vec<Meeting>,
) -> Result<Journey, JourneyError> {
    let characters = settings.members.len();
    if split.starts.len() != characters || alone.len() != characters {
        return Err(JourneyError::Starts {
            starts: split.starts.len().min(alone.len()),
            characters,
        });
    }
    let mut parts = Vec::with_capacity(characters);
    let mut ends = Vec::with_capacity(characters);
    for (member, (settings, steps)) in alone_settings(settings, split)
        .into_iter()
        .zip(alone)
        .enumerate()
    {
        let simulator = Simulator::new(world, settings.clone(), model.clone());
        let (state, reports) =
            simulator
                .run(steps)
                .map_err(|(step, error)| JourneyError::Replay {
                    part: format!("character {} alone", member + 1),
                    step: step + 1,
                    error,
                })?;
        ends.push(state.clone());
        parts.push((
            settings,
            Plan {
                steps: steps.clone(),
                reports,
                state,
                stop: StopReason::TargetLevel,
                improved_by: None,
            },
        ));
    }
    let settings_together = together_settings(settings, &meeting, &ends);
    let simulator = Simulator::new(world, settings_together.clone(), model.clone());
    let start = simulator.meet(&ends);
    let (state, reports) = simulator
        .run_from(start, together)
        .map_err(|(step, error)| JourneyError::Replay {
            part: "the route together".to_owned(),
            step: step + 1,
            error,
        })?;
    Ok(Journey {
        alone: parts,
        together: (
            settings_together,
            Plan {
                steps: together.to_vec(),
                reports,
                state,
                stop: StopReason::TargetLevel,
                improved_by: None,
            },
        ),
        meeting,
        tried,
    })
}

/// Each character's settings alone: its own start, the group's dungeon runs.
fn alone_settings(settings: &Settings, split: &Split) -> Vec<Settings> {
    settings
        .members
        .iter()
        .zip(&split.starts)
        .map(|(member, start)| Settings {
            dungeon_runs: settings.dungeon_runs,
            auction_house: settings.auction_house,
            ..Settings::solo(member.clone(), *start)
        })
        .collect()
}

/// Share of the progress the meetings take, after the routes alone; the chosen meeting's full
/// plan takes the rest.
const MEETINGS_SHARE: f32 = 0.45;
/// Share of the progress everyone's routes alone take, first.
const ALONE_SHARE: f32 = 0.2;

/// Everyone at `level` alone, the others running to `host`: the meeting, and each character's
/// state when they are all there (the host's where it reached the level).
fn meet(
    world: &World<'_>,
    simulators: &[Simulator<'_>],
    plans: &[Plan],
    level: u8,
    host: usize,
    (faction, givers): (Faction, &BTreeSet<NpcId>),
) -> Result<(Meeting, Vec<State>), Meeting> {
    let mut meeting = Meeting {
        level,
        host,
        place: Position::new(model::MapId(0), 0.0, 0.0),
        alone: 0.0,
        run: 0.0,
        together: 0.0,
        danger: 0,
        dangers: Vec::new(),
        failed: None,
    };
    let mut prefixes = Vec::with_capacity(simulators.len());
    for (simulator, planned) in simulators.iter().zip(plans) {
        match prefix(simulator, planned, level) {
            Some(found) => prefixes.push(found),
            None => {
                meeting.failed = Some(format!(
                    "the {:?} doesn't reach level {level} alone",
                    simulator.settings().main().class
                ));
                return Err(meeting);
            }
        }
    }
    meeting.place = prefixes[host].1.position;
    meeting.alone = prefixes.iter().map(|(_, state)| state.time).sum();
    let mut ends = Vec::with_capacity(prefixes.len());
    let mut dangers = std::collections::BTreeMap::new();
    for (index, (_, state)) in prefixes.into_iter().enumerate() {
        if index == host {
            ends.push(state);
            continue;
        }
        let simulator = &simulators[index];
        let mut state = state;
        if let Some(route) = simulator.route(&state, &meeting.place) {
            let near = dangerous(
                world,
                faction,
                givers,
                &state.position,
                &route,
                state.main().level,
            );
            for (npc, spawns) in near {
                *dangers.entry(npc).or_insert(0) += spawns;
            }
        }
        match simulator.step(&mut state, &Step::GoTo(meeting.place)) {
            Ok(report) => meeting.run += report.seconds,
            Err(error) => {
                meeting.failed = Some(format!("can't run to the meeting: {error}"));
                return Err(meeting);
            }
        }
        ends.push(state);
    }
    meeting.danger = dangers.values().sum();
    meeting.dangers = dangers.into_iter().collect();
    meeting
        .dangers
        .sort_by(|(a, many), (b, more)| more.cmp(many).then(a.cmp(b)));
    Ok((meeting, ends))
}

/// The group's settings from the meeting: starting at its place, each character at the level
/// it is there.
fn together_settings(settings: &Settings, meeting: &Meeting, ends: &[State]) -> Settings {
    let members = settings
        .members
        .iter()
        .zip(ends)
        .map(|(member, end)| sim::Member {
            start_level: end.main().level,
            ..member.clone()
        })
        .collect();
    Settings {
        members: sim::Members::new(members).unwrap_or_else(|_| settings.members.clone()),
        start: meeting.place,
        dungeon_runs: settings.dungeon_runs,
        auction_house: settings.auction_house,
    }
}

/// A character's route alone up to `level`: the steps until it reaches the level, with the
/// training right there, and the state after them. `None` when it never does.
pub(crate) fn prefix(
    simulator: &Simulator<'_>,
    planned: &Plan,
    level: u8,
) -> Option<(Vec<Step>, State)> {
    let start = simulator.start();
    if start.main().level >= level {
        return Some((Vec::new(), start));
    }
    let reached = planned
        .reports
        .iter()
        .position(|report| report.level >= level)?;
    let end = reached + 1;
    let end = end + crate::improve::trailing_errands(&planned.steps[end..]);
    let steps = planned.steps[..end].to_vec();
    let (state, _) = simulator.run(&steps).ok()?;
    Some((steps, state))
}

/// NPCs that give or take quests: town folk, not mobs.
fn quest_npcs(world: &World<'_>) -> BTreeSet<NpcId> {
    world
        .data
        .quests
        .values()
        .flat_map(|quest| quest.starts.iter().chain(&quest.ends))
        .filter_map(|endpoint| match endpoint {
            model::Endpoint::Npc(npc) => Some(*npc),
            _ => None,
        })
        .collect()
}

/// Mobs `DANGER_LEVELS` or more above `level` within `DANGER_YARDS` of a route's runs, with
/// their spawns there: not friendly to the faction, no services, giving or taking no quests.
fn dangerous(
    world: &World<'_>,
    faction: Faction,
    givers: &BTreeSet<NpcId>,
    from: &Position,
    route: &travel::Route,
    level: u8,
) -> Vec<(NpcId, usize)> {
    let data = world.data;
    let mut runs = Vec::new();
    let mut at = *from;
    for leg in &route.legs {
        match leg {
            travel::Leg::Run { to } => {
                runs.push((at, *to));
                at = *to;
            }
            travel::Leg::Fly { to, .. } => {
                if let Some(node) = data.taxi_node(*to) {
                    at = node.position;
                }
            }
            travel::Leg::Transport { to, .. } | travel::Leg::Teleport { to, .. } => at = *to,
        }
    }
    // A box around the runs first: most spawns are nowhere near.
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for (a, b) in &runs {
        for point in [a, b] {
            low = [low[0].min(point.x), low[1].min(point.y)];
            high = [high[0].max(point.x), high[1].max(point.y)];
        }
    }
    let inside = |spawn: &Position| {
        spawn.x >= low[0] - DANGER_YARDS
            && spawn.x <= high[0] + DANGER_YARDS
            && spawn.y >= low[1] - DANGER_YARDS
            && spawn.y <= high[1] + DANGER_YARDS
    };
    let threshold = level.saturating_add(DANGER_LEVELS);
    data.npcs
        .values()
        .filter(|npc| {
            npc.level.min >= threshold
                && !npc.friendly_to.contains(&faction)
                && npc.services.is_empty()
                && !givers.contains(&npc.id)
        })
        .map(|npc| {
            let near = npc
                .spawns
                .iter()
                .filter(|spawn| {
                    inside(spawn)
                        && runs.iter().any(|(a, b)| {
                            crate::offset_along(a, b, spawn)
                                .is_some_and(|(offset, _)| offset <= DANGER_YARDS)
                        })
                })
                .count();
            (npc.id, near)
        })
        .filter(|(_, near)| *near > 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Race;
    use sim::Member;
    use sim::Members;
    use travel::FlightAccess;

    use testresult::TestResult;

    use super::*;

    fn member(class: Class) -> Member {
        Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 1,
            rested: 0,
        }
    }

    const ABBEY: Position = Position::new(MapId(0), 400.0, 400.0);
    const BROOKMERE: Position = Position::new(MapId(0), 1400.0, 300.0);

    /// A Warrior who starts at the abbey and a Mage who starts at Brookmere.
    fn apart() -> (Settings, Split) {
        let settings = Settings {
            members: Members::new(vec![member(Class::Warrior), member(Class::Mage)])
                .expect("one faction"),
            start: ABBEY,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let split = Split {
            starts: vec![ABBEY, BROOKMERE],
            levels: vec![1, 3],
        };
        (settings, split)
    }

    fn options() -> PlanOptions {
        PlanOptions {
            target_level: 5,
            class_quests: false,
            ..PlanOptions::default()
        }
    }

    #[test]
    fn meets_where_quickest_and_plans_everyone_to_the_target() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let model = TimeModel::default();
        let (settings, split) = apart();
        let mut stages = Vec::new();
        let journey = plan_journey(&world, &model, &settings, &split, &options(), &mut |p| {
            stages.push((p.stage, p.done));
        })?;

        // Every level with either character as the host.
        let tried: Vec<(u8, usize)> = journey
            .tried
            .iter()
            .map(|meeting| (meeting.level, meeting.host))
            .collect();
        assert_eq!(tried, vec![(1, 0), (1, 1), (3, 0), (3, 1)]);
        let has = |stage: Stage| stages.iter().any(|(seen, _)| *seen == stage);
        assert!(has(Stage::Meetings { tried: 0, of: 4 }));
        assert!(has(Stage::Planning));
        // Planning alone first, then the meetings, then the chosen one: always forward.
        assert!(
            stages
                .windows(2)
                .all(|pair| pair[0].1 <= pair[1].1 + 1e-6 && (0.0..=1.0).contains(&pair[1].1)),
            "{stages:?}"
        );
        assert!(matches!(stages.first(), Some((Stage::Planning, _))));

        // The quickest safe one, by the quick plans.
        let meeting = &journey.meeting;
        assert!(meeting.failed.is_none() && meeting.safe());
        let quickest = journey
            .tried
            .iter()
            .filter(|tried| tried.failed.is_none() && tried.safe())
            .min_by(|a, b| a.seconds().total_cmp(&b.seconds()))
            .ok_or("a meeting")?;
        assert_eq!(
            (quickest.level, quickest.host),
            (meeting.level, meeting.host)
        );

        // Meeting at level 1: nobody alone, the other runs to the host's start.
        let first = &journey.tried[0];
        assert_eq!(first.alone, 0.0);
        assert_eq!(first.place, ABBEY);
        assert!(first.run > 0.0);

        // Alone, the host ends where they meet; the other runs there last.
        for (number, (alone, planned)) in journey.alone.iter().enumerate() {
            assert_eq!(alone.members.len(), 1);
            assert_eq!(alone.start, split.starts[number]);
            assert!(planned.state.main().level >= meeting.level);
            assert_eq!(planned.state.position, meeting.place);
            let ran = planned.steps.last() == Some(&Step::GoTo(meeting.place));
            assert_eq!(ran, number != meeting.host, "character {number}");
        }
        let alone: f32 = journey
            .alone
            .iter()
            .map(|(_, planned)| planned.state.time)
            .sum();
        assert!((alone - meeting.alone - meeting.run).abs() < 1e-2);

        // Together from the meeting, everyone to the target.
        let (together, planned) = &journey.together;
        assert_eq!(together.start, meeting.place);
        assert_eq!(planned.stop, StopReason::TargetLevel);
        assert!(planned.state.members.iter().all(|member| member.level >= 5));
        assert!((journey.seconds() - alone - planned.state.time).abs() < 1e-2);
        Ok(())
    }

    #[test]
    fn journeys_are_deterministic() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let model = TimeModel::default();
        let (settings, split) = apart();
        let first = plan_journey(&world, &model, &settings, &split, &options(), &mut |_| {})?;
        let second = plan_journey(&world, &model, &settings, &split, &options(), &mut |_| {})?;
        assert_eq!(first.tried, second.tried);
        assert_eq!(first.together.1.steps, second.together.1.steps);
        Ok(())
    }

    #[test]
    fn a_journey_replays_from_its_routes() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let model = TimeModel::default();
        let (settings, split) = apart();
        let planned = plan_journey(&world, &model, &settings, &split, &options(), &mut |_| {})?;
        let alone: Vec<Vec<Step>> = planned
            .alone
            .iter()
            .map(|(_, plan)| plan.steps.clone())
            .collect();
        let together = &planned.together.1.steps;
        let replayed = replay_journey(
            &world,
            &model,
            &settings,
            &split,
            &alone,
            together,
            planned.meeting.clone(),
            planned.tried.clone(),
        )?;
        for ((settings, plan), (again, replan)) in planned.alone.iter().zip(&replayed.alone) {
            assert_eq!(settings, again);
            assert_eq!(plan.reports, replan.reports);
            assert_eq!(plan.state, replan.state);
        }
        assert_eq!(planned.together.0, replayed.together.0);
        assert_eq!(planned.together.1.reports, replayed.together.1.reports);
        assert_eq!(planned.meeting, replayed.meeting);
        assert_eq!(planned.tried, replayed.tried);

        // A step that doesn't run says which, and where.
        let mut broken = together.clone();
        broken.insert(0, Step::TurnIn(model::QuestId(1)));
        let failed = replay_journey(
            &world,
            &model,
            &settings,
            &split,
            &alone,
            &broken,
            planned.meeting.clone(),
            planned.tried.clone(),
        );
        assert!(
            matches!(&failed, Err(JourneyError::Replay { part, step: 1, .. }) if part == "the route together"),
            "{failed:?}"
        );
        Ok(())
    }

    #[test]
    fn a_start_is_needed_for_everyone() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let (settings, mut split) = apart();
        split.starts.pop();
        let planned = plan_journey(
            &world,
            &TimeModel::default(),
            &settings,
            &split,
            &options(),
            &mut |_| {},
        );
        assert_eq!(
            planned.err(),
            Some(JourneyError::Starts {
                starts: 1,
                characters: 2
            })
        );
    }

    #[test]
    fn mobs_far_above_the_runner_near_the_way_are_dangerous() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let givers = quest_npcs(&world);
        // Past the Murk Fin Oracles (level 6): two of the three spawns are near the way.
        let from = Position::new(MapId(0), 1600.0, 500.0);
        let route = travel::Route {
            seconds: 20.0,
            legs: vec![travel::Leg::Run {
                to: Position::new(MapId(0), 1700.0, 600.0),
            }],
            straight: Vec::new(),
        };
        let danger = |level| dangerous(&world, Faction::Alliance, &givers, &from, &route, level);
        assert_eq!(danger(1), vec![(NpcId(90123), 2)]);
        // The Murk Fins themselves (4-5) are too low to count, and at 2 the Oracles are too.
        assert_eq!(danger(2), Vec::new());
        // Town folk count for nothing, however high: they give quests or serve.
        let town = travel::Route {
            seconds: 20.0,
            legs: vec![travel::Leg::Run { to: BROOKMERE }],
            straight: Vec::new(),
        };
        assert_eq!(
            dangerous(&world, Faction::Alliance, &givers, &ABBEY, &town, 1),
            Vec::new()
        );
    }
}
