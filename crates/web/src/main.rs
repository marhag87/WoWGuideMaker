//! The WoWGuideMaker web app: pick a character and settings, plan a route in the browser, read
//! it, and download the guide (Markdown, or a RestedXP guide addon).
//!
//! Everything runs client-side: the dataset is a static file (`dataset.cbor`, from
//! `wgm web-data`), and planning happens in a Web Worker (`web::planning`), so the page stays
//! responsive. Built with Trunk; see `README.md`.

mod map;
mod zip;

use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::file::Blob;
use gloo::file::ObjectUrl;
use gloo::storage::LocalStorage;
use gloo::storage::Storage;
use gloo::timers::callback::Timeout;
use gloo::worker::Spawnable;
use gloo::worker::WorkerBridge;
use model::Class;
use model::Dataset;
use model::DungeonId;
use model::Profession;
use model::QuestId;
use model::Snapshot;
use planner::Progress;
use planner::Stage;
use planner::dungeon::DungeonChoices;
use wasm_bindgen::JsCast;
use web::planning::BUILD;
use web::planning::Cbor;
use web::planning::Companion;
use web::planning::Form;
use web::planning::GamePart;
use web::planning::Output;
use web::planning::PlanWorker;
use web::planning::Request;
use web::planning::Response;
use web::planning::class_name;
use web::planning::default_target;
use web::planning::level_warning;
use web::planning::load_dataset;
use web::planning::race_name;
use web::starts;
use web_sys::HtmlAnchorElement;
use web_sys::HtmlInputElement;
use web_sys::HtmlSelectElement;
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

/// The addon folder name of downloaded RestedXP guides.
const ADDON: &str = "WoWGuideMaker_Guide";

/// The dataset's absolute address, next to the page.
fn dataset_address() -> String {
    let page = gloo::utils::window().location().href().unwrap_or_default();
    web_sys::Url::new_with_base("dataset.cbor", &page)
        .map(|url| url.href())
        .unwrap_or_else(|_| "dataset.cbor".to_owned())
}

/// Wheel movement, in pixels, that makes one step: a mouse notch is about 100.
const WHEEL_NOTCH: f64 = 40.0;

/// The shortest time between two steps by the wheel, so a trackpad's momentum doesn't race.
const WHEEL_PAUSE_MS: f64 = 150.0;

