//! The settings above the guide: the characters (a card each, the main first), the goal, how
//! quests are picked, dungeons along the way, the skipped quests and the bar with the Plan
//! button. Explanations that aren't obvious are hover text, not lines on the page.

use std::collections::BTreeSet;
use std::rc::Rc;

use model::Class;
use model::Dataset;
use model::DungeonId;
use model::QuestId;
use model::Race;
use model::Snapshot;
use planner::Progress;
use planner::Stage;
use planner::dungeon::DungeonChoices;
use planner::dungeon::DungeonTimes;
use planner::dungeon::Spent;
use wasm_bindgen_futures::JsFuture;
use web::planning::Companion;
use web::planning::Form;
use web::planning::Output;
use web::planning::class_name;
use web::planning::level_warning;
use web::planning::race_name;
use web::starts;
use web_sys::HtmlInputElement;
use web_sys::HtmlSelectElement;
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

use crate::Data;

/// A full party: the most characters a plan takes.
pub const PARTY: usize = 5;

/// How strongly quests above the character's level are put off: the planner's
/// `above_level_factor` per level above, with its label.
const PREFERENCES: [(f32, &str); 4] = [
    (1.0, "None"),
    (0.8, "Mild"),
    (0.6, "Strong"),
    (0.4, "Very strong"),
];

/// Dungeons along the way, in bands by the lowest level the group finder gives them.
const BANDS: [(u8, u8); 5] = [(1, 19), (20, 29), (30, 39), (40, 49), (50, 60)];

/// A character pasted from the addon, or why it couldn't be read.
#[derive(Clone, PartialEq)]
pub enum Character {
    None,
    Ready(Rc<Snapshot>),
    Invalid(String),
}

impl Character {
    /// Read a pasted character string; empty text is no character.
    pub fn read(text: &str) -> Self {
        if text.trim().is_empty() {
            Character::None
        } else {
            match exchange::snapshot::from_string(text) {
                Ok(snapshot) => Character::Ready(Rc::new(snapshot)),
                Err(error) => Character::Invalid(error.to_string()),
            }
        }
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        match self {
            Character::Ready(snapshot) => Some(Snapshot::clone(snapshot)),
            _ => None,
        }
    }

    /// Its level, or 1 for a new character.
    pub fn level(&self) -> u8 {
        match self {
            Character::Ready(snapshot) => snapshot.level.max(1),
            _ => 1,
        }
    }
}

/// A character's name as the game shows it: "Bertram Greenfall" (Forever's characters have
/// surnames), without the realm where the client reports one.
fn character_name(snapshot: &Snapshot) -> String {
    let name = snapshot
        .character
        .rsplit_once('/')
        .map_or(snapshot.character.as_str(), |(_, name)| name);
    if name.is_empty() {
        "Pasted character".to_owned()
    } else {
        name.to_owned()
    }
}

/// "Bertram Greenfall: Undead Paladin level 23 (900 / 28,800 XP), 112 quests done, 9 in the
/// log", for a card's hover text.
fn summary_of(snapshot: &Snapshot) -> String {
    format!(
        "{}: {} {} level {} ({} / {} XP), {} quests done, {} in the log",
        character_name(snapshot),
        snapshot.race.map_or("?".to_owned(), race_name),
        snapshot.class.map_or("?".to_owned(), class_name),
        snapshot.level,
        thousands(snapshot.xp),
        thousands(snapshot.xp_max),
        snapshot.completed.len(),
        snapshot.log.len(),
    )
}

/// 3950 as "3,950".
pub fn thousands(number: u32) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Set the race of the character at `index` (0: the main). A group is of one faction: a main
/// of the other faction takes the others along.
fn set_race(form: &mut Form, index: usize, race: Race) {
    if index == 0 {
        form.race = race;
        for other in &mut form.others {
            if other.race.faction() != race.faction() {
                other.race = race;
            }
        }
    } else if let Some(other) = form.others.get_mut(index - 1) {
        other.race = race;
    }
}

