//! `wgm rxp`: follow RestedXP's guides with the simulator, step by step as their addon shows
//! them, and print how long they take by our time model: for the character and start of a
//! plan file, to set beside our plan of it.
//!
//! A step is shown, or skipped, as the addon decides on a fresh solo character of Forever
//! (content phase 5, no dungeons, no group quests, not hardcore), and as the character's quests
//! and level stand when it comes up (`.isOnQuest`, `.xp <25,1`). Its quests are taken, worked
//! and handed in as it says; the objectives it names (`.complete 123,2`) alone. What the guides
//! leave to the player is done where it is needed: objectives a hand-in still lacks (killed
//! along the way, in the guide), grinding to a quest's level, grinding to the plan's level
//! after the last guide. What can't be done is skipped and counted. Travel is ours: the guides'
//! waypoints aren't followed.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt::Write as _;
use std::fs::read_dir;
use std::fs::read_to_string;
use std::fs::write;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use model::Dataset;
use model::MapId;
use model::NpcId;
use model::Objective;
use model::Position;
use model::Quest;
use model::QuestId;
use model::Rank;
use model::UiMapId;
use planner::PlanFile;
use planner::reference::level_times;
use sim::RouteFile;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepError;
use sim::StepReport;
use sim::TimeModel;
use sim::World;

use crate::rxp::Element;
use crate::rxp::Guide;
use crate::rxp::GuideStep;
use crate::rxp::Who;
use crate::rxp::parse;
use crate::rxp::split_gate;
use crate::simulate::clock;
use crate::simulate::describe;
use crate::simulate::load_dataset;
use crate::simulate::write_reports;

/// Forever's content phase, as RestedXP's addon sets it there.
const PHASE: u32 = 5;
/// How far from a guide's waypoint an NPC it doesn't name may stand, in yards.
const NEAR_YARDS: f32 = 40.0;
/// How many of the slowest quests the summary lists.
const SLOWEST_SHOWN: usize = 12;
/// How many includes deep a guide is followed (`#include` in an included guide).
const MAX_INCLUDES: u8 = 3;
/// How far from the guide's waypoint, or where the character stands, mobs to grind may be,
/// in yards: the simulator's own choice looks at camps of a few spawns, which the starting
/// areas' scattered mobs aren't.
const NEARBY_YARDS: f32 = 600.0;
/// Camps tried for each level ground, the quickest the simulator estimates: as many as our
/// planner tries.
const GRIND_TRIALS: usize = 3;

#[derive(Debug, Args)]
pub struct RxpArgs {
    /// Dataset from `wgm import` (RON); one with navigation graphs travels over the terrain.
    #[arg(long)]
    dataset: PathBuf,
    /// Plan file whose character, start and level to reach the guides are followed for (the
    /// ones in `plans/long/`).
    #[arg(long)]
    plan: PathBuf,
    /// RestedXP guide files (.lua), or folders of them: the RXPGuides addon's
    /// `Guides/forever` folder for 1-22, and RestedXP's Forever guides for 22-60.
    #[arg(long, required = true)]
    guides: Vec<PathBuf>,
    /// The guide to begin with, `group\name` or a name; by default the one the addon picks
    /// for the character (`#defaultfor`).
    #[arg(long)]
    start: Option<String>,
    /// Write every step the simulator took, and every one skipped and why, to this file.
    #[arg(long)]
    log: Option<PathBuf>,
    /// Our route for the same plan file (`wgm plan --out`), replayed and set beside the
    /// guides.
    #[arg(long)]
    route: Option<PathBuf>,
    /// Write every step's report here (RON), as `wgm simulate --reports` does for a route.
    #[arg(long)]
    reports: Option<PathBuf>,
}

pub fn run(args: RxpArgs) -> Result<(), Box<dyn Error>> {
    let dataset = load_dataset(&args.dataset)?;
    let request: PlanFile = ron::from_str(&read_to_string(&args.plan)?)?;
    let main = request.settings.main();
    let who = Who::new(main.race, main.class);
    let mut guides = Vec::new();
    for path in &args.guides {
        read_guides(path, &mut guides)?;
    }
    let first = match &args.start {
        Some(key) => find_guide(&guides, key, "", &who),
        None => default_guide(&guides, &who),
    }
    .ok_or("no guide to begin with: name one with --start")?;

    let world = World::new(&dataset);
    let simulator = Simulator::new(&world, request.settings.clone(), TimeModel::default());
    let mut runner = Runner::new(
        &dataset,
        &simulator,
        &guides,
        who,
        request.options.target_level,
    );
    let mut seen = BTreeSet::new();
    let mut current = Some(first);
    while let Some(index) = current {
        if !seen.insert(index) || runner.reached() {
            break;
        }
        let guide = &guides[index];
        runner.follow(guide);
        current = next_guide(&guides, guide, &runner.who);
    }
    let target = runner.target;
    runner.grind(target, "grinding after the last guide", None);
    let ours = match &args.route {
        Some(path) => {
            let route: RouteFile = ron::from_str(&read_to_string(path)?)?;
            let (state, reports) = simulator
                .run(&route.steps)
                .map_err(|(index, error)| format!("our route's step {}: {error}", index + 1))?;
            Some(Totals::new(&state, &reports, main.start_level))
        }
        None => None,
    };
    print!(
        "{}",
        runner.summary(&request.name, main.start_level, ours.as_ref())
    );
    if let Some(path) = &args.log {
        write(path, &runner.log)?;
    }
    if let Some(path) = &args.reports {
        write_reports(path, &runner.reports)?;
    }
    Ok(())
}