/// Whether a key press is typing into a field, not for the page.
fn typing(event: &web_sys::KeyboardEvent) -> bool {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
        .is_some_and(|element| {
            matches!(element.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
                || element.is_content_editable()
        })
}

/// Following the list, the map shows the selected step and this many after it.
const FOLLOW_STEPS: usize = 10;

/// Browser storage key for the skipped quests, kept between visits.
const SKIP_KEY: &str = "wgm.skip";

/// How strongly quests above the character's level are put off: the planner's
/// `above_level_factor` per level above, with its label.
const PREFERENCES: [(f32, &str); 4] = [
    (1.0, "No preference"),
    (0.8, "Mild"),
    (0.6, "Strong"),
    (0.4, "Very strong"),
];

fn main() {
    yew::Renderer::<App>::new().render();
}

#[derive(Clone, PartialEq)]
enum Data {
    Loading,
    Ready(Rc<Dataset>),
    Failed(String),
}

/// Skipped quests from earlier visits. Storage can be missing or blocked: then none.
fn load_skips() -> BTreeSet<QuestId> {
    LocalStorage::get::<Vec<u32>>(SKIP_KEY)
        .map(|ids| ids.into_iter().map(QuestId).collect())
        .unwrap_or_default()
}

fn save_skips(skip: &BTreeSet<QuestId>) {
    let ids: Vec<u32> = skip.iter().map(|id| id.0).collect();
    let _ = LocalStorage::set(SKIP_KEY, ids);
}

/// A character pasted from the addon, or why it couldn't be read.
#[derive(Clone, PartialEq)]
enum Character {
    None,
    Ready(Rc<Snapshot>),
    Invalid(String),
}

impl Character {
    /// Read a pasted character string; empty text is no character.
    fn read(text: &str) -> Self {
        if text.trim().is_empty() {
            Character::None
        } else {
            match exchange::snapshot::from_string(text) {
                Ok(snapshot) => Character::Ready(Rc::new(snapshot)),
                Err(error) => Character::Invalid(error.to_string()),
            }
        }
    }

    fn snapshot(&self) -> Option<Snapshot> {
        match self {
            Character::Ready(snapshot) => Some(Snapshot::clone(snapshot)),
            _ => None,
        }
    }

    /// Its level, or 1 for a new character.
    fn level(&self) -> u8 {
        match self {
            Character::Ready(snapshot) => snapshot.level.max(1),
            _ => 1,
        }
    }
}

/// Text with `**names**` in bold.
fn rich(text: &str) -> Html {
    text.split("**")
        .enumerate()
        .map(|(index, part)| {
            if index % 2 == 1 {
                html! { <strong>{ part }</strong> }
            } else {
                html! { { part } }
            }
        })
        .collect()
}

/// Offer bytes as a file download.
fn download(name: &str, mime: &str, bytes: &[u8]) {
    let blob = Blob::new_with_options(bytes, Some(mime));
    let url = ObjectUrl::from(blob);
    let document = gloo::utils::document();
    let Ok(element) = document.create_element("a") else {
        return;
    };
    let Ok(link) = element.dyn_into::<HtmlAnchorElement>() else {
        return;
    };
    link.set_href(&url);
    link.set_download(name);
    link.click();
    // Some browsers fetch the file after `click` returns: release the URL only later.
    Timeout::new(60_000, move || drop(url)).forget();
}

/// How far planning has got: a bar, the levels being planned and what the planner is doing.
fn view_progress(progress: Option<&Progress>) -> Html {
    let Some(progress) = progress else {
        return html! {
            <div class="progress" role="status">
                <progress max="1" />
                <span class="hint">{ "Starting…" }</span>
            </div>
        };
    };
    let doing = match progress.stage {
        Stage::Planning => format!("planning the route, at level {}", progress.level),
        Stage::Improving { pass, passes } => {
            format!("improving the route, pass {pass} of {passes}")
        }
        Stage::LongMoves => "taking quests along from earlier visits".to_owned(),
        Stage::Meetings { tried, of } => {
            format!("finding where to meet, {tried} of {of} tried")
        }
    };
    let percent = (progress.done * 100.0).round().clamp(0.0, 100.0);
    html! {
        <div class="progress" role="status">
            <progress max="1" value={progress.done.clamp(0.0, 1.0).to_string()} />
            <span class="hint">{ format!(
                "Levels {}–{}: {doing} · {percent}%",
                progress.from_level, progress.to_level
            ) }</span>
        </div>
    }
}

#[function_component(App)]
fn app() -> Html {
    let data = use_state(|| Data::Loading);
    let form = use_state(|| Form::new(load_skips()));
    let output = use_state(|| None::<Rc<Output>>);
    let planning = use_state(|| false);
    // How far the worker has got with the newest request.
    let progress = use_state(|| None::<Progress>);
    let character = use_state(|| Character::None);
    // The other characters' pasted strings, one per `Form::others`.
    let companions = use_state(Vec::<Character>::new);
    // Zone maps with art, for the guide map's background.
    let art = use_state(|| Rc::new(BTreeSet::<u32>::new()));
    {
        let art = art.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                art.set(Rc::new(web::planning::load_art().await));
            });
            || ()
        });
    }

    // Load the dataset (again, after a failure).
    let load = {
        let data = data.clone();
        Callback::from(move |_: ()| {
            let data = data.clone();
            data.set(Data::Loading);
            yew::platform::spawn_local(async move {
                data.set(match load_dataset("dataset.cbor").await {
                    Ok(dataset) => Data::Ready(Rc::new(dataset)),
                    Err(error) => Data::Failed(error),
                });
            });
        })
    };
    {
        let load = load.clone();
        use_effect_with((), move |_| {
            load.emit(());
            || ()
        });
    }

    // The planning worker, started once and kept for the page's lifetime. Requests are
    // numbered; only the answer to the newest one is shown, and "Planning…" lasts until it
    // comes.
    let requested = use_mut_ref(|| 0u32);
    // The planned dungeons' quests to pick from, asked of the worker whenever the dungeons or
    // the characters change; only the answer to the newest request is shown.
    let choices = use_state(|| None::<Rc<Vec<DungeonChoices>>>);
    let choices_requested = use_mut_ref(|| 0u32);
    let worker = {
        let output = output.clone();
        let planning = planning.clone();
        let progress = progress.clone();
        let requested = requested.clone();
        let choices = choices.clone();
        let choices_requested = choices_requested.clone();
        use_mut_ref(move || {
            PlanWorker::spawner()
                .encoding::<Cbor>()
                .callback(move |response: Response| match response {
                    Response::Progress {
                        number,
                        progress: report,
                    } => {
                        if number == *requested.borrow() {
                            progress.set(Some(report));
                        }
                    }
                    Response::Planned(planned) => {
                        if planned.number < *requested.borrow() {
                            return;
                        }
                        output.set(Some(Rc::new(*planned)));
                        planning.set(false);
                        progress.set(None);
                    }
                    Response::Choices { number, dungeons } => {
                        if number == *choices_requested.borrow() {
                            choices.set(Some(Rc::new(dungeons)));
                        }
                    }
                    Response::Failed(error) => {
                        gloo::console::error!(format!("planning worker: {error}"));
                        planning.set(false);
                        progress.set(None);
                    }
                })
                // Versioned, so a cached worker from another build is never used.
                .spawn(&format!("./worker.js?v={}", env!("WGM_BUILD_ID")))
        })
    };

    {
        let form = form.clone();
        let choices = choices.clone();
        let worker = worker.clone();
        let choices_requested = choices_requested.clone();
        let character = character.clone();
        let companions = companions.clone();
        let key = (
            form.dungeons.clone(),
            form.dungeon_now,
            form.race,
            form.class,
            form.others.clone(),
            (*character).clone(),
            (*companions).clone(),
            matches!(*data, Data::Ready(_)),
        );
        use_effect_with(key, move |key| {
            let (dungeons, now, .., ready) = key;
            if !*ready || (dungeons.is_empty() && now.is_none()) {
                choices.set(None);
            } else {
                let number = *choices_requested.borrow() + 1;
                *choices_requested.borrow_mut() = number;
                let bridge: std::cell::Ref<'_, WorkerBridge<PlanWorker>> = worker.borrow();
                bridge.send(Request {
                    number,
                    form: (*form).clone(),
                    character: character.snapshot(),
                    others: companions.iter().map(Character::snapshot).collect(),
                    dataset: dataset_address(),
                    choices_only: true,
                });
            }
            || ()
        });
    }

    // The target follows the characters: 20, or 10 levels above the lowest pasted one when
    // that's higher, until the player sets it themselves.
    let start_level = companions
        .iter()
        .map(Character::level)
        .fold(character.level(), u8::min);
    let target_edited = use_mut_ref(|| false);
    {
        let form = form.clone();
        let target_edited = target_edited.clone();
        use_effect_with(start_level, move |&start_level| {
            if !*target_edited.borrow() {
                let mut next = (*form).clone();
                next.target_level = default_target(start_level);
                if next != *form {
                    form.set(next);
                }
            }
            || ()
        });
    }
    let on_target = {
        let form = form.clone();
        let target_edited = target_edited.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            *target_edited.borrow_mut() = true;
            let mut next = (*form).clone();
            next.target_level = input
                .value()
                .parse::<u8>()
                .unwrap_or(next.target_level)
                .clamp(2, 60);
            form.set(next);
        })
    };

    let update = |change: fn(&mut Form, String)| {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let value = event
                .target_dyn_into::<HtmlSelectElement>()
                .map(|select| select.value())
                .or_else(|| {
                    event
                        .target_dyn_into::<HtmlInputElement>()
                        .map(|input| input.value())
                })
                .unwrap_or_default();
            let mut next = (*form).clone();
            change(&mut next, value);
            form.set(next);
        })
    };
    let toggle = |profession: Profession, camping: bool| {
        let form = form.clone();
        Callback::from(move |_: Event| {
            let mut next = (*form).clone();
            let set = if camping {
                &mut next.camping
            } else {
                &mut next.professions
            };
            if !set.remove(&profession) {
                set.insert(profession);
            }
            form.set(next);
        })
    };

    // Plan with these settings, in the worker.
    let run = {
        let data = data.clone();
        let output = output.clone();
        let planning = planning.clone();
        let progress = progress.clone();
        let character = character.clone();
        let companions = companions.clone();
        let worker = worker.clone();
        let requested = requested.clone();
        Callback::from(move |form: Form| {
            if !matches!(*data, Data::Ready(_)) {
                return;
            }
            planning.set(true);
            progress.set(None);
            let pasted = character.snapshot();
            let others = companions.iter().map(Character::snapshot).collect();
            let shown = output.as_ref().map_or(0, |previous| previous.number);
            let number = (*requested.borrow()).max(shown) + 1;
            *requested.borrow_mut() = number;
            let bridge: std::cell::Ref<'_, WorkerBridge<PlanWorker>> = worker.borrow();
            bridge.send(Request {
                number,
                form,
                character: pasted,
                others,
                dataset: dataset_address(),
                choices_only: false,
            });
        })
    };
    let on_plan = {
        let form = form.clone();
        let run = run.clone();
        Callback::from(move |_: MouseEvent| run.emit((*form).clone()))
    };
    // Skip a quest, or take it back, and re-plan when a guide is showing.
    let set_skip = {
        let form = form.clone();
        let output = output.clone();
        let run = run.clone();
        Callback::from(move |(id, skip): (QuestId, bool)| {
            let mut next = (*form).clone();
            if skip {
                next.skip.insert(id);
            } else {
                next.skip.remove(&id);
            }
            save_skips(&next.skip);
            form.set(next.clone());
            if output.is_some() {
                run.emit(next);
            }
        })
    };

    // Pick a dungeon's quest or leave it out: skipped like any other, without re-planning.
    let pick = {
        let form = form.clone();
        Callback::from(move |(id, skip): (QuestId, bool)| {
            let mut next = (*form).clone();
            if skip {
                next.skip.insert(id);
            } else {
                next.skip.remove(&id);
            }
            save_skips(&next.skip);
            form.set(next);
        })
    };

    let status = match &*data {
        Data::Loading => html! { <p class="status">{ "Loading quest data…" }</p> },
        Data::Failed(error) => {
            let load = load.clone();
            html! {
                <p class="status error">
                    { format!("Couldn't load the quest data: {error}") }
                    <button class="retry" onclick={Callback::from(move |_: MouseEvent| load.emit(()))}>
                        { "Try again" }
                    </button>
                </p>
            }
        }
        Data::Ready(dataset) => html! {
            <p class="status">{ format!("Quest data: {}", dataset.meta.version) }</p>
        },
    };

    let ready = matches!(*data, Data::Ready(_));
    let busy = *planning;
    let current = (*form).clone();

    html! {
        <main>
            <header>
                <h1>{ "WoWGuideMaker" }</h1>
                <p class="lede">{ "Leveling guides for World of Warcraft: Forever, planned for your character." }</p>
                { status }
                <p class="version" title="The commit this page was built from">{ format!("Version {BUILD}") }</p>
            </header>
            { view_character(&character) }
            <section class="form">
                <label>{ "Race" }
                    <select onchange={update(|form, value| {
                        if let Some((race, ..)) = starts::STARTS.iter().find(|(race, ..)| format!("{race:?}") == value) {
                            form.race = *race;
                            // A group is of one faction.
                            for other in &mut form.others {
                                if other.race.faction() != race.faction() {
                                    other.race = *race;
                                }
                            }
                        }
                    })}>
                        { for starts::STARTS.iter().map(|(race, place, _)| html! {
                            <option value={format!("{race:?}")} selected={*race == current.race}>
                                { format!("{} ({place})", race_name(*race)) }
                            </option>
                        }) }
                    </select>
                </label>
                <label>{ "Class" }
                    <select onchange={update(|form, value| {
                        if let Some(class) = Class::ALL.into_iter().find(|class| format!("{class:?}") == value) {
                            form.class = class;
                        }
                    })}>
                        { for Class::ALL.into_iter().map(|class| html! {
                            <option value={format!("{class:?}")} selected={class == current.class}>
                                { class_name(class) }
                            </option>
                        }) }
                    </select>
                </label>
                { view_group(&form, &companions) }
                <label>{ "Target level" }
                    <input type="number" min="2" max="60" value={current.target_level.to_string()}
                        disabled={current.dungeon_now.is_some()}
                        onchange={on_target} />
                </label>
                { view_dungeon_now(&data, &form) }
                <label>{ "Highest quest level" }
                    <select onchange={update(|form, value| form.max_above = value.parse().unwrap_or(2))}>
                        { for (0..=4u8).map(|above| html! {
                            <option value={above.to_string()} selected={above == current.max_above}>
                                { match above {
                                    0 => "Your level".to_owned(),
                                    1 => "1 level above you".to_owned(),
                                    n => format!("{n} levels above you"),
                                } }
                            </option>
                        }) }
                    </select>
                </label>
                <label>{ "Prefer quests at your level" }
                    <select onchange={update(|form, value| {
                        if let Some((factor, _)) = PREFERENCES.iter().find(|(_, name)| *name == value) {
                            form.prefer_lower = *factor;
                        }
                    })}>
                        { for PREFERENCES.iter().map(|(factor, name)| html! {
                            <option value={*name} selected={*factor == current.prefer_lower}
                                title={format!("Quests above your level count ×{factor} per level")}>
                                { *name }
                            </option>
                        }) }
                    </select>
                </label>
                <label class="check group-quests"
                    title="Elite quests, meant for a group. On when there's more than one character, until you change it.">
                    <input type="checkbox" checked={current.group_quests()}
                        onchange={{
                            let form = form.clone();
                            Callback::from(move |event: Event| {
                                let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                                    return;
                                };
                                let mut next = (*form).clone();
                                next.group_quests = Some(input.checked());
                                form.set(next);
                            })
                        }} />
                    { "Group quests (elites)" }
                </label>
                <fieldset>
                    <legend>{ "Professions" }</legend>
                    { for Profession::ALL.into_iter().map(|profession| html! {
                        <label class="check">
                            <input type="checkbox" checked={current.professions.contains(&profession)}
                                onchange={toggle(profession, false)} />
                            { profession.name() }
                        </label>
                    }) }
                </fieldset>
                <fieldset>
                    <legend>{ "Camping 101 recipes" }</legend>
                    <p class="hint">{ "Do these professions' Camping 101 quest for its recipe, skill-up included." }</p>
                    { for current.professions.iter().map(|profession| html! {
                        <label class="check">
                            <input type="checkbox" checked={current.camping.contains(profession)}
                                onchange={toggle(*profession, true)} />
                            { profession.name() }
                        </label>
                    }) }
                </fieldset>
                { view_dungeons(&data, &form) }
                { view_dungeon_runs(&form) }
                { view_dungeon_quests(&data, &current, choices.as_deref(), output.as_deref(), &pick) }
                <label class="check">
                    <input type="checkbox" checked={current.improve}
                        onchange={{
                            let form = form.clone();
                            Callback::from(move |_: Event| {
                                let mut next = (*form).clone();
                                next.improve = !next.improve;
                                form.set(next);
                            })
                        }} />
                    { "Improve the route (slower to plan)" }
                </label>
                { view_skipped(&data, &current.skip, &set_skip) }
                <button onclick={on_plan} disabled={!ready || busy}>
                    { if busy { "Planning…" } else { "Plan my guide" } }
                </button>
                { if busy { view_progress(progress.as_ref()) } else { html! {} } }
            </section>
            { match &*output {
                Some(guide) => html! {
                    <GuideView key={guide.number} guide={guide.clone()} set_skip={set_skip.clone()} {busy}
                        art={(*art).clone()} />
                },
                None => html! {},
            } }
            <footer>
                <p>
                    { "Open source (GPL-3.0). Quest data from QuestieDB. Flight network and transports from " }
                    <a href="https://github.com/openmap-world/openmap">{ "OpenMap" }</a>
                    { ", Copyright (c) 2026 OpenMap contributors (" }
                    <a href="OpenMap-MIT.txt">{ "MIT licence" }</a>
                    { "). Not affiliated with Blizzard Entertainment, Questie or OpenMap." }
                </p>
            </footer>
        </main>
    }
}

