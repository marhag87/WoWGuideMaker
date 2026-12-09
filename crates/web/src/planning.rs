//! Planning a guide from the page's settings, and the Web Worker that does it off the page's
//! thread: the improvement pass takes seconds, and the page stays usable meanwhile.
//!
//! The worker (`src/bin/worker.rs`, built by Trunk as a worker) loads the dataset once and
//! builds the simulator's [`World`] once, then plans each [`Request`] it is sent. Messages are
//! CBOR ([`Cbor`]), as the dataset is.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use gloo::worker::Codec;
use gloo::worker::HandlerId;
use gloo::worker::Worker;
use gloo::worker::WorkerScope;
use model::Class;
use model::Dataset;
use model::DungeonId;
use model::ItemId;
use model::ItemSource;
use model::Quest;
use model::QuestId;
use model::QuestTag;
use model::Race;
use model::Snapshot;
use planner::PlanOptions;
use planner::Progress;
use planner::dungeon::DungeonChoices;
use planner::dungeon::DungeonTimes;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sim::Member;
use sim::Members;
use sim::Settings;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepReport;
use sim::TimeModel;
use sim::World;
use travel::FlightAccess;
use wasm_bindgen::JsValue;

use crate::share::Route;
use crate::share::Shared;
use crate::starts;

/// The commit this page was built from (`build.rs`); `+` when it had uncommitted changes.
pub const BUILD: &str = env!("WGM_BUILD");

/// A hash of the worker's dataset (`build.rs`). It is fetched as `dataset.cbor?v=<hash>`, so a
/// browser never pairs a cached dataset with a newer page.
pub const DATASET_HASH: &str = env!("WGM_DATASET_HASH");

/// A hash of the page's dataset (`page.cbor`: the same without the navigation graphs, which
/// only planning needs; `wgm web-data` writes both).
pub const PAGE_DATASET_HASH: &str = env!("WGM_PAGE_DATASET_HASH");

/// A release (`wgm release`): its id, when this page is one. A release names every file it
/// fetches by its content, and passes the names in at build time (`WGM_DATASET_FILE` and the
/// rest), so the page only ever loads its own files: a static host serves whatever file is
/// there now, ignoring `?v=`, and a tab left open across a release, or a page the browser kept,
/// would otherwise pair old code with new data (the player: "I don't want any issues because
/// they're using old files"). Outside a release (`trunk serve`) the files keep their names and
/// are fetched as `<file>?v=<hash>`, past the browser's cache.
pub const RELEASE: Option<&str> = option_env!("WGM_RELEASE_ID");

/// The addon shipped with this release (`WoWGuideMaker-v1-dd3f8d07.zip`), and its version as
/// its character strings give it (`1+dd3f8d07`): `None` outside a release.
pub const ADDON_FILE: Option<&str> = option_env!("WGM_ADDON_FILE");
pub const ADDON_VERSION: Option<&str> = option_env!("WGM_ADDON_VERSION");

/// Whether a character string came from an older addon than this release's: from one that
/// didn't say (before it did), or another release's. One from a copy of the repository (no
/// `+`) is a developer's, and passes; outside a release nothing is older.
pub fn older_addon(addon: Option<&str>) -> bool {
    older_than(addon, ADDON_VERSION)
}

fn older_than(addon: Option<&str>, current: Option<&str>) -> bool {
    let Some(current) = current else {
        return false;
    };
    addon.is_none_or(|version| version.contains('+') && version != current)
}

/// The file on the server naming its current release, fetched past every cache.
pub const RELEASE_FILE: &str = "release.txt";

/// A file's address: its name in a release (`release`), or `<name>?v=<hash>`.
fn versioned(release: Option<&str>, name: &str, hash: &str) -> String {
    match release {
        Some(file) => file.to_owned(),
        None => format!("{name}?v={hash}"),
    }
}

/// The worker's dataset, next to the page.
pub fn dataset_file() -> String {
    versioned(
        option_env!("WGM_DATASET_FILE"),
        "dataset.cbor",
        DATASET_HASH,
    )
}

/// The page's dataset, next to it.
pub fn page_dataset_file() -> String {
    versioned(option_env!("WGM_PAGE_FILE"), "page.cbor", PAGE_DATASET_HASH)
}

/// A file of the zone map art: in `maps-<hash>/` in a release, else `maps/<file>?v=<hash>`.
pub fn map_art(file: &str) -> String {
    match option_env!("WGM_MAPS_DIR") {
        Some(folder) => format!("{folder}/{file}"),
        None => format!("maps/{file}?v={MAPS_HASH}"),
    }
}

/// The planning worker's script: `worker-<release>.js` in a release, so a page never starts
/// another release's worker (its messages would not fit); else versioned by the sources' hash.
/// (Its wasm is the same name with `_bg.wasm`: gloo-worker swaps the `.js`.)
pub fn worker_file() -> String {
    match RELEASE {
        Some(release) => format!("./worker-{release}.js"),
        None => format!("./worker.js?v={}", env!("WGM_BUILD_ID")),
    }
}

/// Whether the server has a newer release than this page (`RELEASE_FILE`). Never outside a
/// release; a server's error or fallback page (anything but a release id) isn't one.
pub async fn newer_release() -> bool {
    let Some(this) = RELEASE else {
        return false;
    };
    let Ok(response) = gloo::net::http::Request::get(RELEASE_FILE)
        .cache(web_sys::RequestCache::NoStore)
        .send()
        .await
    else {
        return false;
    };
    if !response.ok() {
        return false;
    }
    let text = response.text().await.unwrap_or_default();
    let now = text.trim();
    is_release_id(now) && now != this
}

/// A release id: 12 lowercase hex digits (`wgm release`).
fn is_release_id(text: &str) -> bool {
    text.len() == 12
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A GET for `address`, its `?name=value` handed to gloo as its query: gloo joins a query left
/// in the address to its own with an `&`, even an empty one (`page.cbor?v=…&`).
fn get(address: &str) -> gloo::net::http::RequestBuilder {
    match address.split_once('?') {
        Some((path, query)) => gloo::net::http::Request::get(path)
            .query(query.split('&').filter_map(|pair| pair.split_once('='))),
        None => gloo::net::http::Request::get(address),
    }
}

/// Fetch and decode a dataset from `url`: `dataset_file()` for the worker, made absolute since
/// it runs from a `blob:` URL; `page_dataset_file()` for the page.
pub async fn load_dataset(url: &str) -> Result<Dataset, String> {
    let response = get(url).send().await.map_err(|error| error.to_string())?;
    if !response.ok() {
        let file = url
            .rsplit('/')
            .next()
            .unwrap_or(url)
            .split('?')
            .next()
            .unwrap_or(url);
        return Err(format!("{file}: HTTP {}", response.status()));
    }
    let bytes = response.binary().await.map_err(|error| error.to_string())?;
    ciborium::from_reader::<Dataset, _>(bytes.as_slice()).map_err(|error| error.to_string())
}

/// A hash of the zone map list (`build.rs`): outside a release the list and the images are
/// fetched with it, so new art is never hidden by a cached old file.
pub const MAPS_HASH: &str = env!("WGM_MAPS_HASH");

/// The map art the site has (`wgm web-data`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Art {
    /// Zone maps with art, by UiMap id.
    pub zones: BTreeSet<u32>,
    /// Continents' maps merged by hand, drawn instead of the zones' art on their continent.
    pub continents: Vec<ContinentArt>,
}

