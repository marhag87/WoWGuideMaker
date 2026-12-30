//! The result of a plan, in two tabs: the Guide (its figures, the strings to copy into the game,
//! the files) and Steps & map, which owns the whole window: the steps on the left, the map on
//! the right, and the wheel only ever moves from step to step (Ctrl + wheel zooms the map).

use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::file::Blob;
use gloo::file::ObjectUrl;
use gloo::timers::callback::Timeout;
use model::Dataset;
use model::QuestId;
use wasm_bindgen::JsCast;
use web::planning::GamePart;
use web::planning::Output;
use web_sys::HtmlAnchorElement;
use web_sys::HtmlInputElement;
use web_sys::HtmlSelectElement;
use yew::prelude::*;

use crate::inputs::thousands;
use crate::map;
use export::zip;

/// The addon folder name of downloaded RestedXP guides.
const ADDON: &str = "WoWGuideMaker_Guide";

/// Wheel movement, in pixels, that makes one step: a mouse notch is about 100.
const WHEEL_NOTCH: f64 = 40.0;

/// The shortest time between two steps by the wheel, so a trackpad's momentum doesn't race.
const WHEEL_PAUSE_MS: f64 = 150.0;

/// Following the list, the map shows the selected step and this many after it.
const FOLLOW_STEPS: usize = 10;

/// How far down the list the current step sits: a quarter, so the steps before it show too.
const STEP_LINE: f64 = 0.25;

/// Page Up and Page Down move this many steps.
const PAGE_STEPS: isize = 10;

/// The height of the handle on the bar beside the steps, in pixels (as in the stylesheet).
const THUMB_PX: f64 = 36.0;

/// How many quests the steps' search box lists at most.
const STEP_MATCHES: usize = 8;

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

const CLIPBOARD: &str =
    "M9 3h6v4H9zM16 5h2a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2";
const CHECK: &str = "M5 12l5 5L20 7";
const DOWNLOAD: &str = "M12 4v11M7 10l5 5 5-5M5 20h14";
const LINK: &str = "M10 13a5 5 0 0 0 7.07 0l3-3a5 5 0 0 0-7.07-7.07l-1.5 1.5M14 11a5 5 0 0 0-7.07 0l-3 3a5 5 0 0 0 7.07 7.07l1.5-1.5";

/// A line icon.
fn icon(path: &'static str) -> Html {
    html! {
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d={path} />
        </svg>
    }
}

/// The text file of a shared guide: what it is, how to open it, and its link, which the page's
/// Open shared finds in it (`web::share::find`).
fn share_file_text(name: &str, link: &str) -> String {
    format!(
        "WoWGuideMaker: {name}\n\nOpen the link in a browser, or on the page press Open shared and \
         pick this file.\n\n{link}\n"
    )
}

/// A guide string's copy button, for screen readers and tests: "Copy part 2 of 9: levels
/// 14–19", "Copy Rogue's guide", "Copy Rogue's part 2 of 9: levels 14–19", "Copy the guide".
pub fn copy_label(part: &GamePart) -> String {
    match (part.character.as_str(), part.label.as_str()) {
        ("", "") => "Copy the guide".to_owned(),
        ("", label) => format!("Copy {}", label.to_lowercase()),
        (character, "") => format!("Copy {character}'s guide"),
        (character, label) => format!("Copy {character}'s {}", label.to_lowercase()),
    }
}

/// One row of the Guide card: whose guide, and its parts (indices into `Output::game`).
struct GuideRow {
    title: String,
    under: String,
    parts: Vec<usize>,
}

/// The Guide card's grid: its rows, and the parts for everyone after each row's own.
struct Grid {
    rows: Vec<GuideRow>,
    /// Indices into `Output::game`: a split group's one guide together, a cell across every
    /// row after the characters' guides alone. Empty unless the rows are characters'.
    shared: Vec<usize>,
}

/// The Guide card's grid. Its rows: the group's one guide ("Everyone"), the character's alone,
/// or one per character (starting apart, or two RestedXP can't tell apart); starting apart,
/// the guide together is one for everyone when RestedXP can tell them apart.
fn guide_grid(guide: &Output) -> Grid {
    let own = guide.game.iter().any(|part| !part.character.is_empty());
    // A row for every character of a group with guides of its own, even one without (a host
    // that had no steps alone has only the guide together).
    let mut rows: Vec<(String, Vec<usize>)> = if own {
        guide
            .characters
            .iter()
            .map(|character| (character.clone(), Vec::new()))
            .collect()
    } else {
        Vec::new()
    };
    let mut shared = Vec::new();
    for (index, part) in guide.game.iter().enumerate() {
        if own && part.character.is_empty() {
            shared.push(index);
            continue;
        }
        match rows.iter_mut().find(|(who, _)| *who == part.character) {
            Some((_, parts)) => parts.push(index),
            None => rows.push((part.character.clone(), vec![index])),
        }
    }
    let rows = rows
        .into_iter()
        .map(|(character, parts)| {
            let (title, under) = if character.is_empty() {
                if guide.who.len() > 1 {
                    ("Everyone".to_owned(), guide.who.join(", "))
                } else {
                    (
                        guide.who.first().cloned().unwrap_or_default(),
                        String::new(),
                    )
                }
            } else {
                // Its race and class, unless another has the same ("Hunter 1", "Hunter 2").
                let who = guide
                    .characters
                    .iter()
                    .position(|name| *name == character)
                    .and_then(|member| guide.who.get(member))
                    .cloned()
                    .unwrap_or_default();
                let unique = guide.who.iter().filter(|other| **other == who).count() == 1;
                if unique && !who.is_empty() {
                    (who, String::new())
                } else {
                    (character.clone(), who)
                }
            };
            GuideRow {
                title,
                under,
                parts,
            }
        })
        .collect();
    Grid { rows, shared }
}