/// Paste a character from the addon (`/wgm`, Copy my character) to plan from where it is.
fn view_character(character: &UseStateHandle<Character>) -> Html {
    let on_paste = {
        let character = character.clone();
        Callback::from(move |event: InputEvent| {
            let Some(area) = event.target_dyn_into::<HtmlTextAreaElement>() else {
                return;
            };
            character.set(Character::read(&area.value()));
        })
    };
    let summary = match &**character {
        Character::None => html! {
            <p class="hint">{ "Optional: in game, left-click the WoWGuideMaker minimap button (or /wgm, Copy my character), press Ctrl+C, and paste it here to plan from where you are." }</p>
        },
        Character::Invalid(error) => html! { <p class="hint error">{ error }</p> },
        Character::Ready(snapshot) => html! {
            <p class="character-summary">{ summary_of(snapshot) }</p>
        },
    };
    html! {
        <section class="character">
            <label for="character">{ "Your character" }</label>
            <textarea id="character" rows="3" placeholder="WGM1S:…" oninput={on_paste} />
            { summary }
        </section>
    }
}

/// "Dalrin: Night Elf Priest level 5 (179 / 2800 XP), 11 quests done, 2 in the log".
fn summary_of(snapshot: &Snapshot) -> String {
    format!(
        "{}: {} {} level {} ({} / {} XP), {} quests done, {} in the log",
        if snapshot.character.is_empty() {
            "Your character"
        } else {
            snapshot.character.as_str()
        },
        snapshot.race.map_or("?".to_owned(), race_name),
        snapshot.class.map_or("?".to_owned(), class_name),
        snapshot.level,
        snapshot.xp,
        snapshot.xp_max,
        snapshot.completed.len(),
        snapshot.log.len(),
    )
}