fn set_class(form: &mut Form, index: usize, class: Class) {
    if index == 0 {
        form.class = class;
    } else if let Some(other) = form.others.get_mut(index - 1) {
        other.class = class;
    }
}

/// The characters, a card each in one row (a full party fits), the main first.
pub fn view_characters(
    form: &UseStateHandle<Form>,
    main: &UseStateHandle<Character>,
    companions: &UseStateHandle<Vec<Character>>,
    pasting: &UseStateHandle<BTreeSet<usize>>,
) -> Html {
    // A pasted character's race and class are its card's; its box closes.
    let set_character = {
        let form = form.clone();
        let main = main.clone();
        let companions = companions.clone();
        let pasting = pasting.clone();
        Callback::from(move |(index, character): (usize, Character)| {
            let ready = matches!(character, Character::Ready(_));
            if let Character::Ready(snapshot) = &character {
                let mut next = (*form).clone();
                if let Some(race) = snapshot.race {
                    set_race(&mut next, index, race);
                }
                if let Some(class) = snapshot.class {
                    set_class(&mut next, index, class);
                }
                if next != *form {
                    form.set(next);
                }
            }
            if ready || character == Character::None {
                let mut open = (*pasting).clone();
                if open.remove(&index) {
                    pasting.set(open);
                }
            }
            if index == 0 {
                main.set(character);
            } else {
                let mut all = (*companions).clone();
                if let Some(slot) = all.get_mut(index - 1) {
                    *slot = character;
                }
                companions.set(all);
            }
        })
    };
    // Open the card's paste box, and read the clipboard: when it holds a character string,
    // that's it (the box takes Ctrl+V otherwise).
    let open_paste = {
        let pasting = pasting.clone();
        let set_character = set_character.clone();
        Callback::from(move |index: usize| {
            let mut open = (*pasting).clone();
            if !open.insert(index) {
                open.remove(&index);
                pasting.set(open);
                return;
            }
            pasting.set(open);
            let set_character = set_character.clone();
            yew::platform::spawn_local(async move {
                let Some(window) = web_sys::window() else {
                    return;
                };
                let read = JsFuture::from(window.navigator().clipboard().read_text()).await;
                if let Some(text) = read.ok().and_then(|text| text.as_string()) {
                    let character = Character::read(&text);
                    if matches!(character, Character::Ready(_)) {
                        set_character.emit((index, character));
                    }
                }
            });
        })
    };
    let set_race = {
        let form = form.clone();
        Callback::from(move |(index, race): (usize, Race)| {
            let mut next = (*form).clone();
            set_race(&mut next, index, race);
            form.set(next);
        })
    };
    let set_class = {
        let form = form.clone();
        Callback::from(move |(index, class): (usize, Class)| {
            let mut next = (*form).clone();
            set_class(&mut next, index, class);
            form.set(next);
        })
    };
    let remove = {
        let form = form.clone();
        let companions = companions.clone();
        let pasting = pasting.clone();
        Callback::from(move |index: usize| {
            let mut next = (*form).clone();
            if index > 0 && index <= next.others.len() {
                next.others.remove(index - 1);
            }
            form.set(next);
            let mut pasted = (*companions).clone();
            if index > 0 && index <= pasted.len() {
                pasted.remove(index - 1);
            }
            companions.set(pasted);
            pasting.set(BTreeSet::new());
        })
    };
    let add = {
        let form = form.clone();
        let companions = companions.clone();
        Callback::from(move |_: MouseEvent| {
            let mut next = (*form).clone();
            if next.others.len() + 1 >= PARTY {
                return;
            }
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
    let faction = form.race.faction();
    let cards = std::iter::once((form.race, form.class, (**main).clone())).chain(
        form.others.iter().enumerate().map(|(index, other)| {
            (
                other.race,
                other.class,
                companions.get(index).cloned().unwrap_or(Character::None),
            )
        }),
    );
    let full = form.others.len() + 1 >= PARTY;
    html! {
        <section class="panel characters" aria-labelledby="characters">
            <div class="panel-head">
                <h2 id="characters">{ "Characters" }</h2>
                <span class="spacer" />
                if full {
                    <span class="muted small">{ "A full party" }</span>
                } else {
                    <button type="button" class="quiet add" onclick={add}>
                        { icon(PLUS) }{ "Add a character" }
                    </button>
                }
            </div>
            <div class="cards">
                { for cards.enumerate().map(|(index, (race, class, character))| html! {
                    <CharacterCard {index} {race} {class} {character} {faction}
                        open={pasting.contains(&index)}
                        set_character={set_character.clone()}
                        open_paste={open_paste.clone()}
                        set_race={set_race.clone()}
                        set_class={set_class.clone()}
                        remove={remove.clone()} />
                }) }
            </div>
        </section>
    }
}

#[derive(Properties, PartialEq)]
struct CardProps {
    /// 0: the main.
    index: usize,
    race: Race,
    class: Class,
    character: Character,
    /// The main's faction: the others are of it.
    faction: model::Faction,
    /// The paste box is open.
    open: bool,
    set_character: Callback<(usize, Character)>,
    open_paste: Callback<usize>,
    set_race: Callback<(usize, Race)>,
    set_class: Callback<(usize, Class)>,
    remove: Callback<usize>,
}

/// One character: the Main badge and its buttons (paste or clear, remove); its name and level
/// once pasted, else "New character"; its race and class.
#[function_component(CharacterCard)]
fn character_card(props: &CardProps) -> Html {
    let index = props.index;
    let main = index == 0;
    // The paste box takes the keyboard as it opens.
    let paste_box = use_node_ref();
    {
        let paste_box = paste_box.clone();
        use_effect_with(props.open, move |&open| {
            if open && let Some(area) = paste_box.cast::<HtmlTextAreaElement>() {
                let _ = area.focus();
            }
            || ()
        });
    }
    let pasted = match &props.character {
        Character::Ready(snapshot) => Some(snapshot.clone()),
        _ => None,
    };
    let emit = |callback: &Callback<usize>| {
        let callback = callback.clone();
        Callback::from(move |_: MouseEvent| callback.emit(index))
    };
    let on_paste = {
        let set_character = props.set_character.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(area) = event.target_dyn_into::<HtmlTextAreaElement>() {
                set_character.emit((index, Character::read(&area.value())));
            }
        })
    };
    let on_clear = {
        let set_character = props.set_character.clone();
        Callback::from(move |_: MouseEvent| set_character.emit((index, Character::None)))
    };
    let on_race = {
        let set_race = props.set_race.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            if let Some((race, ..)) = starts::STARTS
                .iter()
                .find(|(race, ..)| format!("{race:?}") == select.value())
            {
                set_race.emit((index, *race));
            }
        })
    };
    let on_class = {
        let set_class = props.set_class.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            if let Some(class) = Class::ALL
                .into_iter()
                .find(|class| format!("{class:?}") == select.value())
            {
                set_class.emit((index, class));
            }
        })
    };
    let races = starts::STARTS
        .iter()
        .filter(|(race, ..)| main || race.faction() == props.faction);
    let name_row = match (&pasted, &props.character) {
        (Some(snapshot), _) => html! {
            <div class="name-row" title={summary_of(snapshot)}>
                <span class="name">{ character_name(snapshot) }</span>
                <span class="level">{ format!("level {}", snapshot.level) }</span>
            </div>
        },
        (None, character) if props.open => html! {
            <div class="paste">
                <textarea ref={paste_box} class="paste-box" rows="2"
                    placeholder="Ctrl+V the string from /wgm" oninput={on_paste} />
                if let Character::Invalid(error) = character {
                    <span class="error small">{ error }</span>
                }
            </div>
        },
        _ => html! { <div class="muted new">{ "New character" }</div> },
    };
    html! {
        <div class={classes!("card", if main { "main" } else { "companion" })}
            data-index={index.to_string()}>
            <div class="card-head">
                if main {
                    <span class="badge">{ "Main" }</span>
                }
                <span class="spacer" />
                if let Some(snapshot) = &pasted {
                    <button type="button" class="icon clear"
                        aria-label={format!("Clear {}", character_name(snapshot))}
                        title="Clear the pasted character" onclick={on_clear}>
                        { icon(CROSS) }
                    </button>
                } else {
                    <button type="button" class={classes!("icon", "paste", props.open.then_some("active"))}
                        aria-label="Paste from game"
                        title="Paste from game: in game, /wgm, Copy my character"
                        onclick={emit(&props.open_paste)}>
                        { icon(CLIPBOARD) }
                    </button>
                }
                if !main {
                    <button type="button" class="icon remove" aria-label="Remove this character"
                        title="Remove" onclick={emit(&props.remove)}>
                        { icon(TRASH) }
                    </button>
                }
            </div>
            { name_row }
            <div class="card-fields">
                <label>{ "Race" }
                    <select onchange={on_race} disabled={pasted.is_some()}>
                        { for races.map(|(race, place, _)| html! {
                            <option value={format!("{race:?}")} selected={*race == props.race}
                                title={*place}>
                                { race_name(*race) }
                            </option>
                        }) }
                    </select>
                </label>
                <label>{ "Class" }
                    <select onchange={on_class} disabled={pasted.is_some()}>
                        { for Class::ALL.into_iter().map(|class| html! {
                            <option value={format!("{class:?}")} selected={class == props.class}>
                                { class_name(class) }
                            </option>
                        }) }
                    </select>
                </label>
            </div>
        </div>
    }
}