#[derive(Properties)]
pub struct GuideTabProps {
    pub guide: Rc<Output>,
    /// The strings copied, by index into `Output::game`, so each character sees where it got
    /// to; kept by the page, across visits too.
    pub copied: Rc<BTreeSet<usize>>,
    pub on_copied: Callback<Rc<BTreeSet<usize>>>,
}

// The guide by pointer, as a new plan is always a new `Rc`. The callback only sets the page's
// state, so an older one does as well.
impl PartialEq for GuideTabProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.guide, &other.guide) && self.copied == other.copied
    }
}

/// The Guide tab: the plan's name and figures, its guide strings as a grid (a row per guide, a
/// column per part, a copy icon in each cell), where a group that started apart meets, and the
/// files to download.
#[function_component(GuideTab)]
pub fn guide_tab(props: &GuideTabProps) -> Html {
    let guide = &props.guide;
    let copied = &props.copied;
    let copy = |index: usize| {
        let guide = guide.clone();
        let copied = copied.clone();
        let on_copied = props.on_copied.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(part) = guide.game.get(index) else {
                return;
            };
            if let Some(window) = web_sys::window() {
                let _ = window.navigator().clipboard().write_text(&part.string);
            }
            let mut next = BTreeSet::clone(&copied);
            next.insert(index);
            on_copied.emit(Rc::new(next));
        })
    };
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
    // Sharing: the link to this guide, opening on everyone's steps (the player: "If two people
    // want to run together it would be nice if they could see the map etc."), copied, or as a
    // text file where a link that long is cut.
    let link_copied = use_state_eq(|| false);
    let link = (!guide.share.is_empty()).then(|| {
        let page = gloo::utils::window().location().href().unwrap_or_default();
        web::share::link(&page, &guide.share)
    });
    let copy_link = {
        let link = link.clone();
        let link_copied = link_copied.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(link) = &link else {
                return;
            };
            if let Some(window) = web_sys::window() {
                let _ = window.navigator().clipboard().write_text(link);
            }
            link_copied.set(true);
            let link_copied = link_copied.clone();
            Timeout::new(3000, move || link_copied.set(false)).forget();
        })
    };
    let share_file = {
        let link = link.clone();
        let name = guide.name.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(link) = &link else {
                return;
            };
            download(
                &format!("{name}.txt"),
                "text/plain",
                share_file_text(&name, link).as_bytes(),
            );
        })
    };
    let length = link.as_ref().map_or(0, String::len);
    let too_long = length > web::share::MESSAGE_LIMIT;
    let figures = guide.figures;
    let Grid { rows, shared } = guide_grid(guide);
    let own_columns = rows.iter().map(|row| row.parts.len()).max().unwrap_or(0);
    let columns = own_columns + shared.len();
    // Each column's levels, from the first row that has it, or the part for everyone.
    let header = |column: usize| {
        let index = match column.checked_sub(own_columns) {
            Some(after) => shared.get(after),
            None => rows.iter().find_map(|row| row.parts.get(column)),
        };
        index.and_then(|&index| guide.game.get(index))
    };
    let mut notes = Vec::new();
    if rows.len() > 1 && !shared.is_empty() {
        notes.push("a guide each alone, then one for everyone");
    } else if rows.len() > 1 {
        notes.push("a guide each");
    }
    if columns > 1 {
        notes.push("each part leads to the next");
    }
    let note = notes.join("; ");
    let note = note
        .get(..1)
        .map(|first| format!("{}{}", first.to_uppercase(), &note[1..]))
        .unwrap_or_default();
    // A part's copy icon, ticked once copied.
    let copy_button = |index: usize| {
        let part = &guide.game[index];
        let done = copied.contains(&index);
        let (low, high) = part.levels;
        let title = if done {
            "Copied".to_owned()
        } else {
            format!(
                "Levels {low}–{high}, {} steps. Copy, then in game right-click the WoWGuideMaker minimap button and press Ctrl+V{}",
                part.steps,
                if part.character.is_empty() && guide.who.len() > 1 {
                    " (in each character's game)"
                } else {
                    ""
                }
            )
        };
        html! {
            <button type="button" class={classes!("copy", done.then_some("copied"))}
                data-part={index.to_string()} aria-label={copy_label(part)}
                {title} onclick={copy(index)}>
                { icon(if done { CHECK } else { CLIPBOARD }) }
            </button>
        }
    };
    html! {
        <section class="guide-tab" data-summary={guide.summary.clone()}>
            <div class="result-head">
                <h2>{ &guide.name }</h2>
                if !guide.note.is_empty() {
                    <p class="warning">{ &guide.note }</p>
                }
                <div class="tiles">
                    <div class="tile predicted">
                        <span class="muted small">{ "Predicted" }</span>
                        <span class="tile-value">{ export::clock(figures.seconds) }</span>
                    </div>
                    <div class="tile levels">
                        <span class="muted small">{ "Levels" }</span>
                        <span class="tile-value">{ format!("{} → {}", figures.from_level, figures.to_level) }</span>
                    </div>
                    <div class="tile quests">
                        <span class="muted small">{ "Quests" }</span>
                        <span class="tile-value">{ thousands(u32::try_from(figures.quests).unwrap_or(u32::MAX)) }</span>
                    </div>
                    <div class="tile steps">
                        <span class="muted small">{ "Steps" }</span>
                        <span class="tile-value">{ thousands(u32::try_from(figures.steps).unwrap_or(u32::MAX)) }</span>
                    </div>
                </div>
            </div>
            <section class="panel guide-card" aria-labelledby="guide-strings">
                <h2 id="guide-strings">{ "Guide" }</h2>
                if !note.is_empty() {
                    <p class="muted small" title="Import each in that character's game, in order: right-click the WoWGuideMaker minimap button and press Ctrl+V. A long guide comes in parts, as one long guide crashes RestedXP.">
                        { note }
                    </p>
                }
                <div class="grid-scroll">
                    <table class="parts">
                        <thead>
                            <tr>
                                <th scope="col" class="who">{ "Part" }</th>
                                { for (0..columns).map(|column| html! {
                                    <th scope="col">{ column + 1 }</th>
                                }) }
                            </tr>
                            <tr class="levels">
                                <th scope="col" class="who">{ "Levels" }</th>
                                { for (0..columns).map(|column| {
                                    let part = header(column);
                                    let (low, high) = part.map_or((0, 0), |part| part.levels);
                                    let alone = part.is_some_and(|part| part.alone);
                                    html! {
                                        <th scope="col" title={alone.then_some("Each alone, from its own start")}>
                                            if alone {
                                                { "Alone" }<br />
                                            }
                                            { format!("{low}–{high}") }
                                        </th>
                                    }
                                }) }
                            </tr>
                        </thead>
                        <tbody>
                            { for rows.iter().enumerate().map(|(at, row)| html! {
                                <tr>
                                    <th scope="row" class="who">
                                        { &row.title }
                                        if !row.under.is_empty() {
                                            <span class="muted small under">{ &row.under }</span>
                                        }
                                    </th>
                                    { for (0..own_columns).map(|column| match row.parts.get(column) {
                                        Some(&index) => html! { <td>{ copy_button(index) }</td> },
                                        None => html! { <td /> },
                                    }) }
                                    // The guide together, one for everyone: a cell across every
                                    // row, in the first.
                                    if at == 0 {
                                        { for shared.iter().map(|&index| html! {
                                            <td class="shared" rowspan={rows.len().to_string()}>
                                                { copy_button(index) }
                                            </td>
                                        }) }
                                    }
                                </tr>
                            }) }
                        </tbody>
                    </table>
                </div>
            </section>
            <div class="pair">
                if let Some(meeting) = &guide.meeting {
                    <section class="panel where-to-meet" aria-labelledby="meet">
                        <h2 id="meet">{ "Where to meet" }</h2>
                        <span class="meet-place">{ format!("Level {}, at the {}: {}", meeting.level, meeting.host, meeting.place) }</span>
                        <span class="muted small">{
                            meeting
                                .alone
                                .iter()
                                .map(|(who, seconds)| format!("{who} alone {}", export::clock(*seconds)))
                                .chain(std::iter::once(format!("together {}", export::clock(meeting.together))))
                                .collect::<Vec<_>>()
                                .join(" · ")
                        }</span>
                    </section>
                }
                <section class="panel files" aria-labelledby="files">
                    <h2 id="files">{ "Files" }</h2>
                    <div class="downloads">
                        <button type="button" class="quiet" onclick={restedxp}
                            title={format!("Unzip into Interface/AddOns (it makes the {ADDON} folder); needs RestedXP")}>
                            { icon(DOWNLOAD) }{ "RestedXP addon" }
                        </button>
                        <button type="button" class="quiet" onclick={markdown}>
                            { icon(DOWNLOAD) }{ "Markdown" }
                        </button>
                    </div>
                </section>
                <section class="panel share" aria-labelledby="share"
                    data-link={link.clone().unwrap_or_default()}>
                    <h2 id="share">{ "Share" }</h2>
                    if link.is_some() {
                        <div class="downloads">
                            <button type="button" class={classes!("quiet", "copy-link", link_copied.then_some("copied"))}
                                onclick={copy_link}
                                title="A link that opens this guide, with its steps and map, in another browser. The route is in the link itself: nothing is uploaded.">
                                { icon(if *link_copied { CHECK } else { LINK }) }
                                { if *link_copied { "Link copied" } else { "Copy link" } }
                            </button>
                            <button type="button" class="quiet share-file" onclick={share_file}
                                title="The link in a text file, for where a link this long is cut: on the page, Open shared takes the file">
                                { icon(DOWNLOAD) }{ "Text file" }
                            </button>
                        </div>
                        <span class={classes!("muted", "small", "link-length", too_long.then_some("too-long"))}
                            title={format!("Discord cuts messages at {} characters", thousands(web::share::MESSAGE_LIMIT as u32))}>
                            { thousands(u32::try_from(length).unwrap_or(u32::MAX)) }
                            { if too_long { " characters: too long for a Discord message, send the text file" } else { " characters" } }
                        </span>
                    } else {
                        <span class="muted small">{ "Plan again to share this guide" }</span>
                    }
                </section>
            </div>
        </section>
    }
}