/// The rest of the group, for multiboxing or a static group: each character's race and class
/// (the main's faction), and optionally its pasted string, with Add and Remove.
fn view_group(form: &UseStateHandle<Form>, companions: &UseStateHandle<Vec<Character>>) -> Html {
    let faction = form.race.faction();
    let add = {
        let form = form.clone();
        let companions = companions.clone();
        Callback::from(move |_: MouseEvent| {
            let mut next = (*form).clone();
            next.others.push(Companion {
                race: next.race,
                class: next.class,
            });
            form.set(next);
            let mut pasted = (*companions).clone();
            pasted.push(Character::None);
            companions.set(pasted);
        })
    };
    let remove = |index: usize| {
        let form = form.clone();
        let companions = companions.clone();
        Callback::from(move |_: MouseEvent| {
            let mut next = (*form).clone();
            if index < next.others.len() {
                next.others.remove(index);
            }
            form.set(next);
            let mut pasted = (*companions).clone();
            if index < pasted.len() {
                pasted.remove(index);
            }
            companions.set(pasted);
        })
    };
    let change = |index: usize, change: fn(&mut Companion, &str)| {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            let mut next = (*form).clone();
            if let Some(other) = next.others.get_mut(index) {
                change(other, &select.value());
            }
            form.set(next);
        })
    };
    let apart = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            let mut next = (*form).clone();
            next.apart = input.checked();
            form.set(next);
        })
    };
    let paste = |index: usize| {
        let companions = companions.clone();
        Callback::from(move |event: InputEvent| {
            let Some(area) = event.target_dyn_into::<HtmlTextAreaElement>() else {
                return;
            };
            let mut pasted = (*companions).clone();
            if let Some(slot) = pasted.get_mut(index) {
                *slot = Character::read(&area.value());
            }
            companions.set(pasted);
        })
    };
    html! {
        <fieldset class="group">
            <legend>{ "Group" }</legend>
            <p class="hint">{ "Multiboxing or a static group: add the others. They share one guide (a guide each when two have the same race and class), and they start where the first one is. Paste a character string to plan one from where it is." }</p>
            { for form.others.iter().enumerate().map(|(index, other)| {
                let pasted = companions.get(index).cloned().unwrap_or(Character::None);
                html! {
                    <div class="companion">
                        <label>{ "Race" }
                            <select onchange={change(index, |other, value| {
                                if let Some((race, ..)) = starts::STARTS.iter().find(|(race, ..)| format!("{race:?}") == value) {
                                    other.race = *race;
                                }
                            })}>
                                { for starts::STARTS.iter().filter(|(race, ..)| race.faction() == faction).map(|(race, ..)| html! {
                                    <option value={format!("{race:?}")} selected={*race == other.race}>
                                        { race_name(*race) }
                                    </option>
                                }) }
                            </select>
                        </label>
                        <label>{ "Class" }
                            <select onchange={change(index, |other, value| {
                                if let Some(class) = Class::ALL.into_iter().find(|class| format!("{class:?}") == value) {
                                    other.class = class;
                                }
                            })}>
                                { for Class::ALL.into_iter().map(|class| html! {
                                    <option value={format!("{class:?}")} selected={class == other.class}>
                                        { class_name(class) }
                                    </option>
                                }) }
                            </select>
                        </label>
                        <textarea rows="1" placeholder="WGM1S:… (optional)" oninput={paste(index)} />
                        { match &pasted {
                            Character::None => html! {},
                            Character::Invalid(error) => html! { <p class="hint error">{ error }</p> },
                            Character::Ready(snapshot) => html! {
                                <p class="companion-summary">{ summary_of(snapshot) }</p>
                            },
                        } }
                        <button class="remove" onclick={remove(index)}>{ "Remove" }</button>
                    </div>
                }
            }) }
            <button class="add" onclick={add}>{ "Add a character" }</button>
            if !form.others.is_empty() {
                <label class="apart">
                    <input type="checkbox" checked={form.apart} onchange={apart} />
                    { "Start in their own zones" }
                </label>
                <p class="hint">{ "Each levels alone from its own race's start first, one after the other; then the others run to one of them. The planner picks the level and place they meet: the quickest, without running past mobs far above them. Not with pasted characters, who start where they are." }</p>
            }
        </fieldset>
    }
}