const PLUS: &str = "M12 5v14M5 12h14";
const CROSS: &str = "M6 6l12 12M18 6L6 18";
const CLIPBOARD: &str =
    "M9 3h6v4H9zM16 5h2a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2";
const TRASH: &str = "M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3";

/// A 14 px line icon.
fn icon(path: &'static str) -> Html {
    html! {
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d={path} />
        </svg>
    }
}

/// The dungeon the Dungeons goal starts on: the lowest one the character's level is within,
/// else the next one up, else the first.
fn suggested_dungeon(dataset: &Dataset, level: u8) -> Option<DungeonId> {
    let dungeons = web::planning::plannable_dungeons(dataset);
    let within = |dungeon: &&model::Dungeon| {
        dungeon
            .levels
            .is_some_and(|levels| levels.min <= level && level <= levels.max)
    };
    let above = |dungeon: &&model::Dungeon| dungeon.levels.is_some_and(|levels| levels.min > level);
    dungeons
        .iter()
        .copied()
        .find(within)
        .or_else(|| dungeons.iter().copied().find(above))
        .or_else(|| dungeons.first().copied())
        .map(|dungeon| dungeon.id)
}

/// "Wailing Caverns (15–24)".
fn dungeon_label(dungeon: &model::Dungeon) -> String {
    match dungeon.levels {
        Some(levels) => format!("{} ({}–{})", dungeon.name, levels.min, levels.max),
        None => dungeon.name.clone(),
    }
}