#[derive(Properties)]
pub struct StepsProps {
    pub guide: Rc<Output>,
    /// The page's dataset, once loaded: the search box finds quests by its names.
    pub dataset: Option<Rc<Dataset>>,
    pub set_skip: Callback<(QuestId, bool)>,
    /// The quests skipped now: their steps' buttons say so, until Plan leaves them out.
    pub skipped: BTreeSet<QuestId>,
    /// The map art there is.
    pub art: Rc<web::planning::Art>,
    /// The step to start on: the one last picked, kept while the tab is closed.
    pub start: usize,
    /// Told each step picked.
    pub on_step: Callback<usize>,
    /// Whether its tab is shown: once built it stays in the page, hidden on the other tabs.
    pub active: bool,
}

// By pointer: comparing a 1-60 guide's contents on every render of the page would be slow, and
// a new plan is always a new `Rc`.
impl PartialEq for StepsProps {
    fn eq(&self, other: &Self) -> bool {
        let same_data = match (&self.dataset, &other.dataset) {
            (Some(one), Some(other)) => Rc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        };
        Rc::ptr_eq(&self.guide, &other.guide)
            && same_data
            && self.set_skip == other.set_skip
            && self.skipped == other.skipped
            && Rc::ptr_eq(&self.art, &other.art)
            && self.start == other.start
            && self.on_step == other.on_step
            && self.active == other.active
    }
}