/// The meetings a group starting apart could have, each with its times, the chosen one marked.
fn view_meetings(meetings: &[export::MeetingRow]) -> Html {
    if meetings.is_empty() {
        return html! {};
    }
    html! {
        <details class="meetings" open=true>
            <summary>{ "Where to meet" }</summary>
            <p class="hint">{ "Tried at each level with each character as the host, alone one after the other, then together planned quickly to compare. The guide is the chosen one, planned in full." }</p>
            <table>
                <thead>
                    <tr>
                        <th>{ "Level" }</th>
                        <th>{ "Meet the" }</th>
                        <th>{ "Where" }</th>
                        <th>{ "Alone" }</th>
                        <th>{ "Run" }</th>
                        <th>{ "Together" }</th>
                        <th>{ "In all" }</th>
                        <th />
                    </tr>
                </thead>
                <tbody>
                    { for meetings.iter().map(|row| html! {
                        <tr class={classes!(row.chosen.then_some("chosen"))}>
                            <td>{ row.level }</td>
                            <td>{ &row.host }</td>
                            <td>{ &row.place }</td>
                            <td>{ &row.alone }</td>
                            <td>{ &row.run }</td>
                            <td>{ &row.together }</td>
                            <td>{ &row.total }</td>
                            <td class="note">{ match (row.chosen, row.note.is_empty()) {
                                (true, true) => "Chosen".to_owned(),
                                (true, false) => format!("Chosen. {}", row.note),
                                (false, _) => row.note.clone(),
                            } }</td>
                        </tr>
                    }) }
                </tbody>
            </table>
        </details>
    }
}

/// A guide string's copy button: "Copy part 2 of 9: levels 14–19", "Copy Rogue's guide",
/// "Copy Rogue's part 2 of 9: levels 14–19".
fn copy_label(part: &GamePart) -> String {
    match (part.character.as_str(), part.label.as_str()) {
        ("", label) => format!("Copy {}", label.to_lowercase()),
        (character, "") => format!("Copy {character}'s guide"),
        (character, label) => format!("Copy {character}'s {}", label.to_lowercase()),
    }
}

/// Put text on the clipboard, and select it in `area` so Ctrl+C works too.
fn copy_text(text: &str, area: Option<HtmlTextAreaElement>) {
    if let Some(area) = area {
        area.select();
    }
    if let Some(window) = web_sys::window() {
        let _ = window.navigator().clipboard().write_text(text);
    }
}

/// A dungeon's name with the group finder's levels: "Wailing Caverns (15–24)".
fn dungeon_label(dungeon: &model::Dungeon) -> String {
    match dungeon.levels {
        Some(levels) => format!("{} ({}–{})", dungeon.name, levels.min, levels.max),
        None => dungeon.name.clone(),
    }
}

/// "Dungeon now": a guide for one dungeon alone, from where you are, instead of a leveling
/// guide.
fn view_dungeon_now(data: &UseStateHandle<Data>, form: &UseStateHandle<Form>) -> Html {
    let Data::Ready(dataset) = &**data else {
        return html! {};
    };
    let dungeons = web::planning::plannable_dungeons(dataset);
    if dungeons.is_empty() {
        return html! {};
    }
    let on_change = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            let mut next = (*form).clone();
            next.dungeon_now = select.value().parse().ok().map(DungeonId);
            form.set(next);
        })
    };
    html! {
        <label class="dungeon-now"
            title="A guide for this dungeon alone, from where you are: every quest for it and the chains leading there, the run with a group of five, then the hand-ins. No other quests, whatever the target level.">
            { "Dungeon now" }
            <select onchange={on_change}>
                <option value="" selected={form.dungeon_now.is_none()}>
                    { "None: a leveling guide" }
                </option>
                { for dungeons.into_iter().map(|dungeon| html! {
                    <option value={dungeon.id.0.to_string()}
                        selected={form.dungeon_now == Some(dungeon.id)}>
                        { dungeon_label(dungeon) }
                    </option>
                }) }
            </select>
        </label>
    }
}

/// Dungeons to run along the way, each a box: their quests and chains taken when passed, the
/// run at the level of its quests. Not with a dungeon now.
fn view_dungeons(data: &UseStateHandle<Data>, form: &UseStateHandle<Form>) -> Html {
    let Data::Ready(dataset) = &**data else {
        return html! {};
    };
    let dungeons = web::planning::plannable_dungeons(dataset);
    if dungeons.is_empty() || form.dungeon_now.is_some() {
        return html! {};
    }
    let toggle = |id: DungeonId| {
        let form = form.clone();
        Callback::from(move |_: Event| {
            let mut next = (*form).clone();
            if !next.dungeons.remove(&id) {
                next.dungeons.insert(id);
            }
            form.set(next);
        })
    };
    html! {
        <fieldset class="dungeons">
            <legend>{ "Dungeons along the way" }</legend>
            <p class="hint">{ "Their quests and the chains leading to them are picked up as you pass, and each is run at the level of its quests: what's still missing first, then the run, then the hand-ins, then on with leveling." }</p>
            { for dungeons.into_iter().map(|dungeon| html! {
                <label class="check" data-dungeon={dungeon.id.0.to_string()}>
                    <input type="checkbox" checked={form.dungeons.contains(&dungeon.id)}
                        onchange={toggle(dungeon.id)} />
                    { dungeon_label(dungeon) }
                </label>
            }) }
        </fieldset>
    }
}

/// How dungeons are run, once one is planned: minutes at each, and whether boosted.
fn view_dungeon_runs(form: &UseStateHandle<Form>) -> Html {
    if !form.any_dungeon() {
        return html! {};
    }
    let on_minutes = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            if let Ok(minutes) = input.value().parse::<u16>() {
                let mut next = (*form).clone();
                next.dungeon_minutes = minutes.clamp(5, 600);
                form.set(next);
            }
        })
    };
    let on_boosted = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            let mut next = (*form).clone();
            next.boosted = input.checked();
            form.set(next);
        })
    };
    html! {
        <fieldset class="dungeon-runs">
            <legend>{ "Dungeon runs" }</legend>
            <label title="From reaching the entrance to coming out: getting a group together and the run. The same for every dungeon.">
                { "Minutes at a dungeon" }
                <input type="number" min="5" max="600" value={form.dungeon_minutes.to_string()}
                    onchange={on_minutes} />
            </label>
            <label class="check" title="Carried through by a much higher character: the kills give you no XP, only the quests do.">
                <input type="checkbox" checked={form.boosted} onchange={on_boosted} />
                { "Boosted: no kill XP, only quests" }
            </label>
        </fieldset>
    }
}

