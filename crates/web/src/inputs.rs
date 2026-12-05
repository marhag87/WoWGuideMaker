//! The settings above the guide: the characters (a card each, the main first), the goal, how
//! quests are picked, dungeons along the way, the skipped quests and the bar with the Plan
//! button. Explanations that aren't obvious are hover text, not lines on the page.

use std::cell::RefCell;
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
use web::planning::default_target;
use web::planning::level_warning;
use web::planning::race_name;
use web::starts;
use web_sys::HtmlInputElement;
use web_sys::HtmlSelectElement;
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

use crate::Data;
use crate::kept;

/// A full party: the most characters a plan takes.
pub const PARTY: usize = 5;

/// How long the paste button waits for the clipboard before opening the card's box. A browser
/// that lets the page read it answers within a few milliseconds: the box then never opens, where
/// it used to flash open and shut (the player: "When the page gets clipboard access it looks a
/// bit glitchy"). One that asks first, or won't, gets the box after this.
const CLIPBOARD_WAIT_MS: u32 = 150;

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

/// A character pasted from the addon, or why it couldn't be read; with the text as pasted,
/// for a tester's report ("Copy report").
#[derive(Clone, PartialEq)]
pub enum Character {
    None,
    Ready(Rc<Snapshot>, Rc<str>),
    Invalid(String, Rc<str>),
}

impl Character {
    /// Read a pasted character string; empty text is no character.
    pub fn read(text: &str) -> Self {
        let pasted: Rc<str> = Rc::from(text.trim());
        if pasted.is_empty() {
            Character::None
        } else {
            match exchange::snapshot::from_string(&pasted) {
                Ok(snapshot) => Character::Ready(Rc::new(snapshot), pasted),
                Err(error) => Character::Invalid(error.to_string(), pasted),
            }
        }
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        match self {
            Character::Ready(snapshot, _) => Some(Snapshot::clone(snapshot)),
            _ => None,
        }
    }

    /// The text as pasted, read or not.
    pub fn text(&self) -> Option<&str> {
        match self {
            Character::None => None,
            Character::Ready(_, text) | Character::Invalid(_, text) => Some(text),
        }
    }

    /// Its level, or 1 for a new character.
    pub fn level(&self) -> u8 {
        match self {
            Character::Ready(snapshot, _) => snapshot.level.max(1),
            _ => 1,
        }
    }
}

/// The cards whose paste box is open, and those reading the clipboard first (their button shows
/// pressed), by card (0: the main).
#[derive(Debug, Default, PartialEq)]
pub struct Pasting {
    open: BTreeSet<usize>,
    reading: BTreeSet<usize>,
}

pub enum Paste {
    /// Reading the clipboard for the card.
    Read(usize),
    /// Open its box.
    Open(usize),
    /// Open its box if it is still reading: the clipboard had no character, or is slow.
    OpenIfReading(usize),
    Close(usize),
    CloseAll,
}

impl Reducible for Pasting {
    type Action = Paste;

    fn reduce(self: Rc<Self>, action: Paste) -> Rc<Self> {
        let mut open = self.open.clone();
        let mut reading = self.reading.clone();
        match action {
            Paste::Read(index) => {
                reading.insert(index);
            }
            Paste::Open(index) => {
                reading.remove(&index);
                open.insert(index);
            }
            Paste::OpenIfReading(index) => {
                if reading.remove(&index) {
                    open.insert(index);
                }
            }
            Paste::Close(index) => {
                reading.remove(&index);
                open.remove(&index);
            }
            Paste::CloseAll => {
                open.clear();
                reading.clear();
            }
        }
        Rc::new(Pasting { open, reading })
    }
}