/// The steps shown: everyone's, or one character's of a group (the player: "can I toggle which
/// character is shown in the web steps/map view?").
#[derive(PartialEq)]
struct Shown {
    /// The character, by its place in the group; `None`: everyone.
    member: Option<usize>,
    /// Indices into `Output::rows`, in order.
    indices: Vec<usize>,
    /// Their step numbers, in order.
    numbers: Vec<usize>,
}

impl Shown {
    fn new(guide: &Output, member: Option<usize>) -> Self {
        let indices: Vec<usize> = guide
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| member.is_none_or(|member| row.members.contains(&member)))
            .map(|(index, _)| index)
            .collect();
        let numbers = indices
            .iter()
            .map(|&index| guide.rows[index].number)
            .collect();
        Self {
            member,
            indices,
            numbers,
        }
    }

    /// The step shown at or after `number`, else the last one.
    fn at_or_after(&self, number: usize) -> Option<usize> {
        let at = self.numbers.partition_point(|&shown| shown < number);
        self.numbers
            .get(at)
            .or_else(|| self.numbers.last())
            .copied()
    }

    /// The step shown `by` steps on from `number` (back when negative), stopping at the first
    /// and the last; `None` when it can't move.
    fn step(&self, number: usize, by: isize) -> Option<usize> {
        let at = self.numbers.binary_search(&number).ok()?;
        let last = self.numbers.len().checked_sub(1)?;
        let to = at.saturating_add_signed(by).min(last);
        (to != at).then(|| self.numbers[to])
    }

    /// Where `number` is among the steps shown, from 1.
    fn position(&self, number: usize) -> usize {
        self.numbers.partition_point(|&shown| shown < number) + 1
    }

    /// The step shown up to `count` steps on from `number`.
    fn ahead(&self, number: usize, count: usize) -> usize {
        let at = self.numbers.partition_point(|&shown| shown < number);
        self.numbers
            .get((at + count).min(self.numbers.len().saturating_sub(1)))
            .copied()
            .unwrap_or(number)
    }

    /// The map's steps to show: all of them for everyone.
    fn only(&self) -> Option<Rc<BTreeSet<usize>>> {
        self.member
            .map(|_| Rc::new(self.numbers.iter().copied().collect()))
    }
}

/// Scroll the list so step `number`'s row is on the step line, a quarter down: gliding there,
/// or at once.
fn scroll_list(list: &NodeRef, number: usize, smooth: bool) {
    let Some(list) = list.cast::<web_sys::HtmlElement>() else {
        return;
    };
    let row = list
        .query_selector(&format!("li.step[data-step=\"{number}\"]"))
        .ok()
        .flatten()
        .and_then(|row| row.dyn_into::<web_sys::HtmlElement>().ok());
    let Some(row) = row else {
        return;
    };
    let top = f64::from(row.offset_top()) - f64::from(list.client_height()) * STEP_LINE;
    let options = web_sys::ScrollToOptions::new();
    options.set_top(top.max(0.0));
    options.set_behavior(if smooth {
        web_sys::ScrollBehavior::Smooth
    } else {
        web_sys::ScrollBehavior::Instant
    });
    list.scroll_to_with_scroll_to_options(&options);
}