/// A continent's map: its file among the map art, and where it lies, as a zone map's corners
/// are given (the world positions of its (0, 0), (1, 0) and (0, 1)).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ContinentArt {
    pub map: u16,
    pub file: String,
    pub origin: [f32; 2],
    pub right: [f32; 2],
    pub down: [f32; 2],
}

/// The map art: the zone maps (`maps/maps.json` from `wgm web-data --maps`) and the continent
/// maps (`maps/continents.json`, `--continent`). Either is empty when its list is missing or
/// what came back isn't one: the map then draws without it.
pub async fn load_art() -> Art {
    let zones = match get(&map_art("maps.json")).send().await {
        Ok(response) if response.ok() => parse_art(&response.text().await.unwrap_or_default()),
        _ => BTreeSet::new(),
    };
    let continents = match get(&map_art("continents.json")).send().await {
        Ok(response) if response.ok() => response.json().await.unwrap_or_default(),
        _ => Vec::new(),
    };
    Art { zones, continents }
}

/// `[1411,1412,…]`, or nothing when the text isn't such a list (a server's fallback page).
fn parse_art(text: &str) -> BTreeSet<u32> {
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
    fn a_summoning_item_is_told_with_how_it_is_made() {
        let data = model::fixture::thornvale();
        assert_eq!(
            summon_hint(&data, ItemId(90324)),
            Some((
                "needs the Barrow Horn".to_owned(),
                "It summons Crypt Lord Vexx. The guide gets it before the run: the Cracked Horn, \
                 dropped by Gruk the Breaker, used at the Old Cairn. One in the group needs it, \
                 and keeps it."
                    .to_owned()
            ))
        );
        assert_eq!(summon_hint(&data, ItemId(90325)), None);
    }

    #[test]
    fn missing_flight_paths_are_told_from_a_new_characters() {
        let at = |level: u8, flights: &[u16]| Snapshot {
            level,
            flights: flights.iter().copied().map(model::TaxiNodeId).collect(),
            ..Snapshot::default()
        };
        assert!(
            flights_missing(&at(42, &[])),
            "a level 42 with none recorded"
        );
        assert!(!flights_missing(&at(42, &[2])));
        let openmap = Snapshot {
            flight_names: ["Brookmere".to_owned()].into(),
            ..at(42, &[])
        };
        assert!(!flights_missing(&openmap), "OpenMap's record is enough");
        assert!(
            !flights_missing(&at(5, &[])),
            "a new character has none yet"
        );
    }

    #[test]
    fn quests_to_skip_are_found_by_name_or_id() {
        let data = model::fixture::thornvale();
        let mut form = Form::new(BTreeSet::new());
        form.race = Race::Human;
        form.class = Class::Warrior;
        let none = BTreeSet::new();
        let names = |(found, _): (Vec<SkipMatch>, usize)| {
            found
                .into_iter()
                .map(|found| found.name)
                .collect::<Vec<_>>()
        };
        // In any case, lowest level first.
        assert_eq!(
            names(skip_matches(&data, &form, &none, &none, "BANDIT", 8)),
            [
                "Bandit Trouble",
                "The Bandit Captain",
                "The Bandit Captain's Seal"
            ]
        );
        // Those in the guide first; at most so many, and how many more.
        let guide = BTreeSet::from([QuestId(90035)]);
        let (found, more) = skip_matches(&data, &form, &none, &guide, "bandit", 2);
        assert_eq!(found[0].name, "The Bandit Captain's Seal");
        assert_eq!((found.len(), more), (2, 1));
        // Not those skipped already, nor those every pasted character has done.
        form.skip.insert(QuestId(90017));
        let done = BTreeSet::from([QuestId(90018)]);
        assert_eq!(
            names(skip_matches(&data, &form, &done, &none, "bandit", 8)),
            ["The Bandit Captain's Seal"]
        );
        // A class's quests for a group with that class; the id finds a quest too.
        assert_eq!(
            names(skip_matches(&data, &form, &none, &none, "90009", 8)),
            ["Steel and Resolve"]
        );
        assert!(
            skip_matches(&data, &form, &none, &none, "arcane", 8)
                .0
                .is_empty()
        );
        form.others.push(Companion {
            race: Race::Human,
            class: Class::Mage,
        });
        assert_eq!(
            names(skip_matches(&data, &form, &none, &none, "arcane", 8)),
            ["Arcane Study"]
        );
        // One letter finds nothing; no other quest has this name.
        assert!(
            skip_matches(&data, &form, &none, &none, "a", 8)
                .0
                .is_empty()
        );
        assert!(!name_shared(&data, &form, QuestId(90017)));
    }

    #[test]
    fn quests_are_found_in_the_steps_shown() {
        use export::Doing;
        let data = model::fixture::thornvale();
        let row = |number: usize, quest: Option<u32>, doing: Option<Doing>| export::Row {
            number,
            text: String::new(),
            place: String::new(),
            time: String::new(),
            level: 1,
            on_the_way: None,
            travel: None,
            quest: quest.map(QuestId),
            doing,
            members: vec![0],
            levels: Vec::new(),
            tags: Vec::new(),
        };
        let mut rows = [
            row(1, Some(90017), Some(Doing::Accept)),
            row(2, None, None),
            row(3, Some(90018), Some(Doing::Accept)),
            row(4, Some(90017), Some(Doing::Complete)),
            row(5, Some(90017), Some(Doing::TurnIn)),
        ];
        // A quest's tags come from its first step.
        rows[0].tags = vec![export::Tag::Class(model::Class::Warrior)];
        let all = [0, 1, 2, 3, 4];
        // In any case, in the order the steps come to them, each with its steps.
        let (found, more) = step_matches(&rows, &all, Some(&data), "BANDIT", 8);
        assert_eq!(more, 0);
        assert_eq!(
            found,
            [
                StepMatch {
                    id: QuestId(90017),
                    name: "Bandit Trouble".to_owned(),
                    level: data.quest(QuestId(90017)).map(|quest| quest.level),
                    steps: vec![
                        (1, Some(Doing::Accept)),
                        (4, Some(Doing::Complete)),
                        (5, Some(Doing::TurnIn))
                    ],
                    tags: vec![export::Tag::Class(model::Class::Warrior)],
                },
                StepMatch {
                    id: QuestId(90018),
                    name: "The Bandit Captain".to_owned(),
                    level: data.quest(QuestId(90018)).map(|quest| quest.level),
                    steps: vec![(3, Some(Doing::Accept))],
                    tags: Vec::new(),
                },
            ]
        );
        // Only the steps shown (one character's of a group).
        let (found, _) = step_matches(&rows, &[0, 1, 2, 4], Some(&data), "bandit", 8);
        assert_eq!(
            found[0].steps,
            [(1, Some(Doing::Accept)), (5, Some(Doing::TurnIn))]
        );
        // At most so many, and how many more; the id finds a quest too.
        let (found, more) = step_matches(&rows, &all, Some(&data), "bandit", 1);
        assert_eq!((found.len(), more), (1, 1));
        let (found, _) = step_matches(&rows, &all, Some(&data), "90018", 8);
        assert_eq!(found[0].name, "The Bandit Captain");
        // Without the dataset, only the id; one letter finds nothing.
        assert!(step_matches(&rows, &all, None, "bandit", 8).0.is_empty());
        assert_eq!(
            step_matches(&rows, &all, None, "90017", 8).0[0].name,
            "Quest 90017"
        );
        assert!(step_matches(&rows, &all, Some(&data), "b", 8).0.is_empty());
    }

    #[test]
    fn older_addons_are_told_apart() {
        let release = Some("1+dd3f8d07");
        assert!(!older_than(Some("1+dd3f8d07"), release), "this release's");
        assert!(older_than(Some("1+0badc0de"), release), "another release's");
        assert!(older_than(None, release), "from before addons said");
        assert!(!older_than(Some("1"), release), "a developer's copy");
        assert!(!older_than(None, None), "outside a release");
    }

    /// A guide planned, then opened from its share code: the same guide, and the same code.
    fn replays_the_same(
        form: &Form,
        pasted: &[Option<&Snapshot>],
    ) -> Result<Output, Box<dyn std::error::Error>> {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let mut planned = plan(&world, form, 7, pasted, &mut |_| {});
        planned.skip.clone_from(&form.skip);
        assert!(!planned.share.is_empty());
        assert!(planned.figures.quests > 0, "{}", planned.summary);
        let replayed = replay(&world, &planned.share, 7)?;
        assert_eq!(replayed, planned);
        Ok(replayed)
    }

    /// A form kept when the Dungeons goal took one dungeon (`dungeon_now`) reads as the goal
    /// with that one; one with none, as leveling.
    #[test]
    fn a_form_kept_with_one_dungeon_now_reads() -> testresult::TestResult {
        let kept = |now: ciborium::Value| -> testresult::TestResult<Form> {
            let ciborium::Value::Map(mut fields) =
                ciborium::Value::serialized(&Form::new(BTreeSet::new()))?
            else {
                return Err("a map".into());
            };
            fields.retain(|(key, _)| {
                !matches!(key.as_text(), Some("dungeons_now" | "dungeons_goal"))
            });
            fields.push(("dungeon_now".into(), now));
            Ok(ciborium::Value::Map(fields).deserialized()?)
        };
        let one = kept(ciborium::Value::Integer(718.into()))?;
        assert!(one.dungeons_goal());
        assert_eq!(one.dungeons_now, BTreeSet::from([DungeonId(718)]));
        let none = kept(ciborium::Value::Null)?;
        assert!(!none.dungeons_goal() && none.dungeons_now.is_empty());
        // And the new shape, both ways.
        let mut form = Form::new(BTreeSet::new());
        form.dungeons_goal = Some(true);
        form.dungeons_now = BTreeSet::from([DungeonId(718), DungeonId(722)]);
        let again: Form = ciborium::Value::serialized(&form)?.deserialized()?;
        assert_eq!(again, form);
        Ok(())
    }

    #[test]
    fn dungeons_now_are_named_together() {
        let dungeon = |id: u16, name: &str| model::Dungeon {
            id: DungeonId(id),
            name: name.to_owned(),
            ..model::fixture::thornvale().dungeons[&DungeonId(9101)].clone()
        };
        let (caverns, kraul) = (
            dungeon(718, "Wailing Caverns"),
            dungeon(491, "Razorfen Kraul"),
        );
        let (graveyard, library, armory) = (
            dungeon(796, "Scarlet Monastery - Graveyard"),
            dungeon(10008, "Scarlet Monastery - Library"),
            dungeon(10009, "Scarlet Monastery - Armory"),
        );
        assert_eq!(dungeons_name(&[&caverns]), "Wailing Caverns");
        assert_eq!(
            dungeons_name(&[&caverns, &kraul]),
            "Wailing Caverns and Razorfen Kraul"
        );
        assert_eq!(
            dungeons_name(&[&graveyard, &library, &armory]),
            "Scarlet Monastery: Graveyard, Library and Armory"
        );
        assert_eq!(
            dungeons_name(&[&graveyard]),
            "Scarlet Monastery - Graveyard"
        );
        assert_eq!(
            dungeons_name(&[&caverns, &graveyard]),
            "Wailing Caverns and Scarlet Monastery - Graveyard"
        );
    }

    fn quick_form(race: Race, class: Class, target_level: u8) -> Form {
        let mut form = Form::new([QuestId(90017)].into());
        form.race = race;
        form.class = class;
        form.target_level = target_level;
        form.improve = false;
        form
    }

    /// A character pasted at the fixture's abbey.
    fn at_the_abbey(class: Class) -> Snapshot {
        Snapshot {
            character: "Thornvale/Bertram".to_owned(),
            race: Some(Race::Human),
            class: Some(class),
            level: 1,
            xp_max: 400,
            position: Some(model::Position::new(model::MapId(0), 400.0, 400.0)),
            events: vec![model::GameEvent {
                time: 1,
                kind: model::EventKind::Bind,
                level: 1,
                xp: None,
                gained: None,
                played: None,
            }],
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_shared_guide_replays_the_same() -> testresult::TestResult {
        let warrior = at_the_abbey(Class::Warrior);
        let form = quick_form(Race::Human, Class::Warrior, 4);
        replays_the_same(&form, &[Some(&warrior)])?;

        // A group, together.
        let mage = at_the_abbey(Class::Mage);
        let mut group = form.clone();
        group.others.push(Companion {
            race: Race::Human,
            class: Class::Mage,
        });
        let together = replays_the_same(&group, &[Some(&warrior), Some(&mage)])?;
        assert_eq!(together.characters.len(), 2);
        Ok(())
    }

    #[test]
    fn a_plan_short_of_its_target_says_why() -> testresult::TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let warrior = at_the_abbey(Class::Warrior);
        let form = quick_form(Race::Human, Class::Warrior, 4);
        let (settings, options) = setup(&data, &form, &[Some(&warrior)]);
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        let mut stopped = planner::Plan {
            steps: Vec::new(),
            reports: Vec::new(),
            state: simulator.start(),
            stop: planner::StopReason::NothingToDo,
            improved_by: None,
        };
        let note = stopped_short(&stopped, &options);
        assert!(note.contains("stops at level 1, short of 4"), "{note}");
        assert!(note.contains("Copy report"), "{note}");
        stopped.stop = planner::StopReason::StepLimit;
        assert!(stopped_short(&stopped, &options).contains("at most 20000 steps"));
        // At the target, or a dungeon now: nothing to say.
        stopped.state.members[0].level = 4;
        assert_eq!(stopped_short(&stopped, &options), "");
        stopped.state.members[0].level = 2;
        stopped.stop = planner::StopReason::DungeonsDone;
        assert_eq!(stopped_short(&stopped, &options), "");
        // A plan that gets there says nothing.
        let planned = plan(&world, &form, 1, &[Some(&warrior)], &mut |_| {});
        assert!(!planned.note.contains("stops at level"), "{}", planned.note);
        Ok(())
    }

    #[test]
    fn a_shared_guide_apart_replays_the_same() -> testresult::TestResult {
        // New characters from two starting areas: each alone, then together.
        let mut form = quick_form(Race::Human, Class::Warrior, 3);
        form.others.push(Companion {
            race: Race::Dwarf,
            class: Class::Mage,
        });
        assert!(form.starts_apart(&[None, None]));
        let apart = replays_the_same(&form, &[None, None])?;
        assert!(apart.meeting.is_some(), "{}", apart.note);
        Ok(())
    }

    #[test]
    fn a_route_that_no_longer_runs_says_which_step() -> testresult::TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let warrior = at_the_abbey(Class::Warrior);
        let form = quick_form(Race::Human, Class::Warrior, 3);
        let mut shared = Shared::new(&form, &[Some(&warrior)], Route::Together(Vec::new()));
        shared.route = Route::Together(vec![Step::TurnIn(QuestId(1))]);
        let error = replay(&world, &shared.encode(), 1)
            .err()
            .ok_or("no error")?;
        assert!(error.starts_with("step 1 doesn't run here"), "{error}");
        assert!(replay(&world, "damaged", 1).is_err());

        // Another version's guide replays with a note.
        shared.route = Route::Together(Vec::new());
        shared.build = "0000000".to_owned();
        let replayed = replay(&world, &shared.encode(), 1)?;
        assert!(
            replayed.note.contains("another version"),
            "{}",
            replayed.note
        );
        Ok(())
    }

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
    fn new_characters_from_different_starts_start_apart() {
        let mut form = Form::new(BTreeSet::new());
        assert!(!form.starts_apart(&[]), "alone");
        form.others.push(Companion {
            race: Race::Tauren,
            class: Class::Warrior,
        });
        assert!(!form.starts_apart(&[]), "two Tauren: Camp Narache");
        form.others.push(Companion {
            race: Race::Orc,
            class: Class::Rogue,
        });
        assert!(form.starts_apart(&[]), "an Orc: the Valley of Trials");
        let pasted = Snapshot::default();
        assert!(
            !form.starts_apart(&[Some(&pasted), None, None]),
            "pasted characters start where they are"
        );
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
    pub target_level: u8,
    /// The improvement pass: always, but for the browser tests' quick plans (`?quick`).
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
    /// The Dungeons goal: the guide is the dungeons in `dungeons_now` alone (their chains,
    /// their quests, the runs and the hand-ins), from where the characters are, whatever the
    /// target level. Unset in a form kept before it was its own: on with a dungeon picked.
    #[serde(default)]
    pub dungeons_goal: Option<bool>,
    /// The dungeons to run now, for the Dungeons goal: apart from those along the way, so
    /// each goal keeps its own. A form kept when the goal took one dungeon (`dungeon_now`)
    /// reads too.
    #[serde(default, alias = "dungeon_now", deserialize_with = "one_or_more")]
    pub dungeons_now: BTreeSet<DungeonId>,
}

/// [`Form::dungeons_now`], or `dungeon_now` of a form kept when the Dungeons goal took one
/// dungeon: one, or none.
fn one_or_more<'de, D>(deserializer: D) -> Result<BTreeSet<DungeonId>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Kept {
        More(BTreeSet<DungeonId>),
        One(Option<DungeonId>),
    }
    Ok(match Kept::deserialize(deserializer)? {
        Kept::More(more) => more,
        Kept::One(one) => one.into_iter().collect(),
    })
}