/// What a route came to: its time, levels, quests, where its XP came from.
struct Totals {
    time: f32,
    level: u8,
    quests: usize,
    levels: BTreeMap<u8, f32>,
    /// XP from hand-ins, from the kills of quests' work, from fights on the way, from
    /// grinding.
    xp: [u32; 4],
    travel: f32,
    grinding: f32,
}

impl Totals {
    fn new(state: &State, reports: &[StepReport], start_level: u8) -> Totals {
        let mut xp = [0; 4];
        let mut travel = 0.0;
        let mut grinding = 0.0;
        for report in reports {
            let own = report.xp_gained.saturating_sub(report.fought_xp);
            match report.step.inner() {
                Step::TurnIn(_) => xp[0] += own,
                Step::Grind(..) => {
                    xp[3] += own;
                    grinding += report.seconds;
                }
                _ => xp[1] += own,
            }
            xp[2] += report.fought_xp;
            travel += report.travel_seconds;
        }
        Totals {
            time: state.time,
            level: state.main().level,
            quests: state.main().completed.len(),
            levels: level_times(start_level, reports),
            xp,
            travel,
            grinding,
        }
    }
}

/// Read the guides of a file, or of every `.lua` file in a folder (in name order).
fn read_guides(path: &Path, guides: &mut Vec<Guide>) -> Result<(), Box<dyn Error>> {
    if path.is_dir() {
        let mut files: Vec<PathBuf> = read_dir(path)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|file| file.extension().is_some_and(|extension| extension == "lua"))
            .collect();
        files.sort();
        for file in files {
            read_guides(&file, guides)?;
        }
        return Ok(());
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    guides.extend(parse(&String::from_utf8_lossy(&bytes)));
    Ok(())
}

/// The guide the addon begins with for the character: one whose `#defaultfor` names it, the
/// lowest levels first.
fn default_guide(guides: &[Guide], who: &Who) -> Option<usize> {
    guides
        .iter()
        .enumerate()
        .filter(|(_, guide)| {
            guide.gate.holds(who)
                && guide
                    .default_for
                    .as_ref()
                    .is_some_and(|gate| gate.holds(who))
        })
        .min_by_key(|(index, guide)| (first_level(&guide.name), *index))
        .map(|(index, _)| index)
}

/// The first number of a guide's name: 1 for "1-6 Durotar".
fn first_level(name: &str) -> u32 {
    name.split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())
        .and_then(|part| part.parse().ok())
        .unwrap_or(u32::MAX)
}

/// A guide by `group\name`, or by name in `group`, that is for the character.
fn find_guide(guides: &[Guide], key: &str, group: &str, who: &Who) -> Option<usize> {
    let (group, name) = key.rsplit_once('\\').unwrap_or((group, key));
    guides.iter().position(|guide| {
        guide.name == name && (group.is_empty() || guide.group == group) && guide.gate.holds(who)
    })
}

/// The guide after `guide`: the first choice of the first `#next` line for the character
/// that there is.
fn next_guide(guides: &[Guide], guide: &Guide, who: &Who) -> Option<usize> {
    guide
        .next
        .iter()
        .filter(|(_, gate)| gate.holds(who))
        .flat_map(|(names, _)| names)
        .find_map(|name| find_guide(guides, name, &guide.group, who))
}

/// Follows guides with the simulator.
struct Runner<'a> {
    data: &'a Dataset,
    simulator: &'a Simulator<'a>,
    state: State,
    who: Who,
    target: u8,
    reports: Vec<StepReport>,
    log: String,
    /// The guides followed: name, when begun and at what level.
    followed: Vec<(String, f32, u8)>,
    /// What the guides leave to the player, done where it is needed: how often, how long.
    extra: BTreeMap<&'static str, (u32, f32)>,
    /// What couldn't be done, by what and why: how often.
    missed: BTreeMap<String, u32>,
    /// NPCs by name, lower case.
    names: BTreeMap<String, Vec<NpcId>>,
    /// Every guide read, for those a guide includes.
    guides: &'a [Guide],
    /// Steps of the guide whose work is done along the way to later ones (`#completewith`),
    /// and the step it is done by: `next`, or a label.
    along: Vec<(&'a GuideStep, &'a str)>,
}

/// What a step of a guide names, for the NPCs and mobs it leaves unnamed.
struct Place {
    /// Its last waypoint: where it is done.
    at: Option<Position>,
    /// The mobs it names (`.mob`), lower case.
    mobs: Vec<String>,
    /// The NPCs it targets (`.target`), lower case.
    targets: Vec<String>,
}