/// The goal: leveling to a level, or a guide for one dungeon now (its quests, the chains to
/// them, the run and the hand-ins, from where you are).
pub fn view_goal(
    data: &Data,
    form: &UseStateHandle<Form>,
    on_target: Callback<Event>,
    level: u8,
) -> Html {
    let dataset = match data {
        Data::Ready(dataset) => Some(dataset.clone()),
        _ => None,
    };
    let dungeons = dataset
        .as_deref()
        .map(web::planning::plannable_dungeons)
        .unwrap_or_default();
    let level_up = {
        let form = form.clone();
        Callback::from(move |_: MouseEvent| {
            let mut next = (*form).clone();
            next.dungeon_now = None;
            form.set(next);
        })
    };
    let to_dungeons = {
        let form = form.clone();
        let dataset = dataset.clone();
        Callback::from(move |_: MouseEvent| {
            if form.dungeon_now.is_some() {
                return;
            }
            let mut next = (*form).clone();
            next.dungeon_now = dataset
                .as_deref()
                .and_then(|dataset| suggested_dungeon(dataset, level));
            form.set(next);
        })
    };
    let on_dungeon = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            let mut next = (*form).clone();
            if let Ok(id) = select.value().parse() {
                next.dungeon_now = Some(DungeonId(id));
            }
            form.set(next);
        })
    };
    let now = form.dungeon_now;
    html! {
        <section class="panel goal" aria-labelledby="goal">
            <h2 id="goal">{ "Goal" }</h2>
            <div class="segmented goal-mode" role="group" aria-label="Goal">
                <button type="button" aria-pressed={now.is_none().to_string()} onclick={level_up}>
                    { "Level up" }
                </button>
                <button type="button" aria-pressed={now.is_some().to_string()}
                    disabled={dungeons.is_empty()} onclick={to_dungeons}
                    title="A guide for one dungeon, from where you are: its quests, the chains to them, the run with a group of five and the hand-ins">
                    { "Dungeons" }
                </button>
            </div>
            if now.is_some() {
                <label class="inline dungeon">{ "Dungeon" }
                    <select onchange={on_dungeon}>
                        { for dungeons.iter().map(|dungeon| html! {
                            <option value={dungeon.id.0.to_string()} selected={now == Some(dungeon.id)}>
                                { dungeon_label(dungeon) }
                            </option>
                        }) }
                    </select>
                </label>
            } else {
                <label class="inline to-level">{ "To level" }
                    <input type="number" min="2" max="60" value={form.target_level.to_string()}
                        onchange={on_target} />
                </label>
            }
        </section>
    }
}