/// Another character in the group: multiboxing, or a static group.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Companion {
    pub race: Race,
    pub class: Class,
}

/// From this level a character has flight paths: a pasted one with none recorded is warned.
const FLIGHTS_EXPECTED_LEVEL: u8 = 10;

/// Whether a pasted character's flight paths are missing: none recorded, by the addon or by
/// OpenMap, at a level that has some. The addon records them when a flight master's map opens;
/// without them the plan walks and sends the character for flight paths it has (the player, of
/// a tester's level 42 guide: "the player had not opened a flight master with the addon
/// enabled. We should have a warning for that").
pub fn flights_missing(snapshot: &Snapshot) -> bool {
    snapshot.flights.is_empty()
        && snapshot.flight_names.is_empty()
        && snapshot.level >= FLIGHTS_EXPECTED_LEVEL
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

    /// Whether the goal is Dungeons: the player's choice, else on with dungeons picked for it
    /// (a form kept when the goal was one dungeon).
    pub fn dungeons_goal(&self) -> bool {
        self.dungeons_goal.unwrap_or(!self.dungeons_now.is_empty())
    }

    /// The page's defaults, with these quests skipped.
    pub fn new(skip: BTreeSet<QuestId>) -> Self {
        Self {
            race: Race::Tauren,
            class: Class::Hunter,
            others: Vec::new(),
            target_level: default_target(1),
            improve: true,
            group_quests: None,
            max_above: PlanOptions::default().max_levels_above,
            prefer_lower: PlanOptions::default().above_level_factor,
            skip,
            dungeons: BTreeSet::new(),
            dungeons_goal: None,
            dungeons_now: BTreeSet::new(),
        }
    }

    /// Whether the group starts apart: new characters from different starting areas each level
    /// alone from their own first, then meet where and when the planner finds best. You can't
    /// do another race's first quests (the player: "If someone wants to do it manually they
    /// can paste their characters when they're there"), so there's no choice to make. Pasted
    /// characters start where they are, together.
    pub fn starts_apart(&self, pasted: &[Option<&Snapshot>]) -> bool {
        let home = starts::start_of(self.race);
        !pasted.iter().any(Option::is_some)
            && self
                .others
                .iter()
                .any(|other| starts::start_of(other.race) != home)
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

/// The dungeons of a Dungeons goal, for the guide's name: "Wailing Caverns", "Wailing
/// Caverns and Razorfen Kraul", or wings of one, "Scarlet Monastery: Graveyard and Library".
pub fn dungeons_name(dungeons: &[&model::Dungeon]) -> String {
    let wings: Vec<Option<(&str, &str)>> = dungeons
        .iter()
        .map(|dungeon| dungeon.name.split_once(" - "))
        .collect();
    if let [Some((prefix, _)), _, ..] = wings.as_slice()
        && wings
            .iter()
            .all(|wing| wing.is_some_and(|(other, _)| other == *prefix))
    {
        let names: Vec<&str> = wings.iter().flatten().map(|(_, wing)| *wing).collect();
        return format!("{prefix}: {}", listed(&names, "and"));
    }
    let names: Vec<&str> = dungeons
        .iter()
        .map(|dungeon| dungeon.name.as_str())
        .collect();
    listed(&names, "and")
}

/// "A", "A and B", "A, B and C" (or `or`).
fn listed(items: &[&str], word: &str) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} {word} {last}", first.join(", ")),
    }
}