impl<'a> Runner<'a> {
    fn new(
        data: &'a Dataset,
        simulator: &'a Simulator<'a>,
        guides: &'a [Guide],
        who: Who,
        target: u8,
    ) -> Runner<'a> {
        let mut names: BTreeMap<String, Vec<NpcId>> = BTreeMap::new();
        for npc in data.npcs.values() {
            names
                .entry(npc.name.to_lowercase())
                .or_default()
                .push(npc.id);
        }
        Runner {
            data,
            simulator,
            state: simulator.start(),
            who,
            target,
            reports: Vec::new(),
            log: String::new(),
            followed: Vec::new(),
            extra: BTreeMap::new(),
            missed: BTreeMap::new(),
            names,
            guides,
            along: Vec::new(),
        }
    }

    fn level(&self) -> u8 {
        self.state.main().level
    }

    fn reached(&self) -> bool {
        self.level() >= self.target
    }

    fn follow(&mut self, guide: &'a Guide) {
        let _ = writeln!(
            self.log,
            "== {} ({}) at {}, level {}",
            guide.name,
            guide.group,
            clock(self.state.time),
            self.level()
        );
        self.followed
            .push((guide.name.clone(), self.state.time, self.level()));
        self.follow_steps(&guide.steps, &guide.group, 0);
        self.catch_up();
    }

    /// Follow a guide's steps, or the part of one another includes (`#include`), `depth`
    /// includes deep.
    fn follow_steps(&mut self, steps: &'a [GuideStep], group: &str, depth: u8) {
        for step in steps {
            if self.reached() {
                return;
            }
            if !self.shown(step) {
                continue;
            }
            if let Some(key) = step.tag("include") {
                match self.included(key, group) {
                    Some((steps, group)) if depth < MAX_INCLUDES => {
                        let _ = writeln!(self.log, "-- {key}");
                        self.follow_steps(steps, group, depth + 1);
                    }
                    _ => self.miss_because("include", "NoGuide"),
                }
                continue;
            }
            // What was to be done along the way to this step is done by the time it comes up:
            // its hand-in may wait for it (`.isQuestComplete`).
            let label = step.tag("label");
            let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.along)
                .into_iter()
                .partition(|(_, until)| *until == "next" || Some(*until) == label);
            self.along = waiting;
            for (earlier, _) in due {
                self.step(earlier, Part::Work);
            }
            match step.tag("completewith") {
                Some(until) => {
                    self.step(step, Part::Errands);
                    self.along.push((step, until));
                }
                None => self.step(step, Part::All),
            }
        }
    }

    /// The steps `#include group\name` names, or `group\name@from-to` from the step labelled
    /// `from` to the one labelled `to`, and their guide's group.
    fn included(&self, key: &str, group: &str) -> Option<(&'a [GuideStep], &'a str)> {
        let (key, range) = match key.split_once('@') {
            Some((key, range)) => (key, Some(range)),
            None => (key, None),
        };
        let index = find_guide(self.guides, key, group, &self.who)?;
        let guide = &self.guides[index];
        let steps = guide.steps.as_slice();
        let Some((from, to)) = range.and_then(|range| range.split_once('-')) else {
            return Some((steps, &guide.group));
        };
        let start = steps
            .iter()
            .position(|step| step.tag("label") == Some(from))?;
        let end = steps
            .iter()
            .rposition(|step| step.tag("label") == Some(to))?;
        Some((steps.get(start..=end)?, &guide.group))
    }

    /// Do now what was to be done along the way to later steps: before grinding, which the
    /// guide means to be done with it (kill these on the way, then grind to 2).
    fn catch_up(&mut self) {
        for (earlier, _) in std::mem::take(&mut self.along) {
            self.step(earlier, Part::Work);
        }
    }

    /// Do one step of a guide, or part of it; shown by the addon ([`Runner::shown`]).
    fn step(&mut self, step: &'a GuideStep, part: Part) {
        let elements: Vec<&Element> = step
            .elements
            .iter()
            .filter(|element| element.gate.holds(&self.who))
            .collect();
        // Group quests are left out alone, and dungeons on a guide without them.
        let skipped = elements.iter().any(|element| {
            element.command == "group"
                || (element.command == "dungeon"
                    && !element.args.first().is_some_and(|arg| arg.starts_with('!')))
        });
        if skipped {
            return;
        }
        if let Some(unmet) = elements.iter().find(|element| !self.holds(element)) {
            self.log_hidden(unmet, &elements);
            return;
        }
        let place = self.place(&elements);
        let mut worked = BTreeSet::new();
        let mut trained = false;
        for element in &elements {
            let errand = matches!(
                element.command.as_str(),
                "home" | "hs" | "fp" | "train" | "trainer"
            );
            let wanted = match part {
                Part::All => true,
                Part::Errands => errand,
                Part::Work => !errand,
            };
            if !wanted {
                continue;
            }
            match element.command.as_str() {
                "accept" => {
                    if let Some(id) = element.number(0) {
                        self.accept(QuestId(id));
                    }
                }
                "turnin" => {
                    if let Some(id) = element.number(0) {
                        self.turn_in(QuestId(id));
                    }
                }
                "complete" | "collect" => {
                    // `.collect item,count,quest,objective` counts for a quest in the log.
                    let (quest, objective) = match element.command.as_str() {
                        "complete" => (element.number(0), element.number(1)),
                        _ => (element.number(2), element.number(3)),
                    };
                    let Some(id) = quest.map(QuestId) else {
                        continue;
                    };
                    if element.command == "collect" && !self.active(id) {
                        continue;
                    }
                    if worked.insert(id) {
                        let numbers: Vec<u32> = elements
                            .iter()
                            .filter(|other| other.command == "complete")
                            .filter(|other| other.number(0) == Some(id.0))
                            .filter_map(|other| other.number(1))
                            .chain(objective.filter(|_| element.command == "collect"))
                            .collect();
                        self.complete(id, &numbers, step, &place);
                    }
                }
                "abandon" => {
                    if let Some(id) = element.number(0) {
                        let id = QuestId(id);
                        if self.active(id) {
                            self.try_step(Step::Abandon(id), "abandon");
                        }
                    }
                }
                "home" => self.at_npc(&place, Step::SetHearth, "set the hearth"),
                "hs" => self.try_step(Step::Hearth, "hearth"),
                "fp" => self.at_npc(&place, Step::FlightPath, "get a flight path"),
                "train" | "trainer" if !trained => {
                    trained = true;
                    self.at_npc(&place, Step::Train, "train");
                }
                _ => {}
            }
        }
        if part != Part::Errands {
            for element in elements.iter().filter(|element| is_grind(element)) {
                if let Some((level, xp)) = element.args.first().and_then(|arg| level_spec(arg)) {
                    let level = grind_level(level, xp);
                    self.grind(level, "grinding the guides ask for", place.at);
                }
            }
        }
    }

    /// Note a step with quests to take or hand in that a condition hides.
    fn log_hidden(&mut self, unmet: &Element, elements: &[&Element]) {
        let quests: Vec<String> = elements
            .iter()
            .filter(|element| matches!(element.command.as_str(), "accept" | "turnin"))
            .filter_map(|element| {
                let id = QuestId(element.number(0)?);
                Some(format!("{} {}", element.command, self.quest_name(id)))
            })
            .collect();
        if !quests.is_empty() {
            let _ = writeln!(
                self.log,
                "           not shown, .{} {}: {}",
                unmet.command,
                unmet.args.join(","),
                quests.join(", ")
            );
        }
    }

    /// A quest's id and name, for the log.
    /// How many of an item the character has: those a quest in the log has collected, or
    /// any number of one held (the simulator keeps which, not how many).
    fn item_count(&self, item: model::ItemId) -> f32 {
        let main = self.state.main();
        if main.held.contains(&item) {
            return f32::MAX;
        }
        main.log
            .iter()
            .filter_map(|active| {
                let quest = self.data.quest(active.id)?;
                Some(
                    quest
                        .objectives
                        .iter()
                        .zip(&active.progress)
                        .filter(|(objective, _)| {
                            matches!(objective, Objective::Collect { item: wanted, .. } if *wanted == item)
                        })
                        .map(|(_, progress)| *progress)
                        .sum::<f32>(),
                )
            })
            .sum()
    }

    fn quest_name(&self, id: QuestId) -> String {
        match self.data.quest(id) {
            Some(quest) => format!("{} {}", id.0, quest.name),
            None => format!("{} (not in the dataset)", id.0),
        }
    }

    /// Whether the addon shows a step on a fresh solo character of Forever, whatever the
    /// character has done: its gate, and its tags for game versions and content phases.
    fn shown(&self, step: &GuideStep) -> bool {
        if !step.gate.holds(&self.who) {
            return false;
        }
        step.tags.iter().all(|(tag, value)| {
            let (value, gate) = split_gate(value);
            if !gate.holds(&self.who) {
                return true;
            }
            match tag.as_str() {
                "hardcore" | "hardcoreserver" | "som" => false,
                "phase" => phase_holds(value),
                "season" => value
                    .split([',', ';', ' '])
                    .any(|season| season.trim() == "0"),
                "xprate" => xp_rate_holds(value),
                _ => true,
            }
        })
    }

    /// Whether an element that is a condition holds as the character stands; other elements
    /// do.
    fn holds(&self, element: &Element) -> bool {
        let quests = || {
            element
                .args
                .iter()
                .filter_map(|arg| arg.parse().ok())
                .map(QuestId)
        };
        match element.command.as_str() {
            "isOnQuest" => quests().any(|id| self.active(id)),
            "isNotOnQuest" => !quests().any(|id| self.active(id)),
            "isQuestTurnedIn" => quests().any(|id| self.done(id)),
            "isQuestComplete" => quests().any(|id| self.ready(id)),
            "isQuestNotComplete" => !quests().any(|id| self.ready(id)),
            "isQuestAvailable" => quests().any(|id| !self.active(id) && !self.done(id)),
            "maxlevel" => element
                .number(0)
                .is_none_or(|level| u32::from(self.level()) <= level),
            "itemcount" => {
                let Some(item) = element.number(0) else {
                    return true;
                };
                let spec = element.args.get(1).map_or("", String::as_str);
                let fewer = spec.starts_with('<');
                let count = spec
                    .trim_start_matches(['<', '>', '='])
                    .trim()
                    .parse::<f32>()
                    .unwrap_or(1.0);
                // Progress is counted in fractions of kills: as the simulator's done.
                let enough = self.item_count(model::ItemId(item)) + 0.01 >= count;
                enough != fewer
            }
            "xp" => {
                let Some(arg) = element.args.first() else {
                    return true;
                };
                let Some((level, xp)) = level_spec(arg) else {
                    return true;
                };
                if arg.starts_with('<') {
                    // Shown from that level on.
                    self.reached_xp(level, xp)
                } else if is_grind(element) {
                    true
                } else {
                    // Shown below it.
                    !self.reached_xp(level, xp)
                }
            }
            _ => true,
        }
    }

    fn active(&self, id: QuestId) -> bool {
        self.state.main().has(id)
    }

    fn done(&self, id: QuestId) -> bool {
        self.state.main().completed.contains(&id)
    }

    fn ready(&self, id: QuestId) -> bool {
        self.active(id) && self.simulator.is_complete(&self.state, id)
    }

    /// Whether the character is at `level` and `xp` into it, as the addon's `.xp` reads them:
    /// `xp` at least 1 is points, below 1 a share of the level, below 0 points short of it.
    fn reached_xp(&self, level: u8, xp: f32) -> bool {
        let character = self.state.main();
        let needed = sim::xp::to_next_level(character.level).unwrap_or(u32::MAX) as f32;
        let have = character.xp as f32;
        if xp < 0.0 {
            character.level >= level || (character.level + 1 == level && have >= needed + xp)
        } else if xp >= 1.0 {
            character.level > level || (character.level == level && have >= xp)
        } else {
            character.level > level || (character.level == level && have >= needed * xp)
        }
    }

    /// Where a step is done and whom it names.
    fn place(&self, elements: &[&Element]) -> Place {
        let names = |command: &str| -> Vec<String> {
            elements
                .iter()
                .filter(|element| element.command == command)
                .flat_map(|element| &element.args)
                .map(|name| mob_name(name))
                .filter(|name| !name.is_empty())
                .collect()
        };
        Place {
            at: elements
                .iter()
                .filter(|element| element.command == "goto")
                .filter_map(|element| self.waypoint(element))
                .next_back(),
            mobs: names("mob"),
            targets: names("target"),
        }
    }

    /// A `.goto`'s position: `uiMap/map,y,x` in world coordinates, or `zone,x,y` in a zone
    /// map's percentages (the zone by its map id or name).
    fn waypoint(&self, element: &Element) -> Option<Position> {
        let zone = element.args.first()?;
        let first = lenient_number(element.args.get(1)?)?;
        let second = lenient_number(element.args.get(2)?)?;
        if let Some((_, map)) = zone.split_once('/') {
            return Some(Position::new(
                MapId(map.trim().parse().ok()?),
                second,
                first,
            ));
        }
        let zone = match zone.parse() {
            Ok(id) => self.data.zones.get(&UiMapId(id)),
            Err(_) => self
                .data
                .zones
                .values()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(zone)),
        }?;
        Some(zone.world(first, second))
    }

    fn accept(&mut self, id: QuestId) {
        match self.attempt(&Step::Accept(id)) {
            Ok(report) => self.record(report),
            Err(StepError::AlreadyActive(_) | StepError::AlreadyDone(_)) => {}
            Err(StepError::LevelTooLow { needed, .. }) => {
                self.grind(needed, "grinding to a quest's level", None);
                if self.level() >= needed {
                    self.try_step(Step::Accept(id), "accept");
                }
            }
            Err(error) => self.miss("accept", &error),
        }
    }

    /// Take a quest the guide works or hands in without taking it: one started by an item it
    /// uses (`.use`), a step of another quest. Whether it is in the log after.
    fn taken(&mut self, id: QuestId, what: &str) -> bool {
        if self.active(id) {
            return true;
        }
        match self.attempt(&Step::Accept(id)) {
            Ok(report) => {
                self.record(report);
                true
            }
            Err(error) => {
                self.miss(what, &error);
                false
            }
        }
    }

    fn turn_in(&mut self, id: QuestId) {
        if self.done(id) || !self.taken(id, "take a quest to hand in") {
            return;
        }
        if !self.simulator.is_complete(&self.state, id) {
            // Killed along the way, in the guide: done here.
            let began = self.state.time;
            match self.attempt(&Step::Complete(id)) {
                Ok(report) => {
                    self.record(report);
                    self.add_extra("objectives a hand-in still lacked", began);
                }
                Err(error) => {
                    self.miss("objectives before a hand-in", &error);
                    return;
                }
            }
        }
        self.try_step(Step::TurnIn(id), "turn in");
    }

    /// Work the objectives `numbers` (the addon's, from 1) of a quest in the log.
    fn complete(&mut self, id: QuestId, numbers: &[u32], step: &GuideStep, place: &Place) {
        if self.done(id) || !self.taken(id, "take a quest to work") {
            return;
        }
        let Some(quest) = self.data.quest(id) else {
            self.miss("work", &StepError::UnknownQuest(id));
            return;
        };
        let objectives = self.objectives(quest, numbers, step, place);
        let simulator = self.simulator;
        match self.expiring(|state| simulator.complete_objectives(state, id, &objectives)) {
            Ok(report) => self.record(report),
            Err(error) => self.miss("work", &error),
        }
    }

    /// Which of our objectives a step's `.complete` numbers are. The game's order needn't be
    /// QuestieDB's, so those whose mob, item or object the step names, when they are as many;
    /// else by number.
    fn objectives(
        &self,
        quest: &Quest,
        numbers: &[u32],
        step: &GuideStep,
        place: &Place,
    ) -> Vec<usize> {
        let count = quest.objectives.len();
        let wanted: BTreeSet<u32> = numbers.iter().copied().collect();
        if wanted.is_empty() || wanted.len() >= count {
            return (0..count).collect();
        }
        let text = step.text.to_lowercase();
        let named: Vec<usize> = quest
            .objectives
            .iter()
            .enumerate()
            .filter(|(_, objective)| {
                self.objective_names(objective)
                    .iter()
                    .any(|name| text.contains(name.as_str()) || place.mobs.contains(name))
            })
            .map(|(index, _)| index)
            .collect();
        if named.len() == wanted.len() {
            return named;
        }
        let by_number: Vec<usize> = wanted
            .iter()
            .filter_map(|number| usize::try_from(*number).ok()?.checked_sub(1))
            .filter(|index| *index < count)
            .collect();
        if by_number.is_empty() {
            (0..count).collect()
        } else {
            by_number
        }
    }

    /// The names an objective goes by, lower case: its mobs, its item, its object.
    fn objective_names(&self, objective: &Objective) -> Vec<String> {
        let npc = |id: &NpcId| self.data.npc(*id).map(|npc| npc.name.to_lowercase());
        match objective {
            Objective::Kill { npc: id, .. }
            | Objective::Talk { npc: id }
            | Objective::UseOn { npc: id, .. } => npc(id).into_iter().collect(),
            Objective::KillAny { npcs, .. } => npcs.iter().filter_map(npc).collect(),
            Objective::Collect { item, .. } => self
                .data
                .item(*item)
                .map(|item| item.name.to_lowercase())
                .into_iter()
                .collect(),
            Objective::Interact { object, .. } => self
                .data
                .objects
                .get(object)
                .map(|object| object.name.to_lowercase())
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Grind to `level` as our planner does where no quest is left: a level at a time, at
    /// the best of the camps the simulator estimates quickest from here, or of the mobs
    /// nearest `near` (the guide's waypoint) or the character.
    fn grind(&mut self, level: u8, why: &'static str, near: Option<Position>) {
        if self.level() < level {
            self.catch_up();
        }
        while self.level() < level {
            let next = self.level() + 1;
            let began = self.state.time;
            let mut expired = None;
            let mut tries: Vec<NpcId> = self
                .simulator
                .grind_candidates(&self.state, next)
                .into_iter()
                .take(GRIND_TRIALS)
                .map(|(npc, _)| npc)
                .collect();
            for npc in self.nearby_mobs(near.unwrap_or(self.state.position)) {
                if !tries.contains(&npc) {
                    tries.push(npc);
                }
            }
            let mut trials = Vec::new();
            for npc in tries {
                let mut trial = self.state.clone();
                let name = self
                    .data
                    .npc(npc)
                    .map_or(String::new(), |npc| npc.name.clone());
                match self.simulator.step(&mut trial, &Step::Grind(npc, next)) {
                    Ok(report) => {
                        let _ = writeln!(
                            self.log,
                            "           tried grinding {name}: {}",
                            clock(report.seconds)
                        );
                        trials.push((trial, report));
                    }
                    Err(error) => {
                        let _ = writeln!(self.log, "           tried grinding {name}: {error}");
                        if let StepError::TimeExpired(id) = error {
                            expired = Some(id);
                        }
                    }
                }
            }
            let best = trials
                .into_iter()
                .min_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds));
            let Some((state, report)) = best else {
                if expired.is_some_and(|id| self.drop_failed(id)) {
                    continue;
                }
                self.miss_because("grind", "NoCamp");
                return;
            };
            self.state = state;
            self.record(report);
            self.add_extra(why, began);
        }
    }

    /// Mobs worth killing at the character's level nearest `at`, as the simulator's grinding
    /// takes them (normal, hostile to all or neutral beasts, offering nothing, from gray to a
    /// level above).
    fn nearby_mobs(&self, at: Position) -> Vec<NpcId> {
        let gray = sim::xp::gray_level(self.level());
        let top = self.level().saturating_add(1);
        let mut near: Vec<(f32, NpcId)> = self
            .data
            .npcs
            .values()
            .filter(|npc| {
                npc.rank == Rank::Normal
                    && npc.attackable()
                    && npc.services.is_empty()
                    && npc.level.min > gray
                    && npc.level.max <= top
            })
            .map(|npc| (self.yards(npc.id, at), npc.id))
            .filter(|(yards, _)| *yards <= NEARBY_YARDS)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.into_iter()
            .map(|(_, npc)| npc)
            .take(GRIND_TRIALS)
            .collect()
    }

    /// Do a step at an NPC: the one the guide targets, nearest its waypoint, else one standing
    /// at it that will do.
    fn at_npc(&mut self, place: &Place, step: fn(NpcId) -> Step, what: &str) {
        let near = place.at.unwrap_or(self.state.position);
        let mut npcs: Vec<NpcId> = place
            .targets
            .iter()
            .filter_map(|name| self.names.get(name))
            .flatten()
            .copied()
            .collect();
        if npcs.is_empty()
            && let Some(at) = place.at
        {
            npcs = self
                .data
                .npcs
                .values()
                .filter(|npc| self.yards(npc.id, at) <= NEAR_YARDS)
                .map(|npc| npc.id)
                .collect();
        }
        npcs.sort_by(|a, b| self.yards(*a, near).total_cmp(&self.yards(*b, near)));
        let mut last = None;
        for npc in npcs {
            match self.attempt(&step(npc)) {
                Ok(report) => {
                    self.record(report);
                    return;
                }
                Err(StepError::FlightPathKnown(_)) => return,
                Err(error) => last = Some(error),
            }
        }
        match last {
            Some(error) => self.miss(what, &error),
            None => self.miss_because(what, "NoNpc"),
        }
    }

    /// How far an NPC's nearest spawn is from `at`, in yards.
    fn yards(&self, npc: NpcId, at: Position) -> f32 {
        self.data
            .npc(npc)
            .into_iter()
            .flat_map(|npc| &npc.spawns)
            .filter_map(|spawn| spawn.distance(&at))
            .fold(f32::INFINITY, f32::min)
    }

    /// Take a step with the simulator. When the quest log is full, the player drops the
    /// quest held longest, one the guides left behind, and takes the step again.
    fn attempt(&mut self, step: &Step) -> Result<StepReport, StepError> {
        let simulator = self.simulator;
        match self.expiring(|state| simulator.step(state, step)) {
            Err(StepError::LogFull) if self.drop_oldest() => {
                self.expiring(|state| simulator.step(state, step))
            }
            other => other,
        }
    }

    /// Drop the quest in the log taken longest ago. Whether one was.
    fn drop_oldest(&mut self) -> bool {
        let Some(id) = self
            .state
            .main()
            .log
            .iter()
            .min_by(|a, b| a.accepted_at.total_cmp(&b.accepted_at))
            .map(|active| active.id)
        else {
            return false;
        };
        if self
            .simulator
            .step(&mut self.state, &Step::Abandon(id))
            .is_err()
        {
            return false;
        }
        let _ = writeln!(
            self.log,
            "           dropped {}: the log was full",
            self.quest_name(id)
        );
        self.miss_because("quest left in the log", "DroppedWhenFull");
        true
    }

    /// Do something with the simulator; when a timed quest runs out on the way, the player
    /// lets it fail: it is dropped and the thing done again.
    fn expiring(
        &mut self,
        mut act: impl FnMut(&mut State) -> Result<StepReport, StepError>,
    ) -> Result<StepReport, StepError> {
        match act(&mut self.state) {
            Err(StepError::TimeExpired(id)) if self.drop_failed(id) => act(&mut self.state),
            other => other,
        }
    }

    /// Drop a timed quest whose time runs out. Whether it was.
    fn drop_failed(&mut self, id: QuestId) -> bool {
        if self
            .simulator
            .step(&mut self.state, &Step::Abandon(id))
            .is_err()
        {
            return false;
        }
        let _ = writeln!(
            self.log,
            "           dropped {}: its time ran out",
            self.quest_name(id)
        );
        self.miss_because("timed quest", "TimeRanOut");
        true
    }

    fn try_step(&mut self, step: Step, what: &str) {
        match self.attempt(&step) {
            Ok(report) => self.record(report),
            Err(error) => self.miss(what, &error),
        }
    }

    fn record(&mut self, report: StepReport) {
        if report.seconds > 0.0 || !matches!(report.step, Step::Complete(_)) {
            let _ = writeln!(
                self.log,
                "{:>9}  L{:<2}  {:>7}  {}",
                clock(report.time),
                report.level,
                clock(report.seconds),
                describe(self.data, &report.step)
            );
        }
        self.reports.push(report);
    }

    fn add_extra(&mut self, why: &'static str, began: f32) {
        let entry = self.extra.entry(why).or_default();
        entry.0 += 1;
        entry.1 += self.state.time - began;
    }

    fn miss(&mut self, what: &str, error: &StepError) {
        let quest = match error {
            StepError::UnknownQuest(id)
            | StepError::AlreadyDone(id)
            | StepError::UnknownWork(id)
            | StepError::AlreadyActive(id)
            | StepError::NotActive(id)
            | StepError::NotAllowed(id)
            | StepError::ObjectivesIncomplete(id)
            | StepError::TimeExpired(id)
            | StepError::LevelTooLow { quest: id, .. }
            | StepError::MissingPrerequisite { quest: id, .. }
            | StepError::Excluded { quest: id, .. }
            | StepError::ParentNotActive { quest: id, .. }
            | StepError::StepPending { quest: id, .. }
            | StepError::MissingProfession { quest: id, .. }
            | StepError::Standing { quest: id, .. } => format!(" ({})", self.quest_name(*id)),
            _ => String::new(),
        };
        let _ = writeln!(self.log, "           skipped: {what}: {error}{quest}");
        let kind = format!("{error:?}");
        let kind = kind
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_owned();
        *self.missed.entry(format!("{what}: {kind}")).or_default() += 1;
    }

    fn miss_because(&mut self, what: &str, why: &str) {
        let _ = writeln!(self.log, "           skipped: {what}: {why}");
        *self.missed.entry(format!("{what}: {why}")).or_default() += 1;
    }

    /// What was predicted, for printing, beside our route's when there is one.
    fn summary(&self, plan: &str, start_level: u8, ours: Option<&Totals>) -> String {
        let mut text = String::new();
        let theirs = Totals::new(&self.state, &self.reports, start_level);
        let _ = writeln!(
            text,
            "RestedXP's guides for {plan}: {} to level {}, {} quests turned in.",
            clock(theirs.time),
            theirs.level,
            theirs.quests
        );
        let _ = writeln!(text, "\nGuides followed (begun at, level):");
        for (name, began, level) in &self.followed {
            let _ = writeln!(text, "  {:>9}  {level:>2}  {name}", clock(*began));
        }
        let column = |totals: Option<&Totals>, value: &dyn Fn(&Totals) -> String| {
            totals.map(value).unwrap_or_default()
        };
        let row = |text: &mut String, label: &str, value: &dyn Fn(&Totals) -> String| {
            let _ = writeln!(
                text,
                "  {label:<26} {:>12} {:>12}",
                value(&theirs),
                column(ours, value)
            );
        };
        let _ = writeln!(
            text,
            "\n  {:<26} {:>12} {:>12}",
            "",
            "RestedXP",
            if ours.is_some() { "ours" } else { "" }
        );
        let marks: BTreeSet<u8> = theirs
            .levels
            .keys()
            .copied()
            .filter(|level| level % 5 == 0 || *level == theirs.level)
            .collect();
        for level in marks {
            row(&mut text, &format!("level {level}"), &|totals: &Totals| {
                totals
                    .levels
                    .get(&level)
                    .map(|time| clock(*time))
                    .unwrap_or_default()
            });
        }
        row(&mut text, "quests turned in", &|totals: &Totals| {
            totals.quests.to_string()
        });
        let sources = [
            "XP from hand-ins",
            "XP from quests' kills",
            "XP from fights on the way",
            "XP from grinding",
        ];
        for (index, source) in sources.iter().enumerate() {
            row(&mut text, source, &|totals: &Totals| {
                totals.xp[index].to_string()
            });
        }
        row(&mut text, "travelling", &|totals: &Totals| {
            clock(totals.travel)
        });
        row(&mut text, "grinding", &|totals: &Totals| {
            clock(totals.grinding)
        });
        let mut slowest: BTreeMap<QuestId, f32> = BTreeMap::new();
        for report in &self.reports {
            if let Step::Complete(id) = report.step {
                *slowest.entry(id).or_default() += report.seconds;
            }
        }
        let mut slowest: Vec<(QuestId, f32)> = slowest.into_iter().collect();
        slowest.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let _ = writeln!(
            text,
            "\nThe quests whose work takes longest, travel there included:"
        );
        for (id, seconds) in slowest.into_iter().take(SLOWEST_SHOWN) {
            let _ = writeln!(text, "  {:>8}  {}", clock(seconds), self.quest_name(id));
        }
        let _ = writeln!(text, "\nDone where the guides leave it to the player:");
        for (why, (count, seconds)) in &self.extra {
            let _ = writeln!(text, "  {why}: {count} times, {}", clock(*seconds));
        }
        let _ = writeln!(text, "\nSkipped, by what and why:");
        let mut missed: Vec<(&String, &u32)> = self.missed.iter().collect();
        missed.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (what, count) in missed {
            let _ = writeln!(text, "  {count:>5}  {what}");
        }
        text
    }
}