/// The planned dungeons' quests, to pick which to do: each with the chain before it and what
/// follows, the XP of it all and, for a dungeon now, how far it is from your level; once
/// planned, what it took in the guide.
fn view_dungeon_quests(
    data: &Data,
    form: &Form,
    choices: Option<&Vec<DungeonChoices>>,
    output: Option<&Output>,
    pick: &Callback<(QuestId, bool)>,
) -> Html {
    let (Data::Ready(dataset), Some(choices)) = (data, choices) else {
        return html! {};
    };
    let name = |id: QuestId| {
        dataset
            .quest(id)
            .map_or(id.to_string(), |quest| quest.name.clone())
    };
    let names = |ids: &[QuestId]| {
        ids.iter()
            .map(|id| name(*id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let rate = |spent: &planner::dungeon::Spent| {
        spent
            .xp_per_hour()
            .map_or(String::new(), |rate| format!(", {rate:.0} XP/h"))
    };
    let now = form.dungeon_now.is_some();
    let shown = choices.iter().filter(|dungeon| match form.dungeon_now {
        Some(id) => dungeon.dungeon == id,
        None => form.dungeons.contains(&dungeon.dungeon),
    });
    html! {
        <>
        { for shown.map(|dungeon| {
            let title = dataset
                .dungeon(dungeon.dungeon)
                .map_or(dungeon.dungeon.to_string(), |found| found.name.clone());
            let times = output.and_then(|output| {
                output
                    .dungeon_times
                    .iter()
                    .find(|times| times.dungeon == dungeon.dungeon)
            });
            let when = match dungeon.level {
                0 => "now".to_owned(),
                level => format!("the run at level {level}"),
            };
            html! {
                <fieldset class="dungeon-quests" data-dungeon={dungeon.dungeon.0.to_string()}>
                    <legend>{ format!("{title} quests") }</legend>
                    <p class="hint">{ format!(
                        "Untick the ones you don't want. XP at level {} ({when}), the chain before each and what follows included.",
                        dungeon.xp_level
                    ) }</p>
                    { for dungeon.quests.iter().map(|choice| {
                        let id = choice.quest;
                        let on_change = {
                            let pick = pick.clone();
                            Callback::from(move |event: Event| {
                                if let Some(input) = event.target_dyn_into::<HtmlInputElement>() {
                                    pick.emit((id, !input.checked()));
                                }
                            })
                        };
                        // " (22) · after The Forgotten Pools, ... · then ... · 5585 XP"
                        let mut details = dataset
                            .quest(id)
                            .map(|quest| format!(" ({})", quest.level))
                            .unwrap_or_default();
                        if !choice.chain.is_empty() {
                            details.push_str(&format!(" · after {}", names(&choice.chain)));
                        }
                        if !choice.follow_ups.is_empty() {
                            details.push_str(&format!(" · then {}", names(&choice.follow_ups)));
                        }
                        if choice.started_inside {
                            details.push_str(" · starts inside");
                        }
                        details.push_str(&format!(" · {} XP", choice.xp));
                        let warnings: Vec<String> = if now {
                            choice
                                .all()
                                .filter_map(|other| {
                                    let warning = level_warning(dataset, other, dungeon.xp_level)?;
                                    Some(if other == id {
                                        warning
                                    } else {
                                        format!("{}: {warning}", name(other))
                                    })
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let planned = times
                            .and_then(|times| times.quests.iter().find(|(quest, _)| *quest == id))
                            .map(|(_, spent)| {
                                format!(
                                    " · planned {} XP in {}{}",
                                    spent.xp,
                                    export::clock(spent.seconds),
                                    rate(spent)
                                )
                            });
                        html! {
                            <label class="check quest-choice">
                                <input type="checkbox" data-quest={id.0.to_string()}
                                    checked={!form.skip.contains(&id)} onchange={on_change} />
                                <span>
                                    <strong>{ name(id) }</strong>
                                    { details }
                                    { for warnings.iter().map(|warning| html! {
                                        <span class="warning">{ format!(" · {warning}") }</span>
                                    }) }
                                    { planned.map(|planned| html! { <span class="hint">{ planned }</span> }) }
                                </span>
                            </label>
                        }
                    }) }
                    { times.map(|times| {
                        let run = times
                            .run
                            .map(|run| format!("The run: {} XP in {}{}. ", run.xp, export::clock(run.seconds), rate(&run)))
                            .unwrap_or_else(|| "No run planned. ".to_owned());
                        html! {
                            <p class="hint dungeon-total">{ format!(
                                "{run}All of it: {} XP in {}{}.",
                                times.total.xp,
                                export::clock(times.total.seconds),
                                rate(&times.total)
                            ) }</p>
                        }
                    }) }
                </fieldset>
            }
        }) }
        </>
    }
}

/// The skipped quests, each with a button to plan it again.
fn view_skipped(
    data: &UseStateHandle<Data>,
    skip: &BTreeSet<QuestId>,
    set_skip: &Callback<(QuestId, bool)>,
) -> Html {
    if skip.is_empty() {
        return html! {};
    }
    let name = |id: QuestId| match &**data {
        Data::Ready(dataset) => dataset
            .quest(id)
            .map_or(id.to_string(), |quest| quest.name.clone()),
        _ => id.to_string(),
    };
    html! {
        <fieldset class="skipped">
            <legend>{ "Skipped quests" }</legend>
            <p class="hint">{ "Never planned; kept in this browser. Quests already in your log are abandoned." }</p>
            <ul>
                { for skip.iter().map(|&id| {
                    let set_skip = set_skip.clone();
                    html! {
                        <li data-quest={id.0.to_string()}>
                            { name(id) }
                            <button class="unskip" title="Plan this quest again"
                                onclick={Callback::from(move |_: MouseEvent| set_skip.emit((id, false)))}>
                                { "Unskip" }
                            </button>
                        </li>
                    }
                }) }
            </ul>
        </fieldset>
    }
}

#[derive(Properties)]
struct GuideProps {
    guide: Rc<Output>,
    set_skip: Callback<(QuestId, bool)>,
    busy: bool,
    /// Zone maps with art.
    art: Rc<BTreeSet<u32>>,
}

// By pointer: comparing a 1-60 guide's contents on every render of the page would be slow, and
// a new plan is always a new `Rc`.
impl PartialEq for GuideProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.guide, &other.guide)
            && self.set_skip == other.set_skip
            && self.busy == other.busy
            && Rc::ptr_eq(&self.art, &other.art)
    }
}

/// One step of the list, with the level header before it when the level changes.
#[derive(Properties)]
struct StepRowProps {
    guide: Rc<Output>,
    /// Index into `guide.rows`.
    index: usize,
    selected: bool,
    busy: bool,
    pick: Callback<usize>,
    hover: Callback<Option<usize>>,
    set_skip: Callback<(QuestId, bool)>,
}

// A component per row, so that picking or hovering a step re-renders only the rows it
// changes: a 1-60 guide has over 2,000.
impl PartialEq for StepRowProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.guide, &other.guide)
            && self.index == other.index
            && self.selected == other.selected
            && self.busy == other.busy
            && self.pick == other.pick
            && self.hover == other.hover
            && self.set_skip == other.set_skip
    }
}