/// One guide string for the game, and what it covers when the guide is in parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamePart {
    /// In a group, whose guide it is ("Rogue"); empty alone, or for the group's one guide
    /// (a split group's one guide together too).
    pub character: String,
    /// "Part 2 of 9: levels 14–19", or empty for a guide in one part.
    pub label: String,
    pub string: String,
    /// The levels it covers: where it starts and ends.
    pub levels: (u8, u8),
    /// From 1, of `of`.
    pub number: usize,
    pub of: usize,
    /// How many steps it has.
    pub steps: usize,
    /// A group that started apart: a part before they meet, each alone.
    pub alone: bool,
}

impl GamePart {
    fn new(
        character: String,
        label: String,
        part: &export::GuidePart,
        alone: bool,
        skip: &BTreeSet<QuestId>,
    ) -> Self {
        Self {
            character,
            label,
            string: export::encode_game_string(
                export::GUIDE_PREFIX,
                stamped(&part.text, skip).as_bytes(),
            ),
            levels: part.levels,
            number: part.number,
            of: part.of,
            steps: part.steps,
            alone,
        }
    }
}

/// What the Guide tab shows at the top: how long, from what level to what, how many quests and
/// steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Figures {
    pub seconds: f32,
    /// The lowest level any character starts at, and ends at.
    pub from_level: u8,
    pub to_level: u8,
    pub quests: usize,
    pub steps: usize,
}

