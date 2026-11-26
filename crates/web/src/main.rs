//! The WoWGuideMaker web app: pick a character and settings, plan a route in the browser, read
//! it, and download the guide (Markdown, or a RestedXP guide addon).
//!
//! Everything runs client-side: the dataset is a static file (`dataset.cbor`, from
//! `wgm web-data`), and planning happens in the page. Built with Trunk; see `README.md`.

mod starts;
mod zip;

use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::file::Blob;
use gloo::file::ObjectUrl;
use gloo::storage::LocalStorage;
use gloo::storage::Storage;
use gloo::timers::callback::Timeout;
use model::Class;
use model::Dataset;
use model::Profession;
use model::QuestId;
use model::Race;
use model::Snapshot;
use planner::PlanOptions;
use sim::Settings;
use sim::Simulator;
use sim::TimeModel;
use sim::World;
use travel::FlightAccess;
use wasm_bindgen::JsCast;
use web_sys::HtmlAnchorElement;
use web_sys::HtmlInputElement;
use web_sys::HtmlSelectElement;
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

/// The commit this page was built from (`build.rs`); `+` when it had uncommitted changes.
const BUILD: &str = env!("WGM_BUILD");

/// The addon folder name of downloaded RestedXP guides.
const ADDON: &str = "WoWGuideMaker_Guide";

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

/// What the player chose.
#[derive(Clone, PartialEq)]
struct Form {
    race: Race,
    class: Class,
    group_size: u8,
    target_level: u8,
    professions: BTreeSet<Profession>,
    camping: BTreeSet<Profession>,
    improve: bool,
    /// Highest quest level, relative to the character.
    max_above: u8,
    /// `PlanOptions::above_level_factor`: how strongly lower quests are preferred.
    prefer_lower: f32,
    /// Quests never to plan: not available, not wanted, or failed.
    skip: BTreeSet<QuestId>,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            race: Race::Tauren,
            class: Class::Hunter,
            group_size: 1,
            target_level: 10,
            professions: BTreeSet::new(),
            camping: BTreeSet::new(),
            improve: true,
            max_above: PlanOptions::default().max_levels_above,
            prefer_lower: PlanOptions::default().above_level_factor,
            skip: load_skips(),
        }
    }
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

/// A planned guide, ready to show and download.
#[derive(Clone, PartialEq)]
struct Output {
    /// Counts plans in this page, so tests can tell a new guide from the last one.
    number: u32,
    name: String,
    summary: String,
    rows: Vec<export::Row>,
    markdown: String,
    lua: String,
    toc: String,
    /// The guide as a string for the addon's Import guide box.
    game: String,
}

/// A character pasted from the addon, or why it couldn't be read.
#[derive(Clone, PartialEq)]
enum Character {
    None,
    Ready(Rc<Snapshot>),
    Invalid(String),
}