/// Which of a step's elements to do: all of it, or of one done along the way to later steps
/// (`#completewith`), its errands at once (hearth, flight path, training) and its work by the
/// time the step it is done by comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    All,
    Errands,
    Work,
}

/// A `.xp` that asks for grinding: a level with no `<` and no step to skip to.
fn is_grind(element: &Element) -> bool {
    element.command == "xp"
        && element
            .args
            .first()
            .is_some_and(|arg| !arg.starts_with('<') && !arg.starts_with('>'))
        && element
            .args
            .get(1)
            .is_none_or(|arg| arg.parse::<i32>().is_err())
}

/// `.xp`'s level and XP into it: `25`, `25+5000` (points), `25.5` (a share), `25-1000`
/// (points short of it), maybe after `<` or `>`.
fn level_spec(arg: &str) -> Option<(u8, f32)> {
    let arg = arg.trim_start_matches(['<', '>']).replace(' ', "");
    let digits = arg.find(|c: char| !c.is_ascii_digit()).unwrap_or(arg.len());
    let level = arg[..digits].parse().ok()?;
    let rest = &arg[digits..];
    let xp = if rest.is_empty() {
        0.0
    } else if let Some(points) = rest.strip_prefix('+') {
        points.parse().unwrap_or(0.0)
    } else if rest.starts_with('.') {
        format!("0{rest}").parse().unwrap_or(0.0)
    } else {
        rest.parse().unwrap_or(0.0)
    };
    Some((level, xp))
}

