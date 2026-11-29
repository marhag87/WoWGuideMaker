//! Planning a guide from the page's settings, and the Web Worker that does it off the page's
//! thread: the improvement pass takes seconds, and the page stays usable meanwhile.
//!
//! The worker (`src/bin/worker.rs`, built by Trunk as a worker) loads the dataset once and
//! builds the simulator's [`World`] once, then plans each [`Request`] it is sent. Messages are
//! CBOR ([`Cbor`]), as the dataset is.

use std::collections::BTreeSet;

use gloo::worker::Codec;
use gloo::worker::HandlerId;
use gloo::worker::Worker;
use gloo::worker::WorkerScope;
use model::Class;
use model::Dataset;
use model::DungeonId;
use model::Profession;
use model::QuestId;
use model::Race;
use model::Snapshot;
use planner::PlanOptions;
use planner::Progress;
use planner::dungeon::DungeonChoices;
use planner::dungeon::DungeonTimes;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sim::Member;
use sim::Members;
use sim::Settings;
use sim::Simulator;
use sim::State;
use sim::TimeModel;
use sim::World;
use travel::FlightAccess;
use wasm_bindgen::JsValue;

use crate::starts;

/// The commit this page was built from (`build.rs`); `+` when it had uncommitted changes.
pub const BUILD: &str = env!("WGM_BUILD");

/// A hash of the dataset's contents (`build.rs`). The dataset is fetched as
/// `dataset.cbor?v=<hash>`, so a browser never pairs a cached dataset with a newer page.
pub const DATASET_HASH: &str = env!("WGM_DATASET_HASH");

/// Fetch and decode the dataset from `url` (`dataset.cbor` next to the page; the worker
/// needs it absolute, since it runs from a `blob:` URL).
pub async fn load_dataset(url: &str) -> Result<Dataset, String> {
    let response = gloo::net::http::Request::get(url)
        .query([("v", DATASET_HASH)])
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.ok() {
        return Err(format!("dataset.cbor: HTTP {}", response.status()));
    }
    let bytes = response.binary().await.map_err(|error| error.to_string())?;
    ciborium::from_reader::<Dataset, _>(bytes.as_slice()).map_err(|error| error.to_string())
}

/// A hash of the zone map list (`build.rs`): the list and the images are fetched with it, so
/// new art is never hidden by a cached old file.
pub const MAPS_HASH: &str = env!("WGM_MAPS_HASH");

/// The zone maps that have art (`maps/maps.json` from `wgm web-data --maps`), by UiMap id.
/// Empty when there is no list, or what came back isn't one: the map then draws without art.
pub async fn load_art() -> std::collections::BTreeSet<u32> {
    let Ok(response) = gloo::net::http::Request::get("maps/maps.json")
        .query([("v", MAPS_HASH)])
        .send()
        .await
    else {
        return Default::default();
    };
    if !response.ok() {
        return Default::default();
    }
    parse_art(&response.text().await.unwrap_or_default())
}

/// `[1411,1412,…]`, or nothing when the text isn't such a list (a server's fallback page).
fn parse_art(text: &str) -> std::collections::BTreeSet<u32> {
    let Some(list) = text
        .trim()
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return Default::default();
    };
    list.split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suggested_target_is_20_or_10_levels_on() {
        assert_eq!(default_target(1), 20);
        assert_eq!(default_target(5), 20, "a pasted level 5 character");
        assert_eq!(default_target(10), 20);
        assert_eq!(default_target(15), 25);
        assert_eq!(default_target(55), 60);
        assert_eq!(Form::new(BTreeSet::new()).target_level, 20);
    }

    #[test]
    fn group_quests_follow_the_group_until_chosen() {
        let mut form = Form::new(BTreeSet::new());
        assert!(!form.group_quests(), "alone: off");
        form.others.push(Companion {
            race: Race::Orc,
            class: Class::Rogue,
        });
        assert!(form.group_quests(), "two: on");
        form.group_quests = Some(false);
        assert!(!form.group_quests(), "turned off stays off");
        form.others.clear();
        form.group_quests = Some(true);
        assert!(form.group_quests(), "turned on alone");
    }

    #[test]
    fn art_lists_are_read_strictly() {
        assert_eq!(parse_art("[1411, 1412]\n").len(), 2);
        assert!(parse_art("[]").is_empty());
        assert!(parse_art("<!doctype html>").is_empty());
        assert!(parse_art("[1411,<b>]").is_empty());
    }
}