/// How quests are picked: how far above the character, how strongly ones at its level are
/// preferred, and group (elite) quests.
pub fn view_quest_settings(form: &UseStateHandle<Form>) -> Html {
    let on_highest = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(select) = event.target_dyn_into::<HtmlSelectElement>() else {
                return;
            };
            let mut next = (*form).clone();
            next.max_above = select.value().parse().unwrap_or(next.max_above);
            form.set(next);
        })
    };
    let prefer = |factor: f32| {
        let form = form.clone();
        Callback::from(move |_: MouseEvent| {
            let mut next = (*form).clone();
            next.prefer_lower = factor;
            form.set(next);
        })
    };
    let on_group_quests = {
        let form = form.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            let mut next = (*form).clone();
            next.group_quests = Some(input.checked());
            form.set(next);
        })
    };
    html! {
        <section class="panel quest-settings" aria-labelledby="quests">
            <h2 id="quests">{ "Quests" }</h2>
            <div class="row">
                <label class="stacked" title="The highest a quest may be above you when you take it">
                    { "Highest quest level" }
                    <select onchange={on_highest}>
                        { for (0..=4u8).map(|above| html! {
                            <option value={above.to_string()} selected={above == form.max_above}>
                                { match above {
                                    0 => "Your level".to_owned(),
                                    1 => "1 level above you".to_owned(),
                                    n => format!("{n} levels above you"),
                                } }
                            </option>
                        }) }
                    </select>
                </label>
                <div class="stacked">
                    <span id="prefer">{ "Prefer quests at your level" }</span>
                    <div class="segmented small prefer" role="group" aria-labelledby="prefer">
                        { for PREFERENCES.iter().map(|(factor, name)| html! {
                            <button type="button" aria-pressed={(*factor == form.prefer_lower).to_string()}
                                title={format!("Quests above your level count ×{factor} per level")}
                                onclick={prefer(*factor)}>
                                { *name }
                            </button>
                        }) }
                    </div>
                </div>
            </div>
            <label class="switch-label group-quests"
                title="Elite quests, meant for a group. On by itself when there's more than one character.">
                <input type="checkbox" class="switch" checked={form.group_quests()}
                    onchange={on_group_quests} />
                { "Group quests (elites)" }
            </label>
        </section>
    }
}