fn plan(data: &Dataset, form: &Form, number: u32, character: Option<&Snapshot>) -> Output {
    let fresh = Settings {
        race: form.race,
        class: form.class,
        group_size: form.group_size,
        flights: FlightAccess::All,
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
    let world = World::new(data);
    let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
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
    let planned = planner::plan(&simulator, start, &options);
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
        game: export::encode_game_string(
            export::GUIDE_PREFIX,
            stamped(&guide.restedxp_text()).as_bytes(),
        ),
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

fn race_name(race: Race) -> String {
    match race {
        Race::NightElf => "Night Elf".to_owned(),
        Race::SkyborneAlliance => "Skyborne (Alliance)".to_owned(),
        Race::SkyborneHorde => "Skyborne (Horde)".to_owned(),
        other => format!("{other:?}"),
    }
}

fn class_name(class: Class) -> String {
    format!("{class:?}")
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

#[function_component(App)]
fn app() -> Html {
    let data = use_state(|| Data::Loading);
    let form = use_state(Form::default);
    let output = use_state(|| None::<Rc<Output>>);
    let planning = use_state(|| false);
    let character = use_state(|| Character::None);

    {
        let data = data.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                let loaded = async {
                    let response = gloo::net::http::Request::get("dataset.cbor")
                        .send()
                        .await
                        .map_err(|error| error.to_string())?;
                    if !response.ok() {
                        return Err(format!("dataset.cbor: HTTP {}", response.status()));
                    }
                    let bytes = response.binary().await.map_err(|error| error.to_string())?;
                    ciborium::from_reader::<Dataset, _>(bytes.as_slice())
                        .map_err(|error| error.to_string())
                };
                data.set(match loaded.await {
                    Ok(dataset) => Data::Ready(Rc::new(dataset)),
                    Err(error) => Data::Failed(error),
                });
            });
            || ()
        });
    }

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

    // Plan with these settings.
    let run = {
        let data = data.clone();
        let output = output.clone();
        let planning = planning.clone();
        let character = character.clone();
        Callback::from(move |form: Form| {
            let Data::Ready(dataset) = (*data).clone() else {
                return;
            };
            planning.set(true);
            let pasted = match &*character {
                Character::Ready(snapshot) => Some(snapshot.clone()),
                _ => None,
            };
            let output = output.clone();
            let planning = planning.clone();
            // Let the page show "Planning…" before the work starts.
            let number = output.as_ref().map_or(1, |previous| previous.number + 1);
            Timeout::new(50, move || {
                output.set(Some(Rc::new(plan(
                    &dataset,
                    &form,
                    number,
                    pasted.as_deref(),
                ))));
                planning.set(false);
            })
            .forget();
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

    let status = match &*data {
        Data::Loading => html! { <p class="status">{ "Loading quest data…" }</p> },
        Data::Failed(error) => html! {
            <p class="status error">{ format!("Couldn't load the quest data: {error}") }</p>
        },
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
                <label>{ "Group size" }
                    <select onchange={update(|form, value| form.group_size = value.parse().unwrap_or(1))}>
                        { for (1..=5u8).map(|size| html! {
                            <option value={size.to_string()} selected={size == current.group_size}>
                                { if size == 1 { "Solo".to_owned() } else { format!("{size} players") } }
                            </option>
                        }) }
                    </select>
                </label>
                <label>{ "Target level" }
                    <input type="number" min="2" max="60" value={current.target_level.to_string()}
                        onchange={update(|form, value| form.target_level = value.parse::<u8>().unwrap_or(10).clamp(2, 60))} />
                </label>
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
            </section>
            { match &*output {
                Some(guide) => view_guide(guide, &set_skip, busy),
                None => html! {},
            } }
            <footer>
                <p>{ "Open source (GPL-3.0). Quest data from QuestieDB. Not affiliated with Blizzard Entertainment." }</p>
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
            let text = area.value();
            character.set(if text.trim().is_empty() {
                Character::None
            } else {
                match importer::snapshot::from_string(&text) {
                    Ok(snapshot) => Character::Ready(Rc::new(snapshot)),
                    Err(error) => Character::Invalid(error.to_string()),
                }
            });
        })
    };
    let summary = match &**character {
        Character::None => html! {
            <p class="hint">{ "Optional: in game, left-click the WoWGuideMaker minimap button (or /wgm, Copy my character), press Ctrl+C, and paste it here to plan from where you are." }</p>
        },
        Character::Invalid(error) => html! { <p class="hint error">{ error }</p> },
        Character::Ready(snapshot) => html! {
            <p class="character-summary">{ format!(
                "{}: {} {} level {} ({} / {} XP), {} quests done, {} in the log",
                if snapshot.character.is_empty() { "Your character" } else { snapshot.character.as_str() },
                snapshot.race.map_or("?".to_owned(), race_name),
                snapshot.class.map_or("?".to_owned(), class_name),
                snapshot.level,
                snapshot.xp,
                snapshot.xp_max,
                snapshot.completed.len(),
                snapshot.log.len(),
            ) }</p>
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

/// Put text on the clipboard, and select it in `area` so Ctrl+C works too.
fn copy_text(text: &str, area: Option<HtmlTextAreaElement>) {
    if let Some(area) = area {
        area.select();
    }
    if let Some(window) = web_sys::window() {
        let _ = window.navigator().clipboard().write_text(text);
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

fn view_guide(guide: &Rc<Output>, set_skip: &Callback<(QuestId, bool)>, busy: bool) -> Html {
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
    let game = {
        let guide = guide.clone();
        Callback::from(move |_: MouseEvent| {
            let area = gloo::utils::document()
                .get_element_by_id("game-string")
                .and_then(|element| element.dyn_into::<HtmlTextAreaElement>().ok());
            copy_text(&guide.game, area);
        })
    };
    let mut level = 0;
    html! {
        <section class="guide" data-plan={guide.number.to_string()}>
            <h2>{ &guide.name }</h2>
            <p>{ &guide.summary }</p>
            <div class="game">
                <button onclick={game}>{ "Copy guide for the game" }</button>
                <p class="hint">{ "In game: right-click the WoWGuideMaker minimap button and press Ctrl+V. It appears in RestedXP under WoWGuideMaker." }</p>
                <textarea id="game-string" rows="2" readonly=true value={guide.game.clone()} />
            </div>
            <div class="downloads">
                <button onclick={restedxp}>{ "Download RestedXP guide" }</button>
                <button onclick={markdown}>{ "Download Markdown" }</button>
            </div>
            <p class="hint">{ format!("Unzip into Interface/AddOns (it makes the {ADDON} folder); needs RestedXP.") }</p>
            <ol>
                { for guide.rows.iter().map(|row| {
                    let header = (row.level != level).then(|| {
                        level = row.level;
                        html! { <li class="level">{ format!("Level {}", row.level) }</li> }
                    });
                    html! {
                        <>
                            { header.unwrap_or_default() }
                            <li class="step">
                                <span class="number">{ row.number }</span>
                                <span class="text">{ rich(&row.text) }</span>
                                <span class="place">{ &row.place }</span>
                                <span class="time">{ &row.time }</span>
                                { row.travel.as_deref().map(|travel| html! {
                                    <span class="note travel">{ travel }</span>
                                }).unwrap_or_default() }
                                { row.on_the_way.as_deref().map(|note| html! {
                                    <span class="note">{ rich(note) }</span>
                                }).unwrap_or_default() }
                                { row.quest.map(|id| {
                                    let set_skip = set_skip.clone();
                                    html! {
                                        <button class="skip" data-quest={id.0.to_string()} disabled={busy}
                                            title="Never plan this quest (not available, or not wanted) and re-plan"
                                            onclick={Callback::from(move |_: MouseEvent| set_skip.emit((id, true)))}>
                                            { "Skip" }
                                        </button>
                                    }
                                }).unwrap_or_default() }
                            </li>
                        </>
                    }
                }) }
            </ol>
        </section>
    }
}