/// What the player chose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Form {
    pub race: Race,
    pub class: Class,
    /// The rest of the group, after the main (the race and class above): empty alone.
    pub others: Vec<Companion>,
    /// A group starting apart: each character alone from its own race's start, then meeting
    /// where and when the planner finds best. Only with nobody pasted.
    #[serde(default)]
    pub apart: bool,
    pub target_level: u8,
    pub professions: BTreeSet<Profession>,
    pub camping: BTreeSet<Profession>,
    pub improve: bool,
    /// Group quests (elite ones): the player's choice once the box is clicked; until then
    /// (`None`) they follow the group's size, on with more than one character.
    #[serde(default)]
    pub group_quests: Option<bool>,
    /// Highest quest level, relative to the character.
    pub max_above: u8,
    /// `PlanOptions::above_level_factor`: how strongly lower quests are preferred.
    pub prefer_lower: f32,
    /// Quests never to plan: not available, not wanted, or failed.
    pub skip: BTreeSet<QuestId>,
    /// Dungeons to run along the way: their quests and chains taken when passed, each run at
    /// the level of its quests (see `planner::DungeonPlan`).
    #[serde(default)]
    pub dungeons: BTreeSet<DungeonId>,
    /// A dungeon "now": the guide is that dungeon alone (its chains, its quests, the run and
    /// the hand-ins), from where the character is, whatever the target level.
    #[serde(default)]
    pub dungeon_now: Option<DungeonId>,
    /// Minutes at a dungeon, every one (`sim::DungeonRuns::minutes`).
    #[serde(default = "default_dungeon_minutes")]
    pub dungeon_minutes: u16,
    /// Boosted through dungeons: no kill XP, only the quests (`sim::DungeonRuns::boosted`).
    #[serde(default)]
    pub boosted: bool,
}

fn default_dungeon_minutes() -> u16 {
    sim::DungeonRuns::DEFAULT_MINUTES as u16
}

/// Another character in the group: multiboxing, or a static group.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Companion {
    pub race: Race,
    pub class: Class,
}

/// The lowest target level the page suggests.
const DEFAULT_TARGET: u8 = 20;
/// The page suggests planning at least this many levels on from the character.
const DEFAULT_LEVELS: u8 = 10;

/// The target level the page suggests for a character at `level`: 20, or 10 levels on when
/// that is higher, at most 60.
pub fn default_target(level: u8) -> u8 {
    level
        .saturating_add(DEFAULT_LEVELS)
        .clamp(DEFAULT_TARGET, 60)
}

impl Form {
    /// Whether group quests are planned: the player's choice, else on with more than one
    /// character.
    pub fn group_quests(&self) -> bool {
        self.group_quests.unwrap_or(!self.others.is_empty())
    }

    /// The page's defaults, with these quests skipped.
    pub fn new(skip: BTreeSet<QuestId>) -> Self {
        Self {
            race: Race::Tauren,
            class: Class::Hunter,
            others: Vec::new(),
            apart: false,
            target_level: default_target(1),
            professions: BTreeSet::new(),
            camping: BTreeSet::new(),
            improve: true,
            group_quests: None,
            max_above: PlanOptions::default().max_levels_above,
            prefer_lower: PlanOptions::default().above_level_factor,
            skip,
            dungeons: BTreeSet::new(),
            dungeon_now: None,
            dungeon_minutes: default_dungeon_minutes(),
            boosted: false,
        }
    }

    /// Whether any dungeon is planned, now or along the way.
    pub fn any_dungeon(&self) -> bool {
        self.dungeon_now.is_some() || !self.dungeons.is_empty()
    }
}

/// The dungeons the page offers: those with a run to plan, raids left out, lowest first.
pub fn plannable_dungeons(data: &Dataset) -> Vec<&model::Dungeon> {
    let mut dungeons: Vec<&model::Dungeon> = data
        .dungeons
        .values()
        .filter(|dungeon| dungeon.run.is_some() && !dungeon.raid)
        .collect();
    dungeons.sort_by_key(|dungeon| (dungeon.levels.map(|levels| levels.min), dungeon.id));
    dungeons
}