/// Where a group that started apart meets, and how long each part takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeetingSummary {
    pub level: u8,
    /// Whom the others run to: "Rogue".
    pub host: String,
    pub place: String,
    /// Each character alone, its run to the meeting included: (who, seconds).
    pub alone: Vec<(String, f32)>,
    /// Together, from the meeting.
    pub together: f32,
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
    /// A group's characters, as guides call them ("Paladin", "Mage"), for showing one's steps
    /// alone. Empty alone.
    #[serde(default)]
    pub characters: Vec<String>,
    /// Each character's race and class ("Tauren Druid"), the main first.
    pub who: Vec<String>,
    /// The Guide tab's figures.
    pub figures: Figures,
    /// What to know about the plan, when there is something: it couldn't plan them apart,
    /// quests far from the character's level, no dungeon run. Empty otherwise.
    pub note: String,
    /// A group that started apart: where they meet.
    pub meeting: Option<MeetingSummary>,
    /// The quests skipped when it was planned: the Plan tab says when they have changed since.
    #[serde(default)]
    pub skip: BTreeSet<QuestId>,
    /// Its share code (`crate::share`): what it was planned from and its route, for a link
    /// that opens it in another browser. Empty in a guide kept from before there were any.
    #[serde(default)]
    pub share: String,
}

/// A quest found by name, for the Skipped quests' search box.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipMatch {
    pub id: QuestId,
    pub name: String,
    pub level: u8,
    /// The zone it starts in, when it starts at an NPC or object.
    pub zone: Option<String>,
}

/// Quests the planner could plan for the group whose name holds `text` (in any case), or whose
/// id it is: those in `first` (the guide shown), then by level; the first `limit`, and how
/// many more there are. Not those skipped already, nor those in `done` (every pasted
/// character has them). Fewer than two letters find nothing.
pub fn skip_matches(
    data: &Dataset,
    form: &Form,
    done: &BTreeSet<QuestId>,
    first: &BTreeSet<QuestId>,
    text: &str,
    limit: usize,
) -> (Vec<SkipMatch>, usize) {
    let text = text.trim().to_lowercase();
    if text.chars().count() < 2 {
        return (Vec::new(), 0);
    }
    let id = text.parse::<u32>().ok().map(QuestId);
    let mut found: Vec<&Quest> = data
        .quests
        .values()
        .filter(|quest| {
            (Some(quest.id) == id || quest.name.to_lowercase().contains(&text))
                && !form.skip.contains(&quest.id)
                && !done.contains(&quest.id)
                && plannable(form, quest)
        })
        .collect();
    found.sort_by(|a, b| {
        (!first.contains(&a.id), a.level, &a.name, a.id).cmp(&(
            !first.contains(&b.id),
            b.level,
            &b.name,
            b.id,
        ))
    });
    let more = found.len().saturating_sub(limit);
    let found = found
        .into_iter()
        .take(limit)
        .map(|quest| SkipMatch {
            id: quest.id,
            name: quest.name.clone(),
            level: quest.level,
            zone: start_zone(data, quest),
        })
        .collect();
    (found, more)
}

/// A quest of the steps shown, found by name for the Steps & map search box.
#[derive(Debug, Clone, PartialEq)]
pub struct StepMatch {
    pub id: QuestId,
    pub name: String,
    /// Its level, when the dataset has it.
    pub level: Option<u8>,
    /// Its steps among those shown, in order: their numbers, and what each does with it.
    pub steps: Vec<(usize, Option<export::Doing>)>,
    /// Its tags, as on its first step: a dungeon's, a class's.
    pub tags: Vec<export::Tag>,
}

/// The quests of the steps shown (`shown`, indices into `rows`) whose name holds `text` (in any
/// case), or whose id it is, in the order the steps come to them: the first `limit`, and how
/// many more there are. Names are the dataset's: without it, only the id finds one. Fewer than
/// two letters find nothing.
pub fn step_matches(
    rows: &[export::Row],
    shown: &[usize],
    data: Option<&Dataset>,
    text: &str,
    limit: usize,
) -> (Vec<StepMatch>, usize) {
    let text = text.trim().to_lowercase();
    if text.chars().count() < 2 {
        return (Vec::new(), 0);
    }
    let id = text.parse::<u32>().ok().map(QuestId);
    let mut found: Vec<StepMatch> = Vec::new();
    // Each quest met: its place in `found`, or `None` when it doesn't match.
    let mut met: BTreeMap<QuestId, Option<usize>> = BTreeMap::new();
    for row in shown.iter().filter_map(|&index| rows.get(index)) {
        let Some(quest) = row.quest else {
            continue;
        };
        let at = *met.entry(quest).or_insert_with(|| {
            let named = data.and_then(|data| data.quest(quest));
            let matches = Some(quest) == id
                || named.is_some_and(|named| named.name.to_lowercase().contains(&text));
            matches.then(|| {
                found.push(StepMatch {
                    id: quest,
                    name: named
                        .map_or_else(|| format!("Quest {}", quest.0), |named| named.name.clone()),
                    level: named.map(|named| named.level),
                    steps: Vec::new(),
                    tags: row.tags.clone(),
                });
                found.len() - 1
            })
        });
        if let Some(at) = at {
            found[at].steps.push((row.number, row.doing));
        }
    }
    let more = found.len().saturating_sub(limit);
    found.truncate(limit);
    (found, more)
}

/// Whether another quest the planner could plan for the group has this one's name (there are
/// seven "Battle of Hillsbrad"): its pill then shows its level.
pub fn name_shared(data: &Dataset, form: &Form, id: QuestId) -> bool {
    let Some(quest) = data.quest(id) else {
        return false;
    };
    data.quests
        .values()
        .any(|other| other.id != id && other.name == quest.name && plannable(form, other))
}