#[function_component(StepRow)]
fn step_row(props: &StepRowProps) -> Html {
    let rows = &props.guide.rows;
    let row = &rows[props.index];
    let number = row.number;
    let section = props
        .guide
        .sections
        .iter()
        .find(|(first, _)| *first == number)
        .map(|(_, title)| html! { <li class="section">{ title }</li> });
    let header =
        (props.index == 0 || section.is_some() || rows[props.index - 1].level != row.level)
            .then(|| html! { <li class="level">{ format!("Level {}", row.level) }</li> });
    let select = props.pick.reform(move |_: MouseEvent| number);
    let enter = props.hover.reform(move |_: MouseEvent| Some(number));
    let leave = props.hover.reform(|_: MouseEvent| None);
    html! {
        <>
            { section.unwrap_or_default() }
            { header.unwrap_or_default() }
            <li class={classes!("step", props.selected.then_some("selected"))}
                data-step={number.to_string()}
                onclick={select} onmouseenter={enter} onmouseleave={leave}>
                <span class="number">{ row.number }</span>
                <span class="text">{ rich(&row.text) }</span>
                <span class="place">{ &row.place }</span>
                <span class="time">{ &row.time }</span>
                if row.travel.is_some() || row.on_the_way.is_some() {
                    // One cell for both notes, one under the other.
                    <span class="notes">
                        { row.travel.as_deref().map(|travel| html! {
                            <span class="note travel">{ travel }</span>
                        }).unwrap_or_default() }
                        { row.on_the_way.as_deref().map(|note| html! {
                            <span class="note">{ rich(note) }</span>
                        }).unwrap_or_default() }
                    </span>
                }
                { row.quest.map(|id| {
                    let set_skip = props.set_skip.clone();
                    html! {
                        <button class="skip" data-quest={id.0.to_string()} disabled={props.busy}
                            title="Never plan this quest (not available, or not wanted) and re-plan"
                            onclick={Callback::from(move |event: MouseEvent| {
                                event.stop_propagation();
                                set_skip.emit((id, true));
                            })}>
                            { "Skip" }
                        </button>
                    }
                }).unwrap_or_default() }
            </li>
        </>
    }
}