/// One guide string for the game, and what it covers when the guide is in parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamePart {
    /// In a group, whose guide it is ("Rogue"); empty alone.
    pub character: String,
    /// "Part 2 of 9: levels 14–19", or empty for a guide in one part.
    pub label: String,
    pub string: String,
}

/// A planned guide, ready to show and download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    /// Counts plans in this page, so tests can tell a new guide from the last one.
    pub number: u32,
    pub name: String,
    pub summary: String,
    pub rows: Vec<export::Row>,
    /// A group starting apart: where each part of the list starts (a row number) and its
    /// heading, each character alone, then together. Empty otherwise.
    pub sections: Vec<(usize, String)>,
    /// A group starting apart: the meetings the planner tried.
    pub meetings: Vec<export::MeetingRow>,
    pub markdown: String,
    pub lua: String,
    pub toc: String,
    /// The guide as strings for the addon's Import guide box: one, or one per part of a long
    /// guide (see `export::PART_STEPS`).
    pub game: Vec<GamePart>,
    /// A group's one guide, for every character in it (`export::Guide::group_parts`).
    #[serde(default)]
    pub everyone: bool,
    /// What the route spent on each planned dungeon: the run, and each of its quests with its
    /// chain (`planner::dungeon::times`).
    #[serde(default)]
    pub dungeon_times: Vec<DungeonTimes>,
    /// The route as lines and areas, for the map.
    pub map: export::GuideMap,
}

/// Why a quest is far from a character's level, for a dungeon "now" ("warn if some quests are
/// high/low"): 3 or more levels above ("3 levels above you"), or low enough to give less XP
/// ("80% XP").
pub fn level_warning(data: &Dataset, quest: QuestId, level: u8) -> Option<String> {
    let quest = data.quest(quest)?;
    let above = quest.level.saturating_sub(level);
    if above >= 3 {
        return Some(format!("{above} levels above you"));
    }
    let share = sim::xp::quest_xp(1000, level, quest.level);
    (share < 1000).then(|| format!("{}% XP", share / 10))
}

/// Each planned dungeon's quests to pick from (`planner::dungeon::choices`), from where the
/// pasted characters are, or from the start.
pub fn dungeon_choices(
    world: &World<'_>,
    form: &Form,
    pasted: &[Option<&Snapshot>],
) -> Vec<DungeonChoices> {
    let (settings, options) = setup(form, pasted);
    if options.dungeons.is_empty() {
        return Vec::new();
    }
    let simulator = Simulator::new(world, settings, TimeModel::default());
    let start = start_state(&simulator, pasted);
    planner::dungeon::choices(&simulator, &start, &options.dungeons, &options.skip)
}

/// Where planning starts: from the pasted characters, or fresh.
fn start_state(simulator: &Simulator<'_>, pasted: &[Option<&Snapshot>]) -> State {
    if pasted.iter().any(Option::is_some) {
        simulator.restore_group(pasted).state
    } else {
        simulator.start()
    }
}

/// The group and the planner's options, from the form and the pasted characters.
fn setup(form: &Form, pasted: &[Option<&Snapshot>]) -> (Settings, PlanOptions) {
    let fresh = |race: Race, class: Class, professions: BTreeSet<Profession>| Member {
        race,
        class,
        flights: FlightAccess::Known(Default::default()),
        start_level: 1,
        rested: 0,
        professions,
        materials_on_hand: BTreeSet::new(),
    };
    let main = fresh(form.race, form.class, form.professions.clone());
    let members = std::iter::once(main.clone())
        .chain(
            form.others
                .iter()
                .map(|other| fresh(other.race, other.class, BTreeSet::new())),
        )
        .collect();
    let planned = Settings {
        // The page offers only the main's faction: when that fails, the main alone.
        members: Members::new(members).unwrap_or_else(|_| Members::solo(main)),
        start: starts::start_of(form.race),
        dungeon_runs: sim::DungeonRuns {
            minutes: f32::from(form.dungeon_minutes),
            boosted: form.boosted,
        },
    };
    let settings = match pasted {
        [] | [None] => planned,
        [Some(snapshot)] => sim::settings_from(snapshot, &planned),
        _ => sim::group_settings_from(pasted, &planned).unwrap_or(planned),
    };
    let options = PlanOptions {
        target_level: form.target_level,
        camping_recipes: form.camping.clone(),
        improve_passes: if form.improve { 3 } else { 0 },
        group_quests: form.group_quests,
        skip: form.skip.clone(),
        max_levels_above: form.max_above,
        above_level_factor: form.prefer_lower,
        dungeons: match form.dungeon_now {
            Some(dungeon) => vec![planner::DungeonPlan {
                dungeon,
                level: None,
                alone: true,
            }],
            None => form
                .dungeons
                .iter()
                .map(|&dungeon| planner::DungeonPlan {
                    dungeon,
                    level: None,
                    alone: false,
                })
                .collect(),
        },
        ..PlanOptions::default()
    };
    (settings, options)
}