/// The level a grind to `level` and `xp` into it ends at: ours grinds whole levels, so the
/// next one when the guide asks for over half of it.
fn grind_level(level: u8, xp: f32) -> u8 {
    let needed = sim::xp::to_next_level(level).unwrap_or(u32::MAX) as f32;
    let share = if xp >= 1.0 { xp / needed } else { xp };
    if share >= 0.5 { level + 1 } else { level }
}

/// Whether `#phase 4-6` (from 4 to 6) or `#phase 4` (from 4) holds on Forever.
fn phase_holds(value: &str) -> bool {
    let (low, high) = value.split_once('-').unwrap_or((value, ""));
    let low: u32 = low.trim().parse().unwrap_or(0);
    let high: u32 = high.trim().parse().unwrap_or(u32::MAX);
    (low..=high).contains(&PHASE)
}

/// Whether `#xprate <1.5`, `>1.49` or `1-1.5` holds at the usual rate, 1.
fn xp_rate_holds(value: &str) -> bool {
    let value = value.trim();
    if let Some(below) = value.strip_prefix('<') {
        return below.trim().parse::<f32>().is_ok_and(|limit| 1.0 < limit);
    }
    if let Some(above) = value.strip_prefix('>') {
        return above.trim().parse::<f32>().is_ok_and(|limit| 1.0 > limit);
    }
    let (low, high) = value.split_once('-').unwrap_or((value, ""));
    let low = low.trim().parse::<f32>().unwrap_or(1.0);
    let high = high.trim().parse::<f32>().unwrap_or(f32::MAX);
    (low..=high).contains(&1.0)
}