/// Which band a dungeon is in, by the lowest level the group finder gives it.
fn band_of(dungeon: &model::Dungeon) -> usize {
    let min = dungeon.levels.map_or(60, |levels| levels.min);
    BANDS
        .iter()
        .position(|(_, top)| min <= *top)
        .unwrap_or(BANDS.len() - 1)
}

/// Dungeons to run along the way, in level bands, every one always shown (the page keeps its
/// height whatever the target level: the player didn't like it changing), then each ticked
/// one's quests to pick from. Their quests and the chains to them are taken as the route
/// passes, and each is run at the level of its quests.
pub fn view_dungeons(
    data: &Data,
    form: &UseStateHandle<Form>,
    choices: Option<&Vec<DungeonChoices>>,
    output: Option<&Output>,
    pick: &Callback<(QuestId, bool)>,
) -> Html {
    let Data::Ready(dataset) = data else {
        return html! {};
    };
    let dungeons = web::planning::plannable_dungeons(dataset);
    if dungeons.is_empty() {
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
    let bands = BANDS.iter().enumerate().filter_map(|(band, (bottom, top))| {
        let inside: Vec<&model::Dungeon> = dungeons
            .iter()
            .copied()
            .filter(|dungeon| band_of(dungeon) == band)
            .collect();
        let lowest = inside
            .iter()
            .filter_map(|dungeon| dungeon.levels.map(|levels| levels.min))
            .min()?;
        Some(html! {
            <div class="band" data-band={band.to_string()}>
                <h3>{ format!("Levels {}–{top}", lowest.max(*bottom)) }</h3>
                { for inside.iter().map(|dungeon| {
                    let ticked = form.dungeons.contains(&dungeon.id);
                    html! {
                        <label class={classes!("check", "dungeon", ticked.then_some("ticked"))}
                            data-dungeon={dungeon.id.0.to_string()}>
                            <input type="checkbox" checked={ticked} onchange={toggle(dungeon.id)} />
                            <span class="dungeon-name">{ &dungeon.name }</span>
                            <span class="dungeon-levels">{ dungeon.levels.map(|levels| format!("{}–{}", levels.min, levels.max)).unwrap_or_default() }</span>
                        </label>
                    }
                }) }
            </div>
        })
    });
    let ticked = form.dungeons.len();
    let shown: Vec<&DungeonChoices> = choices
        .into_iter()
        .flatten()
        .filter(|dungeon| form.dungeons.contains(&dungeon.dungeon))
        .collect();
    html! {
        <section class="panel dungeons" aria-labelledby="dungeons">
            <div class="panel-head">
                <h2 id="dungeons" title="Their quests and the chains to them are taken as you pass, and each is run at the level of its quests: what's missing first, then the run, then the hand-ins">
                    { "Dungeons along the way" }
                </h2>
                if ticked > 0 {
                    <span class="count">{ ticked }</span>
                }
            </div>
            <div class="bands">{ for bands }</div>
            if !shown.is_empty() {
                <div class="fold-outs">
                    { for shown.into_iter().map(|dungeon| {
                        let times = planned_times(output, dungeon.dungeon);
                        let name = dataset
                            .dungeon(dungeon.dungeon)
                            .map_or(dungeon.dungeon.to_string(), |found| found.name.clone());
                        let when = match dungeon.level {
                            0 => "now".to_owned(),
                            level => format!("run at {level}"),
                        };
                        html! {
                            <details class="dungeon-quests" data-dungeon={dungeon.dungeon.0.to_string()}>
                                <summary>
                                    <span class="title">{ format!("{name} quests") }</span>
                                    <span class="muted small" title={run_line(times)}>
                                        { format!("{} · {when}{}", picked(form, dungeon), total_line(times)) }
                                    </span>
                                </summary>
                                { quest_rows(dataset, form, dungeon, times, false, pick) }
                            </details>
                        }
                    }) }
                </div>
            }
        </section>
    }
}

/// The dungeon now's quests to pick from, each with how far it is from the character's level.
pub fn view_dungeon_now_quests(
    data: &Data,
    form: &Form,
    choices: Option<&Vec<DungeonChoices>>,
    output: Option<&Output>,
    pick: &Callback<(QuestId, bool)>,
) -> Html {
    let (Data::Ready(dataset), Some(now)) = (data, form.dungeon_now) else {
        return html! {};
    };
    let Some(dungeon) = choices
        .into_iter()
        .flatten()
        .find(|dungeon| dungeon.dungeon == now)
    else {
        return html! {};
    };
    let times = planned_times(output, now);
    html! {
        <section class="panel dungeon-quests" data-dungeon={now.0.to_string()} aria-labelledby="dungeon-quests">
            <div class="panel-head">
                <h2 id="dungeon-quests">{ "Quests" }</h2>
                <span class="muted small" title={run_line(times)}>
                    { format!("{}{}", picked(form, dungeon), total_line(times)) }
                </span>
            </div>
            { quest_rows(dataset, form, dungeon, times, true, pick) }
        </section>
    }
}

/// What the shown guide spent on a dungeon, when it planned it.
fn planned_times(output: Option<&Output>, dungeon: DungeonId) -> Option<&DungeonTimes> {
    output?
        .dungeon_times
        .iter()
        .find(|times| times.dungeon == dungeon)
}

/// "5 of 6": the dungeon's quests picked.
fn picked(form: &Form, dungeon: &DungeonChoices) -> String {
    let picked = dungeon
        .quests
        .iter()
        .filter(|choice| !form.skip.contains(&choice.quest))
        .count();
    format!("{picked} of {}", dungeon.quests.len())
}

/// "9,400 XP in 1:32, 6,100 XP/h".
fn spent(spent: &Spent) -> String {
    let rate = spent.xp_per_hour().map_or(String::new(), |rate| {
        format!(", {} XP/h", thousands(rate.round() as u32))
    });
    format!(
        "{} XP in {}{rate}",
        thousands(spent.xp),
        export::clock(spent.seconds)
    )
}

/// " · planned 9,400 XP in 1:32, 6,100 XP/h": all of it, once planned.
fn total_line(times: Option<&DungeonTimes>) -> String {
    times.map_or(String::new(), |times| {
        format!(" · planned {}", spent(&times.total))
    })
}

/// "The run: 2,100 XP in 1:00, 2,100 XP/h", as hover text once planned.
fn run_line(times: Option<&DungeonTimes>) -> Option<String> {
    let times = times?;
    Some(match &times.run {
        Some(run) => format!("The run: {}", spent(run)),
        None => "No run planned".to_owned(),
    })
}

/// A dungeon's quests, a checkbox each: its level, whether a chain comes first, starts inside
/// or has follow-ups (their names on hover), the XP of it all at the run's level; for a dungeon
/// now, how far from the character's level; once planned, what it took (on hover).
fn quest_rows(
    dataset: &Dataset,
    form: &Form,
    dungeon: &DungeonChoices,
    times: Option<&DungeonTimes>,
    now: bool,
    pick: &Callback<(QuestId, bool)>,
) -> Html {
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
    html! {
        <div class="quest-choices">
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
                let taken = !form.skip.contains(&id);
                let level = dataset.quest(id).map(|quest| quest.level.to_string());
                // For a dungeon now: the quest's own warning, and one for the chain and
                // follow-ups, each of theirs on hover (a chain of parts of one name says it once).
                let own = now.then(|| level_warning(dataset, id, dungeon.xp_level)).flatten();
                let mut others: Vec<String> = Vec::new();
                if now {
                    for other in choice.all().filter(|other| *other != id) {
                        if let Some(warning) = level_warning(dataset, other, dungeon.xp_level) {
                            let line = format!("{}: {warning}", name(other));
                            if !others.contains(&line) {
                                others.push(line);
                            }
                        }
                    }
                }
                let planned = times
                    .and_then(|times| times.quests.iter().find(|(quest, _)| *quest == id))
                    .map(|(_, taken)| format!("Planned: {}", spent(taken)));
                html! {
                    <label class={classes!("check", "quest-choice", (!taken).then_some("off"))} title={planned}>
                        <input type="checkbox" data-quest={id.0.to_string()} checked={taken}
                            onchange={on_change} />
                        <span>
                            <strong>{ name(id) }</strong>
                            { " " }
                            <span class="muted">
                                { level.unwrap_or_default() }
                                if !choice.chain.is_empty() {
                                    { " · " }
                                    <span class="chain" title={format!("After {}", names(&choice.chain))}>{ "chain first" }</span>
                                }
                                if choice.started_inside {
                                    { " · starts inside" }
                                }
                                if !choice.follow_ups.is_empty() {
                                    { " · " }
                                    <span class="follow-ups" title={format!("Then {}", names(&choice.follow_ups))}>{ "follow-ups" }</span>
                                }
                                { format!(" · {} XP", thousands(choice.xp)) }
                            </span>
                            if let Some(own) = own {
                                <span class="warning">{ format!(" · {own}") }</span>
                            }
                            if !others.is_empty() {
                                <span class="warning chain-warning" title={others.join("\n")}>
                                    { " · chain far from your level" }
                                </span>
                            }
                        </span>
                    </label>
                }
            }) }
        </div>
    }
}