/// Plan a guide, telling `progress` how far it has got as it goes: from level 1 with the form's
/// settings, or from pasted characters (`pasted`, one per character, the main first: race,
/// class, position and progress come from them). A group starts where the main is.
pub fn plan(
    world: &World<'_>,
    form: &Form,
    number: u32,
    pasted: &[Option<&Snapshot>],
    progress: &mut dyn FnMut(Progress),
) -> Output {
    let data = world.data;
    let (settings, options) = setup(form, pasted);
    let who: Vec<String> = settings
        .members
        .iter()
        .map(|member| format!("{} {}", race_name(member.race), class_name(member.class)))
        .collect();
    let mut note = String::new();
    if form.apart && settings.members.len() > 1 && !pasted.iter().any(Option::is_some) {
        let split = planner::journey::Split::new(
            settings
                .members
                .iter()
                .map(|member| starts::start_of(member.race))
                .collect(),
        );
        let name = format!("{} 1-{}", who.join(" and "), form.target_level);
        match planner::journey::plan_journey(
            world,
            &TimeModel::default(),
            &settings,
            &split,
            &options,
            progress,
        ) {
            Ok(journey) => return journey_output(data, &journey, name, number),
            Err(error) => {
                note = format!("Couldn't plan them apart ({error}): planned together instead. ");
            }
        }
    }
    let simulator = Simulator::new(world, settings.clone(), TimeModel::default());
    let start = start_state(&simulator, pasted);
    let choices = planner::dungeon::choices(&simulator, &start, &options.dungeons, &options.skip);
    let levels: Vec<String> = start
        .members
        .iter()
        .map(|character| character.level.to_string())
        .collect();
    let planned = planner::plan_with_progress(&simulator, start, &options, progress);
    let dungeon_times = choices
        .iter()
        .map(|choices| planner::dungeon::times(&planned.reports, choices))
        .collect();
    let now = form.dungeon_now.and_then(|id| data.dungeon(id));
    if now.is_some() {
        // "For now it should ignore level, but warn if some quests are high/low".
        let mut far: Vec<String> = Vec::new();
        for dungeon in &choices {
            for choice in &dungeon.quests {
                if options.skip.contains(&choice.quest) {
                    continue;
                }
                for id in choice.all() {
                    if let (Some(warning), Some(quest)) =
                        (level_warning(data, id, dungeon.xp_level), data.quest(id))
                    {
                        let line = format!("{} ({warning})", quest.name);
                        if !far.contains(&line) {
                            far.push(line);
                        }
                    }
                }
            }
        }
        if !far.is_empty() {
            note.push_str(&format!("Far from your level: {}. ", far.join(", ")));
        }
    }
    if let Some(dungeon) = now
        && !planned
            .steps
            .iter()
            .any(|step| matches!(step, sim::Step::Dungeon(_)))
    {
        note.push_str(&format!(
            "No run of {} planned from here: its quests and the chains to them need a higher \
             level, or are done. ",
            dungeon.name
        ));
    }
    let title = now.map(|dungeon| format!("{} now", dungeon.name));
    let mut name = match &title {
        Some(title) => format!("{}: {title}", who.join(" and ")),
        None => format!("{} 1-{}", who.join(" and "), form.target_level),
    };
    if pasted.iter().any(Option::is_some) {
        match levels.as_slice() {
            [level] => name.push_str(&format!(" (from level {level})")),
            _ => name.push_str(&format!(" (from levels {})", levels.join(" and "))),
        }
    }
    let guide = export::Guide {
        dataset: data,
        name: &name,
        settings: &settings,
        reports: &planned.reports,
        version: 1,
        // The page's version, rather than v1 each time.
        label: Some(BUILD),
        member: 0,
        title: title.as_deref(),
    };
    Output {
        number,
        everyone: guide.group_parts().is_some(),
        dungeon_times,
        summary: format!("{note}{}", guide.summary_line()),
        rows: guide.rows(),
        sections: Vec::new(),
        meetings: Vec::new(),
        markdown: guide.markdown(),
        lua: guide.restedxp(),
        toc: export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        game: game_parts(&guide),
        map: guide.map(),
        name,
    }
}