/// A number however the guide wrote it: `-623.92.00` read as -623.92.
fn lenient_number(text: &str) -> Option<f32> {
    let text = text.trim();
    let end = text
        .char_indices()
        .filter(|(_, c)| *c == '.')
        .nth(1)
        .map_or(text.len(), |(at, _)| at);
    text[..end].parse().ok()
}

/// A mob's or NPC's name as a step gives it, lower case: `+Enraged Apparition slain (15)` is
/// the Enraged Apparition.
fn mob_name(text: &str) -> String {
    let name = text.trim().trim_start_matches('+');
    let name = name.split(" slain").next().unwrap_or(name);
    name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::grind_level;
    use super::lenient_number;
    use super::level_spec;
    use super::mob_name;
    use super::phase_holds;
    use super::xp_rate_holds;

    #[test]
    fn guide_values_are_read_as_the_addon_reads_them() {
        assert_eq!(level_spec("<25"), Some((25, 0.0)));
        assert_eq!(level_spec("25+5000"), Some((25, 5000.0)));
        assert_eq!(level_spec("25.5"), Some((25, 0.5)));
        assert_eq!(level_spec(">40"), Some((40, 0.0)));
        assert_eq!(level_spec("12-1000"), Some((12, -1000.0)));
        assert_eq!(grind_level(25, 0.0), 25);
        assert_eq!(grind_level(25, 0.6), 26);
        assert!(phase_holds("4-6"));
        assert!(phase_holds("4"));
        assert!(!phase_holds("6"));
        assert!(!phase_holds("1-3"));
        assert!(xp_rate_holds("<1.5"));
        assert!(!xp_rate_holds(">1.49"));
        assert_eq!(lenient_number("-623.92.00"), Some(-623.92));
        assert_eq!(
            mob_name("+Enraged Apparition slain (15)"),
            "enraged apparition"
        );
        assert_eq!(mob_name("Mottled Boar"), "mottled boar");
    }
}
