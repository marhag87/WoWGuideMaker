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
use model::Profession;
use model::QuestId;
use model::Race;
use model::Snapshot;
use planner::PlanOptions;
use planner::Progress;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sim::Settings;
use sim::Simulator;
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
    pub group_size: u8,
    pub target_level: u8,
    pub professions: BTreeSet<Profession>,
    pub camping: BTreeSet<Profession>,
    pub improve: bool,
    /// Highest quest level, relative to the character.
    pub max_above: u8,
    /// `PlanOptions::above_level_factor`: how strongly lower quests are preferred.
    pub prefer_lower: f32,
    /// Quests never to plan: not available, not wanted, or failed.
    pub skip: BTreeSet<QuestId>,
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
    /// The page's defaults, with these quests skipped.
    pub fn new(skip: BTreeSet<QuestId>) -> Self {
        Self {
            race: Race::Tauren,
            class: Class::Hunter,
            group_size: 1,
            target_level: default_target(1),
            professions: BTreeSet::new(),
            camping: BTreeSet::new(),
            improve: true,
            max_above: PlanOptions::default().max_levels_above,
            prefer_lower: PlanOptions::default().above_level_factor,
            skip,
        }
    }
}

/// One guide string for the game, and what it covers when the guide is in parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamePart {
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
    pub markdown: String,
    pub lua: String,
    pub toc: String,
    /// The guide as strings for the addon's Import guide box: one, or one per part of a long
    /// guide (see `export::PART_STEPS`).
    pub game: Vec<GamePart>,
    /// The route as lines and areas, for the map.
    pub map: export::GuideMap,
}

/// Plan a guide: from level 1 with the form's settings, or from a pasted character, telling
/// `progress` how far it has got as it goes.
pub fn plan(
    world: &World<'_>,
    form: &Form,
    number: u32,
    character: Option<&Snapshot>,
    progress: &mut dyn FnMut(Progress),
) -> Output {
    let data = world.data;
    let fresh = Settings {
        race: form.race,
        class: form.class,
        group_size: form.group_size,
        flights: FlightAccess::Known(Default::default()),
        start: starts::start_of(form.race),
        start_level: 1,
        rested: 0,
        professions: form.professions.clone(),
        materials_on_hand: BTreeSet::new(),
    };
    // A pasted character: race, class, position and progress come from it.
    let settings = match character {
        Some(snapshot) => sim::settings_from(snapshot, &fresh),
        None => fresh,
    };
    let simulator = Simulator::new(world, settings.clone(), TimeModel::default());
    let start = match character {
        Some(snapshot) => simulator.restore(snapshot).state,
        None => simulator.start(),
    };
    let options = PlanOptions {
        target_level: form.target_level,
        camping_recipes: form.camping.clone(),
        improve_passes: if form.improve { 3 } else { 0 },
        skip: form.skip.clone(),
        max_levels_above: form.max_above,
        above_level_factor: form.prefer_lower,
        ..PlanOptions::default()
    };
    let planned = planner::plan_with_progress(&simulator, start, &options, progress);
    let mut name = format!(
        "{} {} 1-{}",
        race_name(settings.race),
        class_name(settings.class),
        form.target_level
    );
    if let Some(snapshot) = character {
        name.push_str(&format!(" (from level {})", snapshot.level));
    }
    let guide = export::Guide {
        dataset: data,
        name: &name,
        settings: &settings,
        reports: &planned.reports,
        version: 1,
        // The page's version, rather than v1 each time.
        label: Some(BUILD),
    };
    Output {
        number,
        summary: guide.summary_line(),
        rows: guide.rows(),
        markdown: guide.markdown(),
        lua: guide.restedxp(),
        toc: export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        game: guide
            .parts()
            .iter()
            .map(|part| GamePart {
                label: if part.of == 1 {
                    String::new()
                } else {
                    format!(
                        "Part {} of {}: levels {}–{}",
                        part.number, part.of, part.levels.0, part.levels.1
                    )
                },
                string: export::encode_game_string(
                    export::GUIDE_PREFIX,
                    stamped(&part.text).as_bytes(),
                ),
            })
            .collect(),
        map: guide.map(),
        name,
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
    match race {
        Race::NightElf => "Night Elf".to_owned(),
        Race::SkyborneAlliance => "Skyborne (Alliance)".to_owned(),
        Race::SkyborneHorde => "Skyborne (Horde)".to_owned(),
        other => format!("{other:?}"),
    }
}

pub fn class_name(class: Class) -> String {
    format!("{class:?}")
}

/// A plan to make, sent to the worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub number: u32,
    pub form: Form,
    pub character: Option<Snapshot>,
    /// Where the dataset is, as an absolute URL: the worker loads it on the first request.
    pub dataset: String,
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
                let planned = plan(
                    world,
                    &request.form,
                    number,
                    request.character.as_ref(),
                    &mut |progress| scope.respond(id, Response::Progress { number, progress }),
                );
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