/// A group that started apart: each alone, then together, in one list and one map.
fn journey_output(
    data: &Dataset,
    journey: &planner::journey::Journey,
    name: String,
    number: u32,
) -> Output {
    let guide = |settings, reports| export::Guide {
        dataset: data,
        name: &name,
        settings,
        reports,
        version: 1,
        label: Some(BUILD),
        member: 0,
        title: None,
    };
    let alone: Vec<export::Guide<'_>> = journey
        .alone
        .iter()
        .map(|(settings, planned)| guide(settings, planned.reports.as_slice()))
        .collect();
    let (settings, together) = &journey.together;
    let guides = export::Journey {
        alone: &alone,
        together: guide(settings, &together.reports),
        meeting: &journey.meeting,
        tried: &journey.tried,
    };
    let (rows, sections) = guides.rows();
    let game = (0..guides.group_size())
        .flat_map(|member| {
            let character = guides.member_label(member);
            let alone = guides.alone_part_count(member);
            guides
                .parts(member)
                .into_iter()
                .map(move |part| {
                    let (number, of, (from, to)) = (part.number, part.of, part.levels);
                    let how = if number <= alone { "alone" } else { "together" };
                    GamePart {
                        character: character.clone(),
                        label: if of == 1 {
                            String::new()
                        } else {
                            format!("Part {number} of {of}: {how}, levels {from}–{to}")
                        },
                        string: export::encode_game_string(
                            export::GUIDE_PREFIX,
                            stamped(&part.text).as_bytes(),
                        ),
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    Output {
        number,
        // Each alone first: a guide each.
        everyone: false,
        dungeon_times: Vec::new(),
        summary: guides.summary(),
        rows,
        sections,
        meetings: guides.meeting_rows(),
        markdown: guides.markdown(),
        lua: guides.restedxp(),
        toc: export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        game,
        map: guides.map(),
        name,
    }
}

/// Every character's guide strings, part by part: by character in a group, and by part for a
/// long guide.
fn game_parts(guide: &export::Guide<'_>) -> Vec<GamePart> {
    // A group's one guide: the same strings for everyone.
    if let Some(parts) = guide.group_parts() {
        return parts
            .into_iter()
            .map(|part| GamePart {
                character: String::new(),
                label: part_label(&part),
                string: export::encode_game_string(
                    export::GUIDE_PREFIX,
                    stamped(&part.text).as_bytes(),
                ),
            })
            .collect();
    }
    let size = guide.group_size();
    (0..size)
        .flat_map(|member| {
            let character = if size > 1 {
                guide.member_label(member)
            } else {
                String::new()
            };
            guide
                .for_member(member)
                .parts()
                .into_iter()
                .map(move |part| GamePart {
                    character: character.clone(),
                    label: part_label(&part),
                    string: export::encode_game_string(
                        export::GUIDE_PREFIX,
                        stamped(&part.text).as_bytes(),
                    ),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// "Part 2 of 9: levels 14–19", or nothing for a guide in one part.
fn part_label(part: &export::GuidePart) -> String {
    let (number, of, (from, to)) = (part.number, part.of, part.levels);
    if of == 1 {
        String::new()
    } else {
        format!("Part {number} of {of}: levels {from}–{to}")
    }
}

/// The guide text with the page's build after its `#version` line, so the addon (and anyone
/// reading the saved guide) can tell which version made it.
fn stamped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 40);
    let mut done = false;
    for line in text.lines() {
        out.push_str(line);
        out.push('\n');
        if !done && line.starts_with("#version") {
            out.push_str(&format!("-- WoWGuideMaker web app {BUILD}\n"));
            done = true;
        }
    }
    out
}

pub fn race_name(race: Race) -> String {
    race.name().to_owned()
}

pub fn class_name(class: Class) -> String {
    class.name().to_owned()
}

/// A plan to make, sent to the worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub number: u32,
    pub form: Form,
    /// The main's pasted character, if any.
    pub character: Option<Snapshot>,
    /// The others' pasted characters, in the form's order.
    pub others: Vec<Option<Snapshot>>,
    /// Where the dataset is, as an absolute URL: the worker loads it on the first request.
    pub dataset: String,
    /// Only the planned dungeons' quests to pick from ([`Response::Choices`]), no plan.
    #[serde(default)]
    pub choices_only: bool,
}

/// The worker's answer to a [`Request`]: progress reports while it plans, then the plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Response {
    /// How far planning request `number` has got.
    Progress {
        number: u32,
        progress: Progress,
    },
    Planned(Box<Output>),
    /// The planned dungeons' quests, for a request with `choices_only`.
    Choices {
        number: u32,
        dungeons: Vec<DungeonChoices>,
    },
    /// The worker couldn't load the dataset.
    Failed(String),
}

/// Worker messages as CBOR bytes.
pub struct Cbor;

impl Codec for Cbor {
    fn encode<I>(input: I) -> JsValue
    where
        I: Serialize,
    {
        let mut bytes = Vec::new();
        // Writing to a Vec can't fail.
        let _ = ciborium::into_writer(&input, &mut bytes);
        js_sys::Uint8Array::from(bytes.as_slice()).into()
    }

    fn decode<O>(input: JsValue) -> O
    where
        O: DeserializeOwned,
    {
        let bytes = js_sys::Uint8Array::from(input).to_vec();
        // Both ends are this crate, so the message always fits its type.
        ciborium::from_reader(bytes.as_slice()).expect("a worker message")
    }
}

/// The planning worker: the dataset and its [`World`], loaded once.
pub struct PlanWorker {
    state: Loading,
    /// Requests that came in while the dataset was loading.
    waiting: Vec<(HandlerId, Request)>,
}

enum Loading {
    /// Waiting for the first request, which says where the dataset is.
    NotStarted,
    Busy,
    /// Kept for the worker's lifetime, which is the page's.
    Ready(&'static World<'static>),
    Failed(String),
}

pub enum Loaded {
    Done(Result<Dataset, String>),
}

impl PlanWorker {
    fn answer(&self, scope: &WorkerScope<Self>, id: HandlerId, request: &Request) {
        match &self.state {
            Loading::NotStarted | Loading::Busy => {}
            Loading::Ready(world) => {
                // Each report is posted to the page at once, while planning goes on.
                let number = request.number;
                let pasted: Vec<Option<&Snapshot>> = std::iter::once(request.character.as_ref())
                    .chain(request.others.iter().map(Option::as_ref))
                    .collect();
                if request.choices_only {
                    let dungeons = dungeon_choices(world, &request.form, &pasted);
                    scope.respond(id, Response::Choices { number, dungeons });
                    return;
                }
                let planned = plan(world, &request.form, number, &pasted, &mut |progress| {
                    scope.respond(id, Response::Progress { number, progress })
                });
                scope.respond(id, Response::Planned(Box::new(planned)));
            }
            Loading::Failed(error) => scope.respond(id, Response::Failed(error.clone())),
        }
    }
}

impl Worker for PlanWorker {
    type Message = Loaded;
    type Input = Request;
    type Output = Response;

    fn create(_scope: &WorkerScope<Self>) -> Self {
        Self {
            state: Loading::NotStarted,
            waiting: Vec::new(),
        }
    }

    fn update(&mut self, scope: &WorkerScope<Self>, message: Self::Message) {
        let Loaded::Done(loaded) = message;
        self.state = match loaded {
            Ok(dataset) => {
                let data: &'static Dataset = Box::leak(Box::new(dataset));
                Loading::Ready(Box::leak(Box::new(World::new(data))))
            }
            Err(error) => Loading::Failed(error),
        };
        for (id, request) in std::mem::take(&mut self.waiting) {
            self.answer(scope, id, &request);
        }
    }

    fn received(&mut self, scope: &WorkerScope<Self>, request: Self::Input, id: HandlerId) {
        match self.state {
            Loading::NotStarted => {
                self.state = Loading::Busy;
                let scope = scope.clone();
                let url = request.dataset.clone();
                yew::platform::spawn_local(async move {
                    scope.send_message(Loaded::Done(load_dataset(&url).await));
                });
                self.waiting.push((id, request));
            }
            Loading::Busy => self.waiting.push((id, request)),
            Loading::Ready(_) | Loading::Failed(_) => self.answer(scope, id, &request),
        }
    }
}