/// The step at height `client_y` on the bar beside the list: the bar's top is the first step
/// shown, its bottom the last, the handle centred on the pointer.
fn bar_step(bar: &NodeRef, shown: &Shown, client_y: i32) -> Option<usize> {
    let rect = bar.cast::<web_sys::Element>()?.get_bounding_client_rect();
    let span = (rect.height() - THUMB_PX).max(1.0);
    let fraction = ((f64::from(client_y) - rect.top() - THUMB_PX / 2.0) / span).clamp(0.0, 1.0);
    let last = shown.numbers.len().checked_sub(1)?;
    let at = (fraction * last as f64).round() as usize;
    shown.numbers.get(at).copied()
}

/// Give the keyboard to the steps view: its keys go to the window's listener all the same, and
/// whatever had it (the tab's button, a button clicked) no longer shows a focus ring.
fn take_keys(root: &NodeRef) {
    if let Some(root) = root.cast::<web_sys::HtmlElement>() {
        let _ = root.focus();
    }
}

/// One step of the list, with the level header before it when the level changes.
#[derive(Properties)]
struct StepRowProps {
    guide: Rc<Output>,
    /// Index into `guide.rows`.
    index: usize,
    /// The row shown before it, if any (one character's steps leave others out).
    previous: Option<usize>,
    /// Whose levels the headers show: a character of the group, or `None` for the group's.
    member: Option<usize>,
    selected: bool,
    /// Its quest is skipped now, waiting for Plan.
    skipped: bool,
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
            && self.previous == other.previous
            && self.member == other.member
            && self.selected == other.selected
            && self.skipped == other.skipped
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
    // The section a step is in (a split group's: each alone, then together).
    let sections = &props.guide.sections;
    let section_of = |number: usize| sections.iter().rposition(|(first, _)| *first <= number);
    let previous = props.previous.map(|index| &rows[index]);
    let section = section_of(number)
        .filter(|&at| previous.is_none_or(|previous| section_of(previous.number) != Some(at)))
        .map(|at| html! { <li class="section">{ &sections[at].1 }</li> });
    let level_of = |row: &export::Row| {
        props
            .member
            .and_then(|member| row.levels.get(member).copied())
            .unwrap_or(row.level)
    };
    let level = level_of(row);
    let header = (section.is_some() || previous.is_none_or(|previous| level_of(previous) != level))
        .then(|| html! { <li class="level">{ format!("Level {level}") }</li> });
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
                <span class="time">{ &row.time }</span>
                // The place and the step's buttons on one line under the text: the buttons
                // don't widen the time's column (the player: "The formatting for the wowhead
                // link made things look messy if there is a long header and short time").
                <span class="step-sub">
                    <span class="place">{ &row.place }</span>
                    { crate::map::tag_pills(&row.tags) }
                    { row.quest.map(|id| {
                        let set_skip = props.set_skip.clone();
                        let skipped = props.skipped;
                        // Skipping waits for Plan, as on the Plan tab, which counts it; a second
                        // click takes it back.
                        let title = if skipped {
                            "Skipped: left out when you plan again. Click to take it back"
                        } else {
                            "Never plan this quest (not available, or not wanted): left out when you plan again"
                        };
                        html! {
                            <span class="step-actions">
                                // The quest on Wowhead (the player: "Add the wowhead link").
                                { crate::inputs::wowhead_link(id, &format!("Quest {}", id.0)) }
                                <button class={classes!("skip", skipped.then_some("skipped"))}
                                    data-quest={id.0.to_string()} aria-pressed={skipped.to_string()}
                                    title={title}
                                    onclick={Callback::from(move |event: MouseEvent| {
                                        event.stop_propagation();
                                        set_skip.emit((id, !skipped));
                                    })}>
                                    { if skipped { "Skipped" } else { "Skip" } }
                                </button>
                            </span>
                        }
                    }).unwrap_or_default() }
                </span>
                if row.travel.is_some() || row.on_the_way.is_some() || row.rest.is_some() {
                    // One cell for the notes, one under the other.
                    <span class="notes">
                        { row.travel.as_deref().map(|travel| html! {
                            <span class="note travel">{ travel }</span>
                        }).unwrap_or_default() }
                        { row.on_the_way.as_deref().map(|note| html! {
                            <span class="note">{ rich(note) }</span>
                        }).unwrap_or_default() }
                        { row.rest.as_deref().map(|note| html! {
                            <span class="note">{ rich(note) }</span>
                        }).unwrap_or_default() }
                    </span>
                }
            </li>
        </>
    }
}

#[derive(Properties)]
struct StepSearchProps {
    guide: Rc<Output>,
    shown: Rc<Shown>,
    dataset: Option<Rc<Dataset>>,
    /// Go to a step, giving the keys back to the list.
    go: Callback<usize>,
}

// By pointer, as for the view: the guide and the steps shown are new `Rc`s when they change.
impl PartialEq for StepSearchProps {
    fn eq(&self, other: &Self) -> bool {
        let same_data = match (&self.dataset, &other.dataset) {
            (Some(one), Some(other)) => Rc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        };
        Rc::ptr_eq(&self.guide, &other.guide)
            && Rc::ptr_eq(&self.shown, &other.shown)
            && same_data
            && self.go == other.go
    }
}