/// Whether the planner could plan a quest for the group: one of them may take it, and it needs
/// no profession, PvP or raid.
fn plannable(form: &Form, quest: &Quest) -> bool {
    quest.requirements.skill.is_none()
        && !quest.has_tag(QuestTag::Pvp)
        && !quest.has_tag(QuestTag::Raid)
        && !quest.has_tag(QuestTag::UnknownWork)
        && std::iter::once((form.race, form.class))
            .chain(form.others.iter().map(|other| (other.race, other.class)))
            .any(|(race, class)| quest.requirements.allows(race, class))
}

/// The zone a quest starts in.
fn start_zone(data: &Dataset, quest: &Quest) -> Option<String> {
    quest
        .starts
        .iter()
        .find_map(|&start| data.endpoint_positions(start).first())
        .and_then(|position| data.zone_at(position))
        .map(|(zone, ..)| zone.name.clone())
}

/// How many quests a route hands in.
fn turn_ins(reports: &[sim::StepReport]) -> usize {
    reports
        .iter()
        .filter(|report| matches!(report.step.inner(), sim::Step::TurnIn(_)))
        .count()
}

/// The lowest level of the group after a step.
fn lowest_level(report: &sim::StepReport) -> u8 {
    report
        .members
        .iter()
        .map(|member| member.level)
        .min()
        .unwrap_or(report.level)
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

/// What a dungeon quest needs got before the run, for its row in the list: "needs the Mallet
/// of Zul'Farrak", and on hover the boss it summons and how it's made (`model::Summon`).
pub fn summon_hint(data: &Dataset, item: ItemId) -> Option<(String, String)> {
    let summon = data
        .dungeons
        .values()
        .flat_map(|dungeon| &dungeon.summons)
        .find(|summon| summon.item == item)?;
    let name = |id: ItemId| {
        data.item(id)
            .map_or_else(|| id.to_string(), |item| item.name.clone())
    };
    let boss = data
        .npc(summon.npc)
        .map_or_else(|| summon.npc.to_string(), |npc| npc.name.clone());
    let dropper = data
        .item(summon.from)
        .and_then(|from| {
            from.sources.iter().find_map(|source| match source {
                ItemSource::Drop { npc, .. } => data.npc(*npc),
                ItemSource::Object { .. } | ItemSource::Vendor { .. } => None,
            })
        })
        .map(|npc| format!(", dropped by {}", npc.name))
        .unwrap_or_default();
    Some((
        format!("needs the {}", name(item)),
        format!(
            "It summons {boss}. The guide gets it before the run: the {}{dropper}, used at {}. \
             One in the group needs it, and keeps it.",
            name(summon.from),
            summon.place
        ),
    ))
}

/// Each planned dungeon's quests to pick from (`planner::dungeon::choices`), from where the
/// pasted characters are, or from the start.
pub fn dungeon_choices(
    world: &World<'_>,
    form: &Form,
    pasted: &[Option<&Snapshot>],
) -> Vec<DungeonChoices> {
    let (settings, options) = setup(world.data, form, pasted);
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
fn setup(data: &Dataset, form: &Form, pasted: &[Option<&Snapshot>]) -> (Settings, PlanOptions) {
    let fresh = |race: Race, class: Class| Member {
        race,
        class,
        flights: FlightAccess::Known(Default::default()),
        start_level: 1,
        rested: 0,
    };
    let main = fresh(form.race, form.class);
    let members = std::iter::once(main.clone())
        .chain(
            form.others
                .iter()
                .map(|other| fresh(other.race, other.class)),
        )
        .collect();
    let planned = Settings {
        // The page offers only the main's faction: when that fails, the main alone.
        members: Members::new(members).unwrap_or_else(|_| Members::solo(main)),
        start: starts::start_of(form.race),
        dungeon_runs: sim::DungeonRuns::default(),
    };
    let settings = match pasted {
        [] | [None] => planned,
        [Some(snapshot)] => sim::settings_from(snapshot, &planned),
        _ => sim::group_settings_from(pasted, &planned).unwrap_or(planned),
    };
    let options = PlanOptions {
        target_level: form.target_level,
        improve_passes: if form.improve { 3 } else { 0 },
        group_quests: form.group_quests,
        skip: form.skip.clone(),
        max_levels_above: form.max_above,
        above_level_factor: form.prefer_lower,
        dungeons: if form.dungeons_goal() {
            // Lowest first, as the page lists them: the runs go in this order, but for one
            // whose chain needs another's run.
            let mut now: Vec<&model::Dungeon> = form
                .dungeons_now
                .iter()
                .filter_map(|id| data.dungeon(*id))
                .collect();
            now.sort_by_key(|dungeon| (dungeon.levels.map(|levels| levels.min), dungeon.id));
            now.iter()
                .map(|dungeon| planner::DungeonPlan {
                    dungeon: dungeon.id,
                    level: None,
                    alone: true,
                })
                .collect()
        } else {
            form.dungeons
                .iter()
                .map(|&dungeon| planner::DungeonPlan {
                    dungeon,
                    level: None,
                    alone: false,
                })
                .collect()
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
    let (settings, options) = setup(world.data, form, pasted);
    let mut note = String::new();
    if form.starts_apart(pasted) && settings.members.len() > 1 {
        match planner::journey::plan_journey(
            world,
            &TimeModel::default(),
            &settings,
            &split(&settings),
            &options,
            progress,
        ) {
            Ok(journey) => {
                let route = Route::Apart {
                    alone: journey
                        .alone
                        .iter()
                        .map(|(_, planned)| planned.steps.clone())
                        .collect(),
                    together: journey.together.1.steps.clone(),
                    meeting: journey.meeting.clone(),
                    tried: journey.tried.clone(),
                };
                let name = apart_name(&settings, form);
                let mut output = journey_output(world.data, &journey, name, number, &form.skip);
                output.share = Shared::new(form, pasted, route).encode();
                return output;
            }
            Err(error) => {
                note = format!("Couldn't plan them apart ({error}): planned together instead. ");
            }
        }
    }
    let simulator = Simulator::new(world, settings, TimeModel::default());
    let start = start_state(&simulator, pasted);
    let planned = planner::plan_with_progress(&simulator, start.clone(), &options, progress);
    note.push_str(&stopped_short(&planned, &options));
    let mut output = together_output(
        &simulator,
        form,
        pasted,
        &options,
        &start,
        &planned.steps,
        &planned.reports,
        note,
        number,
    );
    output.share = Shared::new(form, pasted, Route::Together(planned.steps)).encode();
    output
}

/// Why a plan ends below its target level, for the page; empty when it gets there (or is a
/// dungeon now, which has no target). A plan that stopped with nothing left to do once ended
/// ten levels short with no word why (a druid left away alone at a segment's end).
fn stopped_short(planned: &planner::Plan, options: &PlanOptions) -> String {
    let level = planned
        .state
        .members
        .iter()
        .map(|character| character.level)
        .min()
        .unwrap_or(1);
    let target = options.target_level;
    if level >= target || planned.stop == planner::StopReason::DungeonsDone {
        return String::new();
    }
    let why = match planned.stop {
        planner::StopReason::StepLimit => {
            format!("a guide has at most {} steps", options.max_steps)
        }
        _ => "nothing more to do was found from there. Copy report and send it, please".to_owned(),
    };
    format!("The plan stops at level {level}, short of {target}: {why}. ")
}

/// A shared guide, from its share code: its route replayed through the simulator from what it
/// was planned from, nothing planned, so it comes in a moment and is the same guide (the
/// player: "If two people want to run together it would be nice if they could see the map
/// etc."). Fails when the code is damaged, or when a step doesn't run with this page's data:
/// then it can be planned again from the same settings.
pub fn replay(world: &World<'_>, code: &str, number: u32) -> Result<Output, String> {
    let shared = Shared::decode(code).map_err(|error| error.to_string())?;
    let form = &shared.form;
    let pasted: Vec<Option<&Snapshot>> = shared.pasted.iter().map(Option::as_ref).collect();
    let (settings, options) = setup(world.data, form, &pasted);
    let model = TimeModel::default();
    let mut output = match &shared.route {
        Route::Together(steps) => {
            let simulator = Simulator::new(world, settings, model);
            let start = start_state(&simulator, &pasted);
            let (_, reports) = simulator
                .run_from(start.clone(), steps)
                .map_err(|(step, error)| format!("step {} doesn't run here: {error}", step + 1))?;
            together_output(
                &simulator,
                form,
                &pasted,
                &options,
                &start,
                steps,
                &reports,
                String::new(),
                number,
            )
        }
        Route::Apart {
            alone,
            together,
            meeting,
            tried,
        } => {
            let journey = planner::journey::replay_journey(
                world,
                &model,
                &settings,
                &split(&settings),
                alone,
                together,
                meeting.clone(),
                tried.clone(),
            )
            .map_err(|error| error.to_string())?;
            let name = apart_name(&settings, form);
            journey_output(world.data, &journey, name, number, &form.skip)
        }
    };
    if !shared.same_version() {
        let note = format!(
            "Shared from another version of the page ({}): times may differ slightly.",
            shared.build
        );
        output.note = if output.note.is_empty() {
            note
        } else {
            format!("{} {note}", output.note)
        };
    }
    output.skip.clone_from(&form.skip);
    output.share = Shared::new(form, &pasted, shared.route).encode();
    Ok(output)
}

/// Each character's race and class ("Tauren Druid"), the main first.
fn who(settings: &Settings) -> Vec<String> {
    settings
        .members
        .iter()
        .map(|member| format!("{} {}", race_name(member.race), class_name(member.class)))
        .collect()
}

/// A group that starts apart: each from its race's starting area.
fn split(settings: &Settings) -> planner::journey::Split {
    planner::journey::Split::new(
        settings
            .members
            .iter()
            .map(|member| starts::start_of(member.race))
            .collect(),
    )
}

/// A group that started apart: "Tauren Druid and Orc Rogue 1-12".
fn apart_name(settings: &Settings, form: &Form) -> String {
    format!("{} 1-{}", who(settings).join(" and "), form.target_level)
}

/// A guide together, from where it started (`start`) along its route: what the Guide and
/// Steps & map tabs show.
#[allow(clippy::too_many_arguments)]
fn together_output(
    simulator: &Simulator<'_>,
    form: &Form,
    pasted: &[Option<&Snapshot>],
    options: &PlanOptions,
    start: &State,
    steps: &[Step],
    reports: &[StepReport],
    mut note: String,
    number: u32,
) -> Output {
    let data = simulator.world().data;
    let settings = simulator.settings();
    let who = who(settings);
    let choices = planner::dungeon::choices(simulator, start, &options.dungeons, &options.skip);
    let levels: Vec<String> = start
        .members
        .iter()
        .map(|character| character.level.to_string())
        .collect();
    let from_level = start
        .members
        .iter()
        .map(|character| character.level)
        .min()
        .unwrap_or(1);
    let dungeon_times = choices
        .iter()
        .map(|choices| planner::dungeon::times(reports, choices))
        .collect();
    let now: Vec<&model::Dungeon> = if form.dungeons_goal() {
        options
            .dungeons
            .iter()
            .filter_map(|plan| data.dungeon(plan.dungeon))
            .collect()
    } else {
        Vec::new()
    };
    if !now.is_empty() {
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
    let unrun: Vec<&str> = now
        .iter()
        .filter(|dungeon| {
            !steps
                .iter()
                .any(|step| *step.inner() == Step::Dungeon(dungeon.id))
        })
        .map(|dungeon| dungeon.name.as_str())
        .collect();
    if !unrun.is_empty() {
        note.push_str(&format!(
            "No run of {} planned from here: {} quests and the chains to them need a higher \
             level, or are done. ",
            listed(&unrun, "or"),
            if unrun.len() == 1 { "its" } else { "their" }
        ));
    }
    let title = (!now.is_empty()).then(|| format!("{} now", dungeons_name(&now)));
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
        settings,
        reports,
        version: 1,
        // The page's version, rather than v1 each time.
        label: Some(BUILD),
        member: 0,
        title: title.as_deref(),
    };
    let rows = guide.rows();
    let figures = Figures {
        seconds: reports.last().map_or(0.0, |last| last.time),
        from_level,
        to_level: reports.last().map_or(from_level, lowest_level),
        quests: turn_ins(reports),
        steps: rows.len(),
    };
    Output {
        number,
        everyone: guide.group_parts().is_some(),
        dungeon_times,
        summary: format!("{note}{}", guide.summary_line()),
        who,
        figures,
        note: note.trim().to_owned(),
        meeting: None,
        rows,
        sections: Vec::new(),
        meetings: Vec::new(),
        skip: BTreeSet::new(),
        share: String::new(),
        markdown: guide.markdown(),
        lua: guide.restedxp(),
        toc: export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        game: game_parts(&guide, &form.skip),
        map: guide.map(),
        characters: characters(guide.group_size(), |member| guide.member_label(member)),
        name,
    }
}

/// A group's characters by name; none alone.
fn characters(size: usize, label: impl Fn(usize) -> String) -> Vec<String> {
    if size > 1 {
        (0..size).map(label).collect()
    } else {
        Vec::new()
    }
}

/// A group that started apart: each alone, then together, in one list and one map.
fn journey_output(
    data: &Dataset,
    journey: &planner::journey::Journey,
    name: String,
    number: u32,
    skip: &BTreeSet<QuestId>,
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
    let game = journey_parts(&guides, skip);
    let last = |guide: &export::Guide<'_>| guide.reports.last().map_or(0.0, |last| last.time);
    let meeting = guides
        .meeting_rows()
        .into_iter()
        .find(|row| row.chosen)
        .map(|row| MeetingSummary {
            level: row.level,
            host: row.host,
            place: row.place,
            alone: alone
                .iter()
                .enumerate()
                .map(|(member, guide)| (guides.member_label(member), last(guide)))
                .collect(),
            together: last(&guides.together),
        });
    let figures = Figures {
        seconds: guides.seconds(),
        from_level: settings
            .members
            .iter()
            .map(|member| member.start_level)
            .min()
            .unwrap_or(1),
        to_level: together.reports.last().map_or(1, lowest_level),
        quests: alone
            .iter()
            .map(|guide| turn_ins(guide.reports))
            .sum::<usize>()
            + turn_ins(&together.reports),
        steps: rows.len(),
    };
    let who = settings
        .members
        .iter()
        .map(|member| format!("{} {}", race_name(member.race), class_name(member.class)))
        .collect();
    Output {
        number,
        // Each alone first: a guide each.
        everyone: false,
        dungeon_times: Vec::new(),
        summary: guides.summary(),
        who,
        figures,
        note: String::new(),
        meeting,
        rows,
        sections,
        meetings: guides.meeting_rows(),
        skip: BTreeSet::new(),
        share: String::new(),
        markdown: guides.markdown(),
        lua: guides.restedxp(),
        toc: export::restedxp_toc(&format!("WoWGuideMaker: {name}"), "Guide.lua"),
        game,
        map: guides.map(),
        characters: characters(guides.group_size(), |member| guides.member_label(member)),
        name,
    }
}

/// A split group's guide strings: each character's alone, then the group's one guide together
/// when RestedXP can tell them apart, else each character's own, alone and together.
fn journey_parts(guides: &export::Journey<'_>, skip: &BTreeSet<QuestId>) -> Vec<GamePart> {
    let parts = guides.all_parts();
    let levels = |part: &export::GuidePart| format!("levels {}–{}", part.levels.0, part.levels.1);
    let mut game = Vec::new();
    for member in 0..guides.group_size() {
        let character = guides.member_label(member);
        match &parts.together {
            // "Copy Druid's guide alone, levels 1–10".
            export::Together::Shared(_) => {
                let alone = &parts.alone[member];
                for part in alone {
                    let label = if alone.len() == 1 {
                        format!("Guide alone, {}", levels(part))
                    } else {
                        format!(
                            "Part {} of {} alone, {}",
                            part.number,
                            part.of,
                            levels(part)
                        )
                    };
                    game.push(GamePart::new(character.clone(), label, part, true, skip));
                }
            }
            // "Copy Warrior 2's part 2 of 2: together, levels 3–5".
            export::Together::Each(_) => {
                let alone = parts.alone[member].len();
                for part in parts.of(member) {
                    let how = if part.number <= alone {
                        "alone"
                    } else {
                        "together"
                    };
                    let label = if part.of == 1 {
                        String::new()
                    } else {
                        format!(
                            "Part {} of {}: {how}, {}",
                            part.number,
                            part.of,
                            levels(&part)
                        )
                    };
                    game.push(GamePart::new(
                        character.clone(),
                        label,
                        &part,
                        part.number <= alone,
                        skip,
                    ));
                }
            }
        }
    }
    // "Copy the guide together, levels 10–12": one for everyone.
    if let export::Together::Shared(shared) = &parts.together {
        for part in shared {
            let label = if shared.len() == 1 {
                format!("The guide together, {}", levels(part))
            } else {
                format!(
                    "Part {} of {} together, {}",
                    part.number,
                    part.of,
                    levels(part)
                )
            };
            game.push(GamePart::new(String::new(), label, part, false, skip));
        }
    }
    game
}

/// Every character's guide strings, part by part: by character in a group, and by part for a
/// long guide.
fn game_parts(guide: &export::Guide<'_>, skip: &BTreeSet<QuestId>) -> Vec<GamePart> {
    // A group's one guide: the same strings for everyone.
    if let Some(parts) = guide.group_parts() {
        return parts
            .into_iter()
            .map(|part| GamePart::new(String::new(), part_label(&part), &part, false, skip))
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
                .map(move |part| {
                    GamePart::new(character.clone(), part_label(&part), &part, false, skip)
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
/// reading the saved guide) can tell which version made it; and the quests skipped
/// (`export::skip_line`), which the addon hands back with the character, so a page that lost
/// its skipped quests gets them back.
fn stamped(text: &str, skip: &BTreeSet<QuestId>) -> String {
    let mut out = String::with_capacity(text.len() + 40);
    let mut done = false;
    for line in text.lines() {
        out.push_str(line);
        out.push('\n');
        if !done && line.starts_with("#version") {
            out.push_str(&format!("-- WoWGuideMaker web app {BUILD}\n"));
            if let Some(skipped) = export::skip_line(skip) {
                out.push_str(&skipped);
                out.push('\n');
            }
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
    pub ask: Ask,
    /// A shared guide's code, for [`Ask::Replay`].
    #[serde(default)]
    pub share: Option<String>,
}

/// What a [`Request`] asks of the worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ask {
    /// A plan ([`Response::Planned`], after [`Response::Progress`] reports).
    Plan,
    /// A shared guide ([`Request::share`]) replayed, not planned ([`replay`]):
    /// [`Response::Planned`], or [`Response::NotReplayed`].
    Replay,
    /// Only the planned dungeons' quests to pick from ([`Response::Choices`]).
    Choices,
    /// Nothing to answer: load the dataset and get its navigation graphs ready
    /// ([`travel::prepare_graph`]). The page asks as it opens, so the first plan waits for
    /// neither the 40 MB download nor the graphs' landmarks.
    Prepare,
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
    /// The planned dungeons' quests, for a request with [`Ask::Choices`].
    Choices {
        number: u32,
        dungeons: Vec<DungeonChoices>,
    },
    /// A shared guide couldn't be replayed: why.
    NotReplayed {
        number: u32,
        error: String,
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
                // As planning reads them: OpenMap's flight points by id, only the items that
                // count.
                let resolved: Vec<Option<Snapshot>> = std::iter::once(request.character.as_ref())
                    .chain(request.others.iter().map(Option::as_ref))
                    .map(|snapshot| snapshot.map(|snapshot| sim::resolved(snapshot, world)))
                    .collect();
                let pasted: Vec<Option<&Snapshot>> = resolved.iter().map(Option::as_ref).collect();
                match request.ask {
                    Ask::Plan => {}
                    Ask::Replay => {
                        let code = request.share.as_deref().unwrap_or_default();
                        scope.respond(
                            id,
                            match replay(world, code, number) {
                                Ok(output) => Response::Planned(Box::new(output)),
                                Err(error) => Response::NotReplayed { number, error },
                            },
                        );
                        return;
                    }
                    Ask::Choices => {
                        let dungeons = dungeon_choices(world, &request.form, &pasted);
                        scope.respond(id, Response::Choices { number, dungeons });
                        return;
                    }
                    Ask::Prepare => return,
                }
                let mut planned = plan(world, &request.form, number, &pasted, &mut |progress| {
                    scope.respond(id, Response::Progress { number, progress })
                });
                planned.skip.clone_from(&request.form.skip);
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
        // What the graphs' searches would set up on the first plan, before it is asked for.
        if let Loading::Ready(world) = self.state {
            for graph in &world.data.navigation {
                travel::prepare_graph(graph);
            }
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