/// The clipboard as a character, if the browser lets the page read it.
async fn read_clipboard() -> Option<Character> {
    let window = web_sys::window()?;
    let text = JsFuture::from(window.navigator().clipboard().read_text())
        .await
        .ok()?
        .as_string()?;
    Some(Character::read(&text))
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

/// The characters, a card each in one row (a full party fits), the main first. `target_edited`
/// is whether the target level was set by hand.
pub fn view_characters(
    form: &UseStateHandle<Form>,
    main: &UseStateHandle<Character>,
    companions: &UseStateHandle<Vec<Character>>,
    pasting: &UseReducerHandle<Pasting>,
    target_edited: &Rc<RefCell<bool>>,
) -> Html {
    // A pasted character's race and class are its card's; its box closes. The target is the
    // one the page suggests again, for the characters now (20, or 10 levels above the lowest):
    // one set by hand was for those before (the player: "The target level should update if you
    // copy over a character"). A page without skipped quests (after Reset, or in another
    // browser) takes those of the guide the character follows, which the addon hands back
    // (the player: "Save skipped quests in exports so we don't have to reenter them if we
    // reset the web").
    let set_character = {
        let form = form.clone();
        let main = main.clone();
        let companions = companions.clone();
        let pasting = pasting.clone();
        let target_edited = target_edited.clone();
        Callback::from(move |(index, character): (usize, Character)| {
            let ready = matches!(character, Character::Ready(..));
            if let Character::Ready(snapshot, _) = &character {
                let mut next = (*form).clone();
                let lowest = std::iter::once(&*main)
                    .chain(companions.iter())
                    .enumerate()
                    .map(|(slot, card)| {
                        if slot == index {
                            character.level()
                        } else {
                            card.level()
                        }
                    })
                    .min()
                    .unwrap_or(1);
                next.target_level = default_target(lowest);
                *target_edited.borrow_mut() = false;
                if let Some(race) = snapshot.race {
                    set_race(&mut next, index, race);
                }
                if let Some(class) = snapshot.class {
                    set_class(&mut next, index, class);
                }
                if next.skip.is_empty() && !snapshot.skipped.is_empty() {
                    next.skip.clone_from(&snapshot.skipped);
                    kept::save_skips(&next.skip);
                }
                if next != *form {
                    form.set(next);
                }
            }
            if ready || character == Character::None {
                pasting.dispatch(Paste::Close(index));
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
    // Read the clipboard: when it holds a character string, that's it; else (or when the
    // browser is slow to say) the card's paste box opens, which takes Ctrl+V. Pressed again,
    // the box opens at once, or closes.
    let open_paste = {
        let pasting = pasting.clone();
        let set_character = set_character.clone();
        Callback::from(move |index: usize| {
            if pasting.open.contains(&index) {
                pasting.dispatch(Paste::Close(index));
                return;
            }
            if pasting.reading.contains(&index) {
                pasting.dispatch(Paste::Open(index));
                return;
            }
            pasting.dispatch(Paste::Read(index));
            let later = pasting.dispatcher();
            gloo::timers::callback::Timeout::new(CLIPBOARD_WAIT_MS, move || {
                later.dispatch(Paste::OpenIfReading(index));
            })
            .forget();
            let read = pasting.dispatcher();
            let set_character = set_character.clone();
            yew::platform::spawn_local(async move {
                match read_clipboard().await {
                    Some(character @ Character::Ready(..)) => {
                        set_character.emit((index, character));
                    }
                    _ => read.dispatch(Paste::OpenIfReading(index)),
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
            pasting.dispatch(Paste::CloseAll);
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
                if let (Some(file), Some(version)) = (web::planning::ADDON_FILE, web::planning::ADDON_VERSION) {
                    <a class="addon-link" href={file} download={file}
                        title={format!("The WoWGuideMaker addon (version {version}): unzip it into World of Warcraft\\_forever_\\Interface\\AddOns. It needs RestedXP.")}>
                        { "Get the addon" }
                    </a>
                }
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
                        open={pasting.open.contains(&index)}
                        reading={pasting.reading.contains(&index)}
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
    /// Reading the clipboard, before the box opens.
    reading: bool,
    set_character: Callback<(usize, Character)>,
    open_paste: Callback<usize>,
    set_race: Callback<(usize, Race)>,
    set_class: Callback<(usize, Class)>,
    remove: Callback<usize>,
}

/// One character: the Main badge and its buttons (paste, clear once pasted, remove); its name
/// and level once pasted, else "New character"; its race and class. A newer copy pasted over a
/// character takes its place (the player: "You should be able to overwrite an existing
/// character with a new paste without removing it").
#[function_component(CharacterCard)]
fn character_card(props: &CardProps) -> Html {
    let index = props.index;
    let main = index == 0;
    // Why a paste over a character couldn't be read: the character stays.
    let error = use_state_eq(|| None::<String>);
    // The paste box takes the keyboard as it opens, and opens without an old error.
    let paste_box = use_node_ref();
    {
        let paste_box = paste_box.clone();
        let error = error.clone();
        use_effect_with(props.open, move |&open| {
            if open && let Some(area) = paste_box.cast::<HtmlTextAreaElement>() {
                let _ = area.focus();
            }
            if !open {
                error.set(None);
            }
            || ()
        });
    }
    let pasted = match &props.character {
        Character::Ready(snapshot, _) => Some(snapshot.clone()),
        _ => None,
    };
    let emit = |callback: &Callback<usize>| {
        let callback = callback.clone();
        Callback::from(move |_: MouseEvent| callback.emit(index))
    };
    let on_paste = {
        let set_character = props.set_character.clone();
        let error = error.clone();
        let over = pasted.is_some();
        Callback::from(move |event: InputEvent| {
            if let Some(area) = event.target_dyn_into::<HtmlTextAreaElement>() {
                match Character::read(&area.value()) {
                    Character::Invalid(why, _) if over => error.set(Some(why)),
                    Character::None if over => error.set(None),
                    character => {
                        error.set(None);
                        set_character.emit((index, character));
                    }
                }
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
    let why = (*error).clone().or_else(|| match &props.character {
        Character::Invalid(why, _) => Some(why.clone()),
        _ => None,
    });
    let name_row = match &pasted {
        Some(snapshot) => html! {
            <>
                <div class="name-row" title={summary_of(snapshot)}>
                    <span class="name">{ character_name(snapshot) }</span>
                    <span class="level">{ format!("level {}", snapshot.level) }</span>
                </div>
                if let Some(file) = web::planning::ADDON_FILE.filter(|_| web::planning::older_addon(snapshot.addon.as_deref())) {
                    <div class="warning small older-addon">
                        { "Copied with an older addon: " }
                        <a href={file} download={file}>{ "get the new one" }</a>
                    </div>
                }
                if web::planning::flights_missing(snapshot) {
                    <div class="warning small no-flights"
                        title="The addon records your flight paths when a flight master's map opens. Without them the plan walks, and sends you for flight paths you already have.">
                        { "No flight paths: open a flight master, then copy again" }
                    </div>
                }
            </>
        },
        None if props.open => html! {},
        None => html! { <div class="muted new">{ "New character" }</div> },
    };
    let paste_row = html! {
        <div class="paste">
            <textarea ref={paste_box} class="paste-box" rows="2"
                placeholder="Ctrl+V the string from /wgm" oninput={on_paste} />
            if let Some(why) = why {
                <span class="error small">{ why }</span>
            }
        </div>
    };
    let paste_title = if pasted.is_some() {
        "Paste a newer copy from game: in game, /wgm, Copy my character"
    } else {
        "Paste from game: in game, /wgm, Copy my character"
    };
    html! {
        <div class={classes!("card", if main { "main" } else { "companion" })}
            data-index={index.to_string()}>
            <div class="card-head">
                if main {
                    <span class="badge">{ "Main" }</span>
                }
                <span class="spacer" />
                <button type="button" class={classes!("icon", "paste", (props.open || props.reading).then_some("active"))}
                    aria-label="Paste from game" title={paste_title}
                    onclick={emit(&props.open_paste)}>
                    { icon(CLIPBOARD) }
                </button>
                if let Some(snapshot) = &pasted {
                    <button type="button" class="icon clear"
                        aria-label={format!("Clear {}", character_name(snapshot))}
                        title="Clear the pasted character" onclick={on_clear}>
                        { icon(CROSS) }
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
            if props.open {
                { paste_row }
            }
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
pub(crate) const SEARCH: &str = "M18 11a7 7 0 1 1-14 0a7 7 0 1 1 14 0M20 20l-4-4";
const EXTERNAL: &str =
    "M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5";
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
    let name = short_name(&dungeon.name);
    match dungeon.levels {
        Some(levels) => format!("{name} ({}–{})", levels.min, levels.max),
        None => name,
    }
}

/// A dungeon's name as the page lists it: Scarlet Monastery's wings as "SM - Graveyard" and so
/// on (the player: "Abbreviate Scarlet Monastery to SM so they're on one line").
fn short_name(name: &str) -> String {
    match name.strip_prefix("Scarlet Monastery") {
        Some(rest) => format!("SM{rest}"),
        None => name.to_owned(),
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
                            <span class="dungeon-name" title={dungeon.name.clone()}>{ short_name(&dungeon.name) }</span>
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
                            .map_or(dungeon.dungeon.to_string(), |found| short_name(&found.name));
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
                // A boss summoned with an item nobody has: got before the run.
                let summons: Vec<(String, String)> = choice
                    .summons
                    .iter()
                    .filter_map(|item| web::planning::summon_hint(dataset, *item))
                    .collect();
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
                                { for summons.into_iter().map(|(text, title)| html! {
                                    <>
                                        { " · " }
                                        <span class="summon" title={title}>{ text }</span>
                                    </>
                                }) }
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

/// How many quests the skip search lists at most.
const SKIP_MATCHES: usize = 8;

#[derive(Properties)]
pub struct SkippedProps {
    /// The page's dataset, once loaded.
    pub dataset: Option<Rc<Dataset>>,
    pub form: Form,
    /// Quests every pasted character has done: not offered.
    pub done: Rc<BTreeSet<QuestId>>,
    /// The quests in the guide shown: offered first, and tagged.
    pub in_guide: Rc<BTreeSet<QuestId>>,
    /// Skip a quest, or take it back, without planning: that waits for Plan.
    pub on_skip: Callback<(QuestId, bool)>,
}

// The dataset by pointer (comparing it whole would take long). The callback only sets the
// page's form, which is compared.
impl PartialEq for SkippedProps {
    fn eq(&self, other: &Self) -> bool {
        let same_data = match (&self.dataset, &other.dataset) {
            (Some(one), Some(other)) => Rc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        };
        same_data
            && self.form == other.form
            && self.done == other.done
            && self.in_guide == other.in_guide
    }
}

/// The skipped quests: a search box to skip one by name (the player: "It takes a long time to
/// replan sometimes. Lets add it in the Plan tab"), and a pill for each, whose cross takes it
/// back. Neither plans: the next Plan does. Each quest links to Wowhead.
#[function_component(SkippedPanel)]
pub fn skipped_panel(props: &SkippedProps) -> Html {
    let text = use_state(String::new);
    // The match picked with the arrow keys or the mouse.
    let chosen = use_state(|| 0usize);
    // The box has the keyboard: the matches show.
    let focused = use_state(|| false);
    let typed = text.trim().chars().count() >= 2;
    let listing = *focused && typed && props.dataset.is_some();
    let (found, more) = match &props.dataset {
        Some(dataset) if listing => web::planning::skip_matches(
            dataset,
            &props.form,
            &props.done,
            &props.in_guide,
            &text,
            SKIP_MATCHES,
        ),
        _ => (Vec::new(), 0),
    };
    let pick = {
        let on_skip = props.on_skip.clone();
        let text = text.clone();
        let chosen = chosen.clone();
        Callback::from(move |id: QuestId| {
            on_skip.emit((id, true));
            text.set(String::new());
            chosen.set(0);
        })
    };
    let on_input = {
        let text = text.clone();
        let chosen = chosen.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(input) = event.target_dyn_into::<HtmlInputElement>() {
                text.set(input.value());
                chosen.set(0);
            }
        })
    };
    let on_key = {
        let ids: Vec<QuestId> = found.iter().map(|found| found.id).collect();
        let chosen = chosen.clone();
        let text = text.clone();
        let pick = pick.clone();
        Callback::from(move |event: KeyboardEvent| match event.key().as_str() {
            "ArrowDown" => {
                event.prevent_default();
                chosen.set((*chosen + 1).min(ids.len().saturating_sub(1)));
            }
            "ArrowUp" => {
                event.prevent_default();
                chosen.set(chosen.saturating_sub(1));
            }
            "Enter" => {
                if let Some(&id) = ids.get(*chosen) {
                    event.prevent_default();
                    pick.emit(id);
                }
            }
            "Escape" => text.set(String::new()),
            _ => {}
        })
    };
    let on_focus = {
        let focused = focused.clone();
        Callback::from(move |_: FocusEvent| focused.set(true))
    };
    let on_blur = {
        let focused = focused.clone();
        Callback::from(move |_: FocusEvent| focused.set(false))
    };
    // A match is picked by its click; the box keeps the keyboard meanwhile.
    let keep_focus = Callback::from(|event: MouseEvent| event.prevent_default());
    let name_of = |id: QuestId| {
        props
            .dataset
            .as_ref()
            .and_then(|dataset| dataset.quest(id))
            .map_or_else(
                || (id.to_string(), None),
                |quest| (quest.name.clone(), Some(quest.level)),
            )
    };
    let shared = |id: QuestId| {
        props
            .dataset
            .as_ref()
            .is_some_and(|dataset| web::planning::name_shared(dataset, &props.form, id))
    };
    html! {
        <section class="panel skipped" aria-labelledby="skipped">
            <h2 id="skipped" title="Never planned; kept in this browser. Quests already in your log are abandoned.">
                { "Skipped quests" }
            </h2>
            <div class="skip-search">
                <label class="search-box" title="Quests never to plan: type part of a name">
                    { icon(SEARCH) }
                    <input type="search" role="combobox" aria-label="Skip a quest"
                        aria-expanded={listing.to_string()} aria-controls="skip-matches"
                        autocomplete="off" spellcheck="false" placeholder="Skip a quest…"
                        value={(*text).clone()} oninput={on_input} onkeydown={on_key}
                        onfocus={on_focus} onblur={on_blur} />
                </label>
                if listing {
                    <ul id="skip-matches" class="skip-matches" role="listbox" aria-label="Quests to skip">
                        { for found.iter().enumerate().map(|(index, found)| {
                            let id = found.id;
                            let pick = pick.clone();
                            let hover = {
                                let chosen = chosen.clone();
                                Callback::from(move |_: MouseEvent| chosen.set(index))
                            };
                            let place = found.zone.as_ref().map_or_else(
                                || found.level.to_string(),
                                |zone| format!("{} · {zone}", found.level),
                            );
                            html! {
                                <li role="option" class={classes!("match", (index == *chosen).then_some("chosen"))}
                                    aria-selected={(index == *chosen).to_string()}
                                    data-quest={id.0.to_string()}
                                    title={format!("Quest {}: level {}", id.0, found.level)}
                                    onmousedown={keep_focus.clone()} onmouseenter={hover}
                                    onclick={Callback::from(move |_: MouseEvent| pick.emit(id))}>
                                    <span class="match-name">{ highlighted(&found.name, &text) }</span>
                                    if props.in_guide.contains(&id) {
                                        <span class="in-guide">{ "in the guide" }</span>
                                    }
                                    <span class="match-place">{ place }</span>
                                    { wowhead_link(id, &found.name) }
                                </li>
                            }
                        }) }
                        if found.is_empty() {
                            <li class="none muted">{ "No quest found" }</li>
                        }
                        if more > 0 {
                            <li class="more muted">{ format!("and {more} more") }</li>
                        }
                    </ul>
                }
            </div>
            if !props.form.skip.is_empty() {
                <ul class="pills">
                    { for props.form.skip.iter().map(|&id| {
                        let on_skip = props.on_skip.clone();
                        let (quest, level) = name_of(id);
                        html! {
                            <li data-quest={id.0.to_string()}>
                                { &quest }
                                if let Some(level) = level.filter(|_| shared(id)) {
                                    <span class="muted small">{ format!("level {level}") }</span>
                                }
                                { wowhead_link(id, &quest) }
                                <button type="button" class="unskip" aria-label={format!("Plan {quest} again")}
                                    title="Plan this quest again"
                                    onclick={Callback::from(move |_: MouseEvent| on_skip.emit((id, false)))}>
                                    { icon(CROSS) }
                                </button>
                            </li>
                        }
                    }) }
                </ul>
            }
        </section>
    }
}

/// A quest's name with what was typed marked.
pub(crate) fn highlighted(name: &str, text: &str) -> Html {
    let typed = text.trim().to_lowercase();
    let lower = name.to_lowercase();
    // Only where lower case keeps the name's byte offsets (every name in the data).
    let at = lower
        .find(&typed)
        .filter(|_| !typed.is_empty() && lower.len() == name.len());
    match at {
        Some(at) if name.is_char_boundary(at) && name.is_char_boundary(at + typed.len()) => {
            let end = at + typed.len();
            html! { <>{ &name[..at] }<mark>{ &name[at..end] }</mark>{ &name[end..] }</> }
        }
        _ => html! { { name } },
    }
}

/// The quest on Wowhead's WoW Forever database, in a new tab; clicking it picks nothing.
pub fn wowhead_link(id: QuestId, name: &str) -> Html {
    html! {
        <a class="wowhead" href={format!("https://www.wowhead.com/forever/quest={}", id.0)}
            target="_blank" rel="noopener" title="On Wowhead" aria-label={format!("{name} on Wowhead")}
            onmousedown={Callback::from(|event: MouseEvent| event.prevent_default())}
            onclick={Callback::from(|event: MouseEvent| event.stop_propagation())}>
            { icon(EXTERNAL) }
        </a>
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
    note: Option<String>,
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
            } else if let Some(note) = note {
                <span class="plan-note muted">{ note }</span>
            }
        </div>
    }
}

/// How many quests were skipped or taken back since the guide shown was planned: the count on
/// the Plan tab.
pub fn skip_changes(skip: &BTreeSet<QuestId>, planned: &BTreeSet<QuestId>) -> usize {
    skip.symmetric_difference(planned).count()
}

/// What the Plan bar says when the skipped quests have changed since the guide shown was
/// planned: skipping waits for Plan.
pub fn skip_note(skip: &BTreeSet<QuestId>, planned: &BTreeSet<QuestId>) -> Option<String> {
    let added = skip.difference(planned).count();
    let taken_back = planned.difference(skip).count();
    match (added, taken_back) {
        (0, 0) => None,
        (added, 0) => Some(format!("{added} skipped since the guide was planned")),
        (0, taken_back) => Some(format!(
            "{taken_back} taken back since the guide was planned"
        )),
        _ => Some("Skipped quests changed since the guide was planned".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_bar_says_how_the_skipped_quests_changed() {
        let set = |ids: &[u32]| ids.iter().copied().map(QuestId).collect::<BTreeSet<_>>();
        assert_eq!(skip_note(&set(&[1, 2]), &set(&[1, 2])), None);
        assert_eq!(
            skip_note(&set(&[1, 2, 3]), &set(&[1])).as_deref(),
            Some("2 skipped since the guide was planned")
        );
        assert_eq!(
            skip_note(&set(&[]), &set(&[1])).as_deref(),
            Some("1 taken back since the guide was planned")
        );
        assert_eq!(
            skip_note(&set(&[2]), &set(&[1])).as_deref(),
            Some("Skipped quests changed since the guide was planned")
        );
        // The Plan tab's count: each skipped or taken back.
        assert_eq!(skip_changes(&set(&[1, 2]), &set(&[1, 2])), 0);
        assert_eq!(skip_changes(&set(&[2, 3]), &set(&[1])), 3);
    }

    #[test]
    fn scarlet_monastery_is_sm_on_the_page() {
        assert_eq!(
            short_name("Scarlet Monastery - Graveyard"),
            "SM - Graveyard"
        );
        assert_eq!(short_name("Wailing Caverns"), "Wailing Caverns");
        assert_eq!(short_name("Dire Maul - North"), "Dire Maul - North");
    }

    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(435), "435");
        assert_eq!(thousands(3950), "3,950");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