/// The search box over the steps (the player: "Add a search field in the steps & map view, so
/// we can find quests fast"): the quests of the steps shown, by name or id, in the order the
/// guide comes to them, each with its steps. A quest picked goes to its first step, a step's
/// button to that step; the arrows choose, Enter goes, Escape clears. Its own component, so
/// typing doesn't render the list again.
#[function_component(StepSearch)]
fn step_search(props: &StepSearchProps) -> Html {
    let text = use_state(String::new);
    // The quest picked with the arrow keys or the mouse.
    let chosen = use_state(|| 0usize);
    // The box has the keyboard: the matches show.
    let focused = use_state(|| false);
    let listing = *focused && text.trim().chars().count() >= 2;
    let (found, more) = if listing {
        web::planning::step_matches(
            &props.guide.rows,
            &props.shown.indices,
            props.dataset.as_deref(),
            &text,
            STEP_MATCHES,
        )
    } else {
        (Vec::new(), 0)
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
        let firsts: Vec<usize> = found
            .iter()
            .filter_map(|found| found.steps.first().map(|&(number, _)| number))
            .collect();
        let chosen = chosen.clone();
        let text = text.clone();
        let go = props.go.clone();
        Callback::from(move |event: KeyboardEvent| match event.key().as_str() {
            "ArrowDown" => {
                event.prevent_default();
                chosen.set((*chosen + 1).min(firsts.len().saturating_sub(1)));
            }
            "ArrowUp" => {
                event.prevent_default();
                chosen.set(chosen.saturating_sub(1));
            }
            "Enter" => {
                if let Some(&number) = firsts.get(*chosen) {
                    event.prevent_default();
                    go.emit(number);
                }
            }
            "Escape" => {
                event.prevent_default();
                if text.is_empty() {
                    // Out of the box: the keys step through the list again.
                    if let Some(input) = event.target_dyn_into::<HtmlInputElement>() {
                        let _ = input.blur();
                    }
                } else {
                    text.set(String::new());
                    chosen.set(0);
                }
            }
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
    // A quest or a step is picked by its click; the box keeps the keyboard meanwhile.
    let keep_focus = Callback::from(|event: MouseEvent| event.prevent_default());
    html! {
        <div class="steps-search">
            <label class="search-box" title="Find a quest in the steps: part of its name, or its id">
                { icon(crate::inputs::SEARCH) }
                <input type="search" role="combobox" aria-label="Find a quest"
                    aria-expanded={listing.to_string()} aria-controls="step-matches"
                    autocomplete="off" spellcheck="false" placeholder="Find a quest…"
                    value={(*text).clone()} oninput={on_input} onkeydown={on_key}
                    onfocus={on_focus} onblur={on_blur} />
            </label>
            if listing {
                <ul id="step-matches" class="step-matches" role="listbox" aria-label="Quests in the steps">
                    { for found.iter().enumerate().map(|(index, found)| {
                        let first = found.steps.first().map_or(1, |&(number, _)| number);
                        let go = props.go.clone();
                        let hover = {
                            let chosen = chosen.clone();
                            Callback::from(move |_: MouseEvent| chosen.set(index))
                        };
                        let title = match found.level {
                            Some(level) => format!("Quest {}: level {level}", found.id.0),
                            None => format!("Quest {}", found.id.0),
                        };
                        html! {
                            <li role="option" class={classes!("match", (index == *chosen).then_some("chosen"))}
                                aria-selected={(index == *chosen).to_string()}
                                data-quest={found.id.0.to_string()} {title}
                                onmousedown={keep_focus.clone()} onmouseenter={hover}
                                onclick={Callback::from(move |_: MouseEvent| go.emit(first))}>
                                <span class="match-name">
                                    { crate::inputs::highlighted(&found.name, &text) }
                                    { crate::map::tag_pills(&found.tags) }
                                </span>
                                <span class="match-steps">
                                    { for found.steps.iter().map(|&(number, doing)| {
                                        let go = props.go.clone();
                                        html! {
                                            <button type="button" class="match-step" tabindex="-1"
                                                data-step={number.to_string()}
                                                onclick={Callback::from(move |event: MouseEvent| {
                                                    event.stop_propagation();
                                                    go.emit(number);
                                                })}>
                                                { doing.map_or("Step", export::Doing::verb) }
                                                <span class="match-number">{ number }</span>
                                            </button>
                                        }
                                    }) }
                                </span>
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
    }
}

/// The Steps & map tab: the steps on the left, on a line a quarter down, and the map filling
/// the rest of the window. The page never scrolls: the wheel moves one step a notch (over the
/// list and the map alike; the player: "make scroll always step"), as do the arrow keys (Page
/// Up and Page Down ten, Home and End to the ends); Ctrl + wheel zooms the map.
#[function_component(StepsView)]
pub fn steps_view(props: &StepsProps) -> Html {
    let guide = &props.guide;
    let set_skip = &props.set_skip;
    let skipped = &props.skipped;
    // Following the list (the default): the map shows the step picked and the next few. Or
    // the whole route.
    let follow = use_state(|| true);
    let selected = {
        let start = props.start;
        let last = guide.rows.len().max(1);
        use_state_eq(move || Some(start.clamp(1, last)))
    };
    let hovered = use_state_eq(|| None::<usize>);
    // A group's steps: everyone's, or one character's alone.
    let member = use_state_eq(|| None::<usize>);
    let shown = {
        let guide = guide.clone();
        use_memo(*member, move |&member| Shown::new(&guide, member))
    };
    let route = {
        let guide = guide.clone();
        // The component is keyed by the plan's number: a new plan, a new map.
        use_memo((), move |_| guide.map.clone())
    };
    let list = use_node_ref();
    let root = use_node_ref();
    // The bar beside the list, and whether its handle is being dragged.
    let bar = use_node_ref();
    let dragging = use_state_eq(|| false);
    let held = use_mut_ref(|| false);
    // The same callback from render to render, so the rows that get it don't re-render.
    let pick = {
        let selected = selected.clone();
        use_callback((), move |number: usize, _| selected.set(Some(number)))
    };
    // Each step picked goes on the line, and the page remembers it. Opened on a step far down,
    // the list starts there rather than racing down to it (the player: "Make it start there
    // without scrolling").
    {
        let list = list.clone();
        let on_step = props.on_step.clone();
        let opened = use_mut_ref(|| false);
        // Dragged along the bar, the list jumps rather than glides.
        let dragged = *dragging;
        use_effect_with(*selected, move |&selected| {
            if let Some(number) = selected {
                let smooth = std::mem::replace(&mut *opened.borrow_mut(), true) && !dragged;
                scroll_list(&list, number, smooth);
                on_step.emit(number);
            }
            || ()
        });
    }
    // The view takes the keyboard when it opens, from the tab's button: the keys step through
    // it, and a button clicked last doesn't light up when they do (the player: "Using arrow
    // keys / home / end directly after pressing the Steps & map button gives it a border").
    // Shown again after another tab, the list is put back on the step at once: hidden, it lost
    // its scroll.
    {
        let root = root.clone();
        let list = list.clone();
        let selected = *selected;
        use_effect_with(props.active, move |&active| {
            if active {
                if let Some(number) = selected {
                    scroll_list(&list, number, false);
                }
                take_keys(&root);
            }
            || ()
        });
    }
    let hover = {
        let hovered = hovered.clone();
        use_callback((), move |number: Option<usize>, _| hovered.set(number))
    };
    // A step found by the search box: picked, and the keys back to the list.
    let go = {
        let pick = pick.clone();
        let root = root.clone();
        use_callback((), move |number: usize, _| {
            pick.emit(number);
            take_keys(&root);
        })
    };
    let toggle_follow = {
        let follow = follow.clone();
        Callback::from(move |_: MouseEvent| follow.set(!*follow))
    };
    let current = selected.unwrap_or(1);
    // The keys: the arrows a step, Page Up and Page Down ten, Home and End to the ends.
    {
        let pick = pick.clone();
        let shown = shown.clone();
        let root = root.clone();
        let active = props.active;
        use_effect_with((current, *member, active), move |&(current, _, active)| {
            let keys = gloo::events::EventListener::new_with_options(
                &gloo::utils::window(),
                "keydown",
                gloo::events::EventListenerOptions::enable_prevent_default(),
                move |event| {
                    let Some(event) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                        return;
                    };
                    // Hidden on another tab, the keys are that tab's.
                    if !active
                        || event.alt_key()
                        || event.ctrl_key()
                        || event.meta_key()
                        || event.shift_key()
                        || typing(event)
                    {
                        return;
                    }
                    let to = match event.key().as_str() {
                        "ArrowRight" | "ArrowDown" => shown.step(current, 1),
                        "ArrowLeft" | "ArrowUp" => shown.step(current, -1),
                        "PageDown" => shown.step(current, PAGE_STEPS),
                        "PageUp" => shown.step(current, -PAGE_STEPS),
                        "Home" => shown.numbers.first().copied().filter(|&to| to != current),
                        "End" => shown.numbers.last().copied().filter(|&to| to != current),
                        _ => return,
                    };
                    event.prevent_default();
                    // Off a button clicked before (◀ ▶, Skip, the map's), so it doesn't
                    // light up.
                    take_keys(&root);
                    if let Some(to) = to {
                        pick.emit(to);
                    }
                },
            );
            move || drop(keys)
        });
    }
    // The wheel, anywhere in the view: one step a notch (a trackpad's worth of one), and not
    // faster than the list can follow. Ctrl + wheel is the map's, to zoom.
    let wheel_sum = use_mut_ref(|| 0.0_f64);
    let wheel_stepped_at = use_mut_ref(|| f64::NEG_INFINITY);
    let on_wheel = {
        let pick = pick.clone();
        let shown = shown.clone();
        Callback::from(move |event: WheelEvent| {
            if event.ctrl_key() {
                return;
            }
            event.prevent_default();
            let delta = event.delta_y()
                * match event.delta_mode() {
                    web_sys::WheelEvent::DOM_DELTA_LINE => 16.0,
                    web_sys::WheelEvent::DOM_DELTA_PAGE => 800.0,
                    _ => 1.0,
                };
            if delta == 0.0 {
                return;
            }
            let mut sum = wheel_sum.borrow_mut();
            *sum += delta;
            let now = js_sys::Date::now();
            if sum.abs() < WHEEL_NOTCH || now - *wheel_stepped_at.borrow() < WHEEL_PAUSE_MS {
                return;
            }
            let to = shown.step(current, if *sum > 0.0 { 1 } else { -1 });
            *sum = 0.0;
            *wheel_stepped_at.borrow_mut() = now;
            if let Some(to) = to {
                pick.emit(to);
            }
        })
    };
    // The bar beside the list: a handle where the step picked is among all of them, to drag
    // (or click along the bar) through them fast (the player: "add a scrollbar in the steps
    // window so you can drag quickly and see where you are"). While dragged, a label says the
    // level there.
    let on_bar_down = {
        let bar = bar.clone();
        let shown = shown.clone();
        let pick = pick.clone();
        let dragging = dragging.clone();
        let held = held.clone();
        let root = root.clone();
        Callback::from(move |event: PointerEvent| {
            if event.button() != 0 {
                return;
            }
            event.prevent_default();
            if let Some(element) = bar.cast::<web_sys::Element>() {
                let _ = element.set_pointer_capture(event.pointer_id());
            }
            *held.borrow_mut() = true;
            dragging.set(true);
            take_keys(&root);
            if let Some(number) = bar_step(&bar, &shown, event.client_y()) {
                pick.emit(number);
            }
        })
    };
    let on_bar_move = {
        let bar = bar.clone();
        let shown = shown.clone();
        let pick = pick.clone();
        let held = held.clone();
        Callback::from(move |event: PointerEvent| {
            if *held.borrow()
                && let Some(number) = bar_step(&bar, &shown, event.client_y())
            {
                pick.emit(number);
            }
        })
    };
    let on_bar_up = {
        let dragging = dragging.clone();
        Callback::from(move |_: PointerEvent| {
            *held.borrow_mut() = false;
            dragging.set(false);
        })
    };
    let at = shown.position(current).saturating_sub(1);
    let fraction = at as f64 / shown.numbers.len().saturating_sub(1).max(1) as f64;
    let level_here = guide
        .rows
        .binary_search_by_key(&current, |row| row.number)
        .ok()
        .map(|index| {
            let row = &guide.rows[index];
            member
                .and_then(|member| row.levels.get(member).copied())
                .unwrap_or(row.level)
        });
    let window = (*follow).then(|| (current, shown.ahead(current, FOLLOW_STEPS)));
    // Showing another character's steps: the step picked stays if it is theirs too, else the
    // next of theirs.
    let show_for = {
        let member = member.clone();
        let shown_for = guide.clone();
        let pick = pick.clone();
        Callback::from(move |event: Event| {
            let value = event
                .target_dyn_into::<HtmlSelectElement>()
                .map(|select| select.value())
                .unwrap_or_default();
            let chosen = value.parse::<usize>().ok();
            member.set(chosen);
            let shown = Shown::new(&shown_for, chosen);
            if let Some(to) = shown.at_or_after(current)
                && to != current
            {
                pick.emit(to);
            }
        })
    };
    html! {
        <section ref={root}
            class={classes!("steps-view", "guide-body", follow.then_some("following"), (!props.active).then_some("away"))}
            tabindex="-1" onwheel={on_wheel}>
            <div class="steps-column">
                <div class="steps-head">
                    if guide.characters.len() > 1 {
                        <label class="show-for">{ "Steps for " }
                            <select onchange={show_for}>
                                <option value="" selected={member.is_none()}>{ "Everyone" }</option>
                                { for guide.characters.iter().enumerate().map(|(index, name)| html! {
                                    <option value={index.to_string()} selected={*member == Some(index)}>
                                        { name }
                                    </option>
                                }) }
                            </select>
                        </label>
                    }
                    <StepSearch guide={guide.clone()} shown={shown.clone()}
                        dataset={props.dataset.clone()} {go} />
                    <span class="spacer" />
                    <span class="muted small step-count">{
                        format!("{} of {}", shown.position(current), shown.numbers.len())
                    }</span>
                </div>
                <div class="steps-body">
                    <ol ref={list} class="steps-list">
                        { for shown.indices.iter().enumerate().map(|(at, &index)| {
                            let row = &guide.rows[index];
                            let previous = at.checked_sub(1).map(|at| shown.indices[at]);
                            html! {
                                <StepRow key={row.number} guide={guide.clone()} {index} {previous}
                                    member={*member}
                                    selected={current == row.number}
                                    skipped={row.quest.is_some_and(|id| skipped.contains(&id))}
                                    pick={pick.clone()}
                                    hover={hover.clone()} set_skip={set_skip.clone()} />
                            }
                        }) }
                    </ol>
                    <div ref={bar} class={classes!("step-bar", dragging.then_some("dragging"))}
                        title="Drag, or click along, to move through the steps"
                        onpointerdown={on_bar_down} onpointermove={on_bar_move}
                        onpointerup={on_bar_up.clone()} onpointercancel={on_bar_up}>
                        <div class="step-thumb"
                            style={format!("top: calc((100% - {THUMB_PX}px) * {fraction:.5})")}>
                            if let Some(level) = level_here {
                                <span class="step-thumb-label">{ format!("Level {level}") }</span>
                            }
                        </div>
                    </div>
                </div>
            </div>
            <div class="map-column">
                <map::GuideMapView map={route} selected={Some(current)} hovered={*hovered}
                    {window} only={shown.only()} on_select={pick.clone()}
                    art={props.art.clone()}>
                    <button class="show-all" onclick={toggle_follow}>
                        { if *follow {
                            "Show all steps"
                        } else {
                            "Follow the list"
                        } }
                    </button>
                </map::GuideMapView>
            </div>
        </section>
    }
}