/// The skipped quests, a pill each with a button to plan it again.
pub fn view_skipped(
    data: &Data,
    skip: &BTreeSet<QuestId>,
    set_skip: &Callback<(QuestId, bool)>,
) -> Html {
    if skip.is_empty() {
        return html! {};
    }
    let name = |id: QuestId| match data {
        Data::Ready(dataset) => dataset
            .quest(id)
            .map_or(id.to_string(), |quest| quest.name.clone()),
        _ => id.to_string(),
    };
    html! {
        <section class="panel skipped" aria-labelledby="skipped">
            <h2 id="skipped" title="Never planned; kept in this browser. Quests already in your log are abandoned.">
                { "Skipped quests" }
            </h2>
            <ul>
                { for skip.iter().map(|&id| {
                    let set_skip = set_skip.clone();
                    let quest = name(id);
                    html! {
                        <li data-quest={id.0.to_string()}>
                            { &quest }
                            <button type="button" class="unskip" aria-label={format!("Plan {quest} again")}
                                title="Plan this quest again"
                                onclick={Callback::from(move |_: MouseEvent| set_skip.emit((id, false)))}>
                                { icon(CROSS) }
                            </button>
                        </li>
                    }
                }) }
            </ul>
        </section>
    }
}

/// How far planning has got: a bar, the levels being planned and what the planner is doing.
fn view_progress(progress: Option<&Progress>) -> Html {
    let Some(progress) = progress else {
        return html! {
            <div class="progress" role="status">
                <progress max="1" />
                <span class="muted small">{ "Starting…" }</span>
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
            <span class="muted small">{ format!(
                "Levels {}–{}: {doing} · {percent}%",
                progress.from_level, progress.to_level
            ) }</span>
        </div>
    }
}

/// The bar at the bottom of the window with the Plan button, and planning's progress.
pub fn view_plan_bar(
    ready: bool,
    busy: bool,
    progress: Option<&Progress>,
    on_plan: Callback<MouseEvent>,
) -> Html {
    let label = if busy { "Planning…" } else { "Plan" };
    html! {
        <div class="plan-bar">
            <button type="button" class="plan" onclick={on_plan} disabled={!ready || busy}>
                { label }
            </button>
            if busy {
                { view_progress(progress) }
            }
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(435), "435");
        assert_eq!(thousands(3950), "3,950");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