/// The planned guide: downloads, the steps, and the map beside them. Clicking a step shows it
/// on the map; clicking the map picks the step in the list.
#[function_component(GuideView)]
fn guide_view(props: &GuideProps) -> Html {
    let guide = &props.guide;
    let set_skip = &props.set_skip;
    let busy = props.busy;
    // Following the list (the default): the step at the scroll line is selected, and the map
    // shows it and the next few. Or the whole route.
    let follow = use_state(|| true);
    let selected = use_state_eq(|| Some(1usize));
    let hovered = use_state_eq(|| None::<usize>);
    let route = {
        let guide = guide.clone();
        // The component is keyed by the plan's number: a new plan, a new map.
        use_memo((), move |_| guide.map.clone())
    };
    // Scrolling moves the selection. After a step is picked, the page scrolls to it; the
    // rows passed on the way don't count until it gets there (or a moment has passed).
    let aiming = use_mut_ref(|| None::<usize>);
    {
        let selected = selected.clone();
        let aiming = aiming.clone();
        use_effect_with(*follow, move |&follow| {
            let listener = follow.then(|| {
                gloo::events::EventListener::new(&gloo::utils::window(), "scroll", move |_| {
                    let Some(number) = map::step_at_scroll_line() else {
                        return;
                    };
                    let mut aim = aiming.borrow_mut();
                    match *aim {
                        Some(target) if target != number => return,
                        Some(_) => *aim = None,
                        None => {}
                    }
                    selected.set(Some(number));
                })
            });
            move || drop(listener)
        });
    }
    // Picking a step (in the list or on the map) scrolls its row to the scroll line, so
    // scrolling and picking agree.
    // The same callback from render to render (until following changes), so the rows that
    // get it don't re-render.
    let pick = {
        let selected = selected.clone();
        let aiming = aiming.clone();
        use_callback(*follow, move |number: usize, &following| {
            selected.set(Some(number));
            if following {
                *aiming.borrow_mut() = Some(number);
                let aiming = aiming.clone();
                Timeout::new(1500, move || {
                    aiming.borrow_mut().take_if(|target| *target == number);
                })
                .forget();
                map::scroll_to_step(number);
            }
        })
    };
    let hover = {
        let hovered = hovered.clone();
        use_callback((), move |number: Option<usize>, _| hovered.set(number))
    };
    let on_map_select = {
        let pick = pick.clone();
        let follow = follow.clone();
        Callback::from(move |number: usize| {
            pick.emit(number);
            if !*follow {
                map::scroll_to_step(number);
            }
        })
    };
    let toggle_follow = {
        let follow = follow.clone();
        Callback::from(move |_: MouseEvent| follow.set(!*follow))
    };
    // Stepping by hand: the left and right arrow keys, and (following the list) the mouse
    // wheel over the list, one step a notch. Scrolling by position could pass two rows in one
    // notch.
    let list = use_node_ref();
    let wheel_sum = use_mut_ref(|| 0.0_f64);
    let wheel_stepped_at = use_mut_ref(|| f64::NEG_INFINITY);
    {
        let list = list.clone();
        let step_to = on_map_select.clone();
        let last = guide.rows.len();
        use_effect_with((*selected, *follow), move |&(selected, following)| {
            let current = selected.unwrap_or(1);
            let keys = {
                let step_to = step_to.clone();
                gloo::events::EventListener::new_with_options(
                    &gloo::utils::window(),
                    "keydown",
                    gloo::events::EventListenerOptions::enable_prevent_default(),
                    move |event| {
                        let Some(event) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                            return;
                        };
                        if event.alt_key()
                            || event.ctrl_key()
                            || event.meta_key()
                            || event.shift_key()
                            || typing(event)
                        {
                            return;
                        }
                        let next = match event.key().as_str() {
                            "ArrowRight" if current < last => current + 1,
                            "ArrowLeft" if current > 1 => current - 1,
                            _ => return,
                        };
                        event.prevent_default();
                        step_to.emit(next);
                    },
                )
            };
            let wheel = following
                .then(|| list.cast::<web_sys::Element>())
                .flatten()
                .map(|list| {
                    gloo::events::EventListener::new_with_options(
                        &list,
                        "wheel",
                        gloo::events::EventListenerOptions::enable_prevent_default(),
                        move |event| {
                            let Some(event) = event.dyn_ref::<web_sys::WheelEvent>() else {
                                return;
                            };
                            let delta = event.delta_y()
                                * match event.delta_mode() {
                                    web_sys::WheelEvent::DOM_DELTA_LINE => 16.0,
                                    web_sys::WheelEvent::DOM_DELTA_PAGE => 800.0,
                                    _ => 1.0,
                                };
                            // Above the first step and below the last, and while the list
                            // is still coming into view, the page scrolls as usual.
                            let arriving = delta > 0.0
                                && current == 1
                                && map::row_top(1).is_some_and(|top| top > map::SCROLL_LINE + 4.0);
                            if delta == 0.0
                                || (delta < 0.0 && current <= 1)
                                || (delta > 0.0 && current >= last)
                                || arriving
                            {
                                return;
                            }
                            event.prevent_default();
                            let mut sum = wheel_sum.borrow_mut();
                            *sum += delta;
                            let now = js_sys::Date::now();
                            // A notch (or a trackpad's worth of one) a step, and not faster
                            // than the page can follow.
                            if sum.abs() < WHEEL_NOTCH
                                || now - *wheel_stepped_at.borrow() < WHEEL_PAUSE_MS
                            {
                                return;
                            }
                            let next = if *sum > 0.0 { current + 1 } else { current - 1 };
                            *sum = 0.0;
                            *wheel_stepped_at.borrow_mut() = now;
                            step_to.emit(next);
                        },
                    )
                });
            move || {
                drop(keys);
                drop(wheel);
            }
        });
    }
    let window = (*follow).then(|| {
        let first = selected.unwrap_or(1);
        (first, (first + FOLLOW_STEPS).min(guide.rows.len()))
    });
    let markdown = {
        let guide = guide.clone();
        Callback::from(move |_: MouseEvent| {
            download(
                &format!("{}.md", guide.name),
                "text/markdown",
                guide.markdown.as_bytes(),
            );
        })
    };
    let restedxp = {
        let guide = guide.clone();
        Callback::from(move |_: MouseEvent| {
            let files = [
                (format!("{ADDON}/Guide.lua"), guide.lua.as_bytes().to_vec()),
                (
                    format!("{ADDON}/{ADDON}.toc"),
                    guide.toc.as_bytes().to_vec(),
                ),
            ];
            download(
                &format!("{ADDON}.zip"),
                "application/zip",
                &zip::stored(&files),
            );
        })
    };
    // Copy part `index`'s string; its box is `game-string` (one part) or `game-string-N`.
    let copy_part = |index: usize| {
        let guide = guide.clone();
        Callback::from(move |_: MouseEvent| {
            let id = if guide.game.len() == 1 {
                "game-string".to_owned()
            } else {
                format!("game-string-{}", index + 1)
            };
            let area = gloo::utils::document()
                .get_element_by_id(&id)
                .and_then(|element| element.dyn_into::<HtmlTextAreaElement>().ok());
            if let Some(part) = guide.game.get(index) {
                copy_text(&part.string, area);
            }
        })
    };
    html! {
        <section class="guide" data-plan={guide.number.to_string()}>
            <h2>{ &guide.name }</h2>
            <p>{ &guide.summary }</p>
            { view_meetings(&guide.meetings) }
            <div class="game">
                if let [only] = guide.game.as_slice() {
                    <button onclick={copy_part(0)}>{ "Copy guide for the game" }</button>
                    if guide.everyone {
                        <p class="hint">{ "One guide for the whole group: import it in each character's game (right-click the WoWGuideMaker minimap button, Ctrl+V). Each sees its own steps. It appears in RestedXP under WoWGuideMaker." }</p>
                    } else {
                        <p class="hint">{ "In game: right-click the WoWGuideMaker minimap button and press Ctrl+V. It appears in RestedXP under WoWGuideMaker." }</p>
                    }
                    <textarea id="game-string" rows="2" readonly=true value={only.string.clone()} />
                } else {
                    if guide.everyone {
                        <p class="hint">{ format!(
                            "One guide for the whole group, in {} parts, each leading to the next: import them in each character's game one at a time (right-click the WoWGuideMaker minimap button, Ctrl+V). Each sees its own steps.",
                            guide.game.len()
                        ) }</p>
                    } else if guide.game.iter().any(|part| !part.character.is_empty()) {
                        <p class="hint">{ "A guide for each character: import each in that character's game (right-click the WoWGuideMaker minimap button, Ctrl+V). A long guide comes in parts, each leading to the next: import them one at a time." }</p>
                    } else {
                        <p class="hint">{ format!(
                            "This guide goes to RestedXP in {} parts, each leading to the next: one long guide crashes it. Import the parts in game one at a time (right-click the WoWGuideMaker minimap button, Ctrl+V); you can import later parts when you get to them.",
                            guide.game.len()
                        ) }</p>
                    }
                    <ol class="game-parts">
                        { for guide.game.iter().enumerate().map(|(index, part)| html! {
                            <li>
                                <button onclick={copy_part(index)}>{ copy_label(part) }</button>
                                <textarea id={format!("game-string-{}", index + 1)} rows="1" readonly=true
                                    value={part.string.clone()} />
                            </li>
                        }) }
                    </ol>
                }
            </div>
            <div class="downloads">
                <button onclick={restedxp}>{ "Download RestedXP guide" }</button>
                <button onclick={markdown}>{ "Download Markdown" }</button>
            </div>
            <p class="hint">{ format!("Unzip into Interface/AddOns (it makes the {ADDON} folder); needs RestedXP.") }</p>
            <div class={classes!("guide-body", follow.then_some("following"))}>
                <ol ref={list}>
                    { for guide.rows.iter().enumerate().map(|(index, row)| html! {
                        <StepRow key={row.number} guide={guide.clone()} {index}
                            selected={*selected == Some(row.number)} {busy} pick={pick.clone()}
                            hover={hover.clone()} set_skip={set_skip.clone()} />
                    }) }
                </ol>
                <div class="map-column">
                    <map::GuideMapView map={route} selected={*selected} hovered={*hovered}
                        {window} on_select={on_map_select} art={props.art.clone()}>
                        <button class="show-all" onclick={toggle_follow}>
                            { if *follow {
                                "Show all steps"
                            } else {
                                "Follow the list"
                            } }
                        </button>
                    </map::GuideMapView>
                </div>
            </div>
        </section>
    }
}
