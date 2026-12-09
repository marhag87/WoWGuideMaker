//! The WoWGuideMaker web app: pick a character and settings, plan a route in the browser, read
//! it, and download the guide (Markdown, or a RestedXP guide addon).
//!
//! Everything runs client-side: the dataset is a static file (`dataset.cbor`, from
//! `wgm web-data`), and planning happens in a Web Worker (`web::planning`), so the page stays
//! responsive. Built with Trunk; see `README.md`.

mod inputs;
mod kept;
mod map;
mod result;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::timers::callback::Timeout;
use gloo::worker::Spawnable;
use gloo::worker::WorkerBridge;
use inputs::Character;
use inputs::Paste;
use inputs::Pasting;
use model::Dataset;
use model::QuestId;
use planner::Progress;
use planner::dungeon::DungeonChoices;
use result::GuideTab;
use result::StepsView;
use web::planning::Ask;
use web::planning::BUILD;
use web::planning::Cbor;
use web::planning::Form;
use web::planning::Output;
use web::planning::PlanWorker;
use web::planning::Request;
use web::planning::Response;
use web::planning::default_target;
use web::planning::load_dataset;
use web::share::Shared;
use web_sys::HtmlElement;
use web_sys::HtmlImageElement;
use web_sys::HtmlInputElement;
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

/// A guide's Steps & map is built this long after the guide shows: hidden, ready for when it is
/// opened, without holding up the guide.
const PREBUILD_MS: u32 = 500;

thread_local! {
    /// The continent maps fetched ahead ([`preload_art`]), by address, kept for the page's life.
    static PRELOADED: RefCell<BTreeMap<String, HtmlImageElement>> = RefCell::default();
}

/// Fetch and decode the continent maps ahead, each once, so Steps & map shows them at once when
/// opened (the player: "Preload the map. It takes a little while for it to load when you swap
/// to the map tab, it should be instant"). Kalimdor's map, 36 megapixels, took a moment to come
/// and be decoded.
fn preload_art(art: &web::planning::Art) {
    PRELOADED.with(|kept| {
        let mut kept = kept.borrow_mut();
        for continent in &art.continents {
            let address = web::planning::map_art(&continent.file);
            if kept.contains_key(&address) {
                continue;
            }
            let Ok(image) = HtmlImageElement::new() else {
                continue;
            };
            image.set_src(&address);
            let decoded = image.decode();
            yew::platform::spawn_local(async move {
                // A map that can't be decoded is drawn without, as before.
                let _ = wasm_bindgen_futures::JsFuture::from(decoded).await;
            });
            kept.insert(address, image);
        }
    });
}

/// The dataset's absolute address, next to the page.
fn dataset_address() -> String {
    let page = gloo::utils::window().location().href().unwrap_or_default();
    let file = web::planning::dataset_file();
    web_sys::Url::new_with_base(&file, &page)
        .map(|url| url.href())
        .unwrap_or(file)
}

/// `?quick` in the page's address: plan without the improvement pass, for the browser tests.
/// The page always improves the route otherwise (the player: "it should always be on").
fn quick() -> bool {
    web_sys::window()
        .and_then(|window| window.location().search().ok())
        .is_some_and(|search| {
            search
                .trim_start_matches('?')
                .split('&')
                .any(|part| part == "quick")
        })
}

fn main() {
    yew::Renderer::<App>::new().render();
}

/// The part of the page's address after `#`, when there is one.
fn fragment() -> Option<String> {
    gloo::utils::window()
        .location()
        .hash()
        .ok()
        .filter(|hash| !hash.is_empty())
}

/// The page's address without its fragment: a shared guide's link, once handled, so that
/// reloading the page doesn't open it again.
fn forget_link() {
    if fragment().is_none() {
        return;
    }
    let window = gloo::utils::window();
    let location = window.location();
    let address = format!(
        "{}{}",
        location.pathname().unwrap_or_default(),
        location.search().unwrap_or_default()
    );
    if let Ok(history) = window.history() {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&address));
    }
}

/// A shared guide to open: the code found in a link or a text file, and what it holds.
type Opening = Rc<(String, Shared)>;

/// The shared guide in some text (a link, a text file's contents), or why there is none.
fn read_share(text: &str) -> Result<Opening, String> {
    let code = web::share::find(text).ok_or("no shared guide's link in it")?;
    let shared = Shared::decode(&code).map_err(|error| error.to_string())?;
    Ok(Rc::new((code, shared)))
}

/// A pasted character as the page keeps one from a shared guide.
fn shared_character(snapshot: Option<&model::Snapshot>) -> Character {
    snapshot.map_or(Character::None, |snapshot| {
        Character::read(&exchange::snapshot::to_shared_string(snapshot))
    })
}

/// The page's tabs: the settings, the guide planned, and its steps and map.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Settings,
    Guide,
    Steps,
}

impl View {
    /// Its name in the browser's storage (`kept.rs`).
    fn key(self) -> &'static str {
        match self {
            View::Settings => "plan",
            View::Guide => "guide",
            View::Steps => "steps",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "plan" => Some(View::Settings),
            "guide" => Some(View::Guide),
            "steps" => Some(View::Steps),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq)]
enum Data {
    Loading,
    Ready(Rc<Dataset>),
    Failed(String),
}

/// The page as on a first visit: the guide planned, the tab and characters gone (Reset).
fn fresh_form() -> Form {
    let mut form = Form::new(BTreeSet::new());
    form.improve = !quick();
    form
}

#[function_component(App)]
fn app() -> Html {
    // What the page kept at the last visit (`kept.rs`); the guide comes later, from IndexedDB.
    let restored = use_memo((), |_| kept::restore());
    let data = use_state(|| Data::Loading);
    let form = use_state({
        let restored = restored.clone();
        move || {
            let mut form = restored.form.clone();
            form.improve = !quick();
            form
        }
    });
    let output = use_state(|| None::<Rc<Output>>);
    let planning = use_state(|| false);
    // The tab shown. A plan from the Plan button opens the Guide; one after skipping a quest
    // (from the steps) stays where it is.
    let view = use_state(|| View::Settings);
    // The tab to open when the answer comes: the Guide for a plan, Steps & map for a shared
    // guide; none for a re-plan after a Skip.
    let open_view = use_mut_ref(|| None::<View>);
    // A shared guide: waiting for the player's yes, as it would take the place of their own;
    // whose steps it opens on; and what went wrong opening one (and whether it can be planned
    // here instead).
    let pending_share = use_state(|| None::<Opening>);
    let share_problem = use_state(|| None::<(String, bool)>);
    // The step last picked in Steps & map, to come back to.
    let last_step = {
        let step = restored.step;
        use_mut_ref(move || step)
    };
    // The plan whose Steps & map is built: kept in the page from then on, hidden on the other
    // tabs, so coming back is instant (the player: "There is a notable delay when you swap to
    // Steps & map"). Built a moment after its guide shows, or when opened before that, so even
    // the first opening is instant (the player: "Preload the map").
    let steps_built = use_mut_ref(|| None::<u32>);
    // How far the worker has got with the newest request.
    let progress = use_state(|| None::<Progress>);
    let character = use_state({
        let restored = restored.clone();
        move || restored.main.clone()
    });
    // The other characters' pasted strings, one per `Form::others`.
    let companions = use_state({
        let restored = restored.clone();
        move || restored.others.clone()
    });
    // The cards whose paste box is open or that are reading the clipboard.
    let pasting = use_reducer_eq(Pasting::default);
    // The guide strings copied (ticked in the Guide tab), by index into `Output::game`.
    let copied = use_state({
        let restored = restored.clone();
        move || Rc::new(restored.copied.clone())
    });
    // A guide kept from another version of the page, marked under the header.
    let old = use_state(|| None::<kept::Old>);
    // The kept guide has been looked for: the browser tests wait for it.
    let looked = use_state(|| false);
    // The map art there is, for the guide map's background.
    let art = use_state(|| Rc::new(web::planning::Art::default()));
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
                // The page's light copy: settings show without waiting for the graphs.
                data.set(
                    match load_dataset(&web::planning::page_dataset_file()).await {
                        Ok(dataset) => Data::Ready(Rc::new(dataset)),
                        Err(error) => Data::Failed(error),
                    },
                );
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
    // The planner's last failure, for a tester's report.
    let failure = use_state(|| None::<String>);
    let worker = {
        let output = output.clone();
        let planning = planning.clone();
        let failure = failure.clone();
        let view = view.clone();
        let open_view = open_view.clone();
        let share_problem = share_problem.clone();
        let progress = progress.clone();
        let requested = requested.clone();
        let choices = choices.clone();
        let choices_requested = choices_requested.clone();
        let old = old.clone();
        let copied = copied.clone();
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
                        kept::save_guide(&planned);
                        output.set(Some(Rc::new(*planned)));
                        old.set(None);
                        copied.set(Rc::new(BTreeSet::new()));
                        planning.set(false);
                        progress.set(None);
                        share_problem.set(None);
                        if let Some(to) = open_view.borrow_mut().take() {
                            view.set(to);
                        }
                    }
                    Response::Choices { number, dungeons } => {
                        if number == *choices_requested.borrow() {
                            choices.set(Some(Rc::new(dungeons)));
                        }
                    }
                    Response::NotReplayed { number, error } => {
                        if number == *requested.borrow() {
                            planning.set(false);
                            progress.set(None);
                            open_view.borrow_mut().take();
                            share_problem.set(Some((
                                format!("Couldn't open the shared guide here: {error}"),
                                true,
                            )));
                        }
                    }
                    Response::Failed(error) => {
                        gloo::console::error!(format!("planning worker: {error}"));
                        failure.set(Some(error));
                        planning.set(false);
                        progress.set(None);
                    }
                })
                // Versioned, so a cached worker from another build is never used.
                .spawn(&web::planning::worker_file())
        })
    };

    // The guide kept from the last visit, shown on the tab it was left on unless a plan was
    // asked for first; marked when another version of the page planned it.
    {
        let output = output.clone();
        let old = old.clone();
        let view = view.clone();
        let requested = requested.clone();
        let restored = restored.clone();
        let looked = looked.clone();
        use_effect_with((), move |_| {
            yew::platform::spawn_local(async move {
                let found = kept::load_guide().await;
                if *requested.borrow() == 0 {
                    match found {
                        kept::Kept::None => {}
                        kept::Kept::Guide(stamp, guide) => {
                            if !stamp.is_current() {
                                old.set(Some(kept::Old {
                                    stamp,
                                    readable: true,
                                }));
                            }
                            output.set(Some(guide));
                            if let Some(shown) = restored.view.as_deref().and_then(View::from_key) {
                                view.set(shown);
                            }
                        }
                        kept::Kept::Unreadable(stamp) => {
                            if !stamp.is_current() {
                                old.set(Some(kept::Old {
                                    stamp,
                                    readable: false,
                                }));
                            }
                        }
                    }
                }
                looked.set(true);
            });
            || ()
        });
    }

    // Once the page's own data is in (so the two downloads don't compete), the worker loads
    // its dataset and gets the navigation graphs ready while the player pastes characters and
    // picks settings: the first plan then waits for neither.
    let prepared = use_mut_ref(|| false);
    {
        let worker = worker.clone();
        let form = form.clone();
        let ready = matches!(*data, Data::Ready(_));
        use_effect_with(ready, move |&ready| {
            if ready && !std::mem::replace(&mut *prepared.borrow_mut(), true) {
                let bridge: std::cell::Ref<'_, WorkerBridge<PlanWorker>> = worker.borrow();
                bridge.send(Request {
                    number: 0,
                    form: (*form).clone(),
                    character: None,
                    others: Vec::new(),
                    dataset: dataset_address(),
                    ask: Ask::Prepare,
                    share: None,
                });
            }
            || ()
        });
    }

    // A newer release on the server, offered as a reload. Checked when the page opens, when
    // its tab is back in front and before each plan; never outside a release.
    let newer = use_state(|| false);
    let check_release = {
        let newer = newer.clone();
        Callback::from(move |_: ()| {
            let newer = newer.clone();
            yew::platform::spawn_local(async move {
                if web::planning::newer_release().await {
                    newer.set(true);
                }
            });
        })
    };
    {
        let check_release = check_release.clone();
        use_effect_with((), move |_| {
            check_release.emit(());
            let listener = gloo::events::EventListener::new(&gloo::utils::window(), "focus", {
                let check_release = check_release.clone();
                move |_| check_release.emit(())
            });
            move || drop(listener)
        });
    }

    {
        let form = form.clone();
        let choices = choices.clone();
        let worker = worker.clone();
        let choices_requested = choices_requested.clone();
        let character = character.clone();
        let companions = companions.clone();
        let key = (
            form.dungeons.clone(),
            form.dungeons_now.clone(),
            form.dungeons_goal(),
            form.race,
            form.class,
            form.others.clone(),
            (*character).clone(),
            (*companions).clone(),
            matches!(*data, Data::Ready(_)),
        );
        use_effect_with(key, move |key| {
            let (dungeons, now, goal, .., ready) = key;
            let none = if *goal {
                now.is_empty()
            } else {
                dungeons.is_empty()
            };
            if !*ready || none {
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
                    ask: Ask::Choices,
                    share: None,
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
    let target_edited = {
        let edited = restored.target_edited;
        use_mut_ref(move || edited)
    };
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

    // Kept in the browser as they change, for the next visit.
    {
        let target_edited = target_edited.clone();
        use_effect_with((*form).clone(), move |form| {
            kept::save_settings(form, *target_edited.borrow());
            || ()
        });
    }
    use_effect_with(
        ((*character).clone(), (*companions).clone()),
        |(main, others)| {
            kept::save_characters(main, others);
            || ()
        },
    );
    use_effect_with(*view, |view| {
        kept::save_view(view.key());
        || ()
    });
    use_effect_with((*copied).clone(), |copied| {
        kept::save_copied(copied);
        || ()
    });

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
        let check_release = check_release.clone();
        Callback::from(move |form: Form| {
            if !matches!(*data, Data::Ready(_)) {
                return;
            }
            check_release.emit(());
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
                ask: Ask::Plan,
                share: None,
            });
        })
    };
    let on_plan = {
        let form = form.clone();
        let run = run.clone();
        let open_view = open_view.clone();
        let last_step = last_step.clone();
        let share_problem = share_problem.clone();
        Callback::from(move |_: MouseEvent| {
            // A new plan opens the Guide and starts its steps from the first; a re-plan after a
            // Skip stays on the step it was at.
            *open_view.borrow_mut() = Some(View::Guide);
            share_problem.set(None);
            *last_step.borrow_mut() = 1;
            kept::save_step(1);
            run.emit((*form).clone());
        })
    };
    // Open a shared guide (`web::share`): its settings and characters take the place of the
    // page's, and the worker replays its route, nothing planned, then Steps & map opens on
    // everyone's steps.
    let open_shared = {
        let form = form.clone();
        let target_edited = target_edited.clone();
        let character = character.clone();
        let companions = companions.clone();
        let pasting = pasting.clone();
        let copied = copied.clone();
        let old = old.clone();
        let last_step = last_step.clone();
        let pending_share = pending_share.clone();
        let share_problem = share_problem.clone();
        let open_view = open_view.clone();
        let output = output.clone();
        let planning = planning.clone();
        let progress = progress.clone();
        let requested = requested.clone();
        let worker = worker.clone();
        Callback::from(move |opening: Opening| {
            let (code, shared) = &*opening;
            let mut next = shared.form.clone();
            next.improve = !quick();
            kept::save_skips(&next.skip);
            *target_edited.borrow_mut() = true;
            let pasted = |index: usize| shared.pasted.get(index).and_then(Option::as_ref);
            character.set(shared_character(pasted(0)));
            companions.set(
                (0..next.others.len())
                    .map(|index| shared_character(pasted(index + 1)))
                    .collect(),
            );
            pasting.dispatch(Paste::CloseAll);
            copied.set(Rc::new(BTreeSet::new()));
            old.set(None);
            pending_share.set(None);
            share_problem.set(None);
            *last_step.borrow_mut() = 1;
            kept::save_step(1);
            *open_view.borrow_mut() = Some(View::Steps);
            planning.set(true);
            progress.set(None);
            let shown = output.as_ref().map_or(0, |previous| previous.number);
            let number = (*requested.borrow()).max(shown) + 1;
            *requested.borrow_mut() = number;
            let bridge: std::cell::Ref<'_, WorkerBridge<PlanWorker>> = worker.borrow();
            bridge.send(Request {
                number,
                form: next.clone(),
                character: None,
                others: Vec::new(),
                dataset: dataset_address(),
                ask: Ask::Replay,
                share: Some(code.clone()),
            });
            form.set(next);
            forget_link();
        })
    };
    // A shared guide's link, as the page opens or pasted into its address bar: opened at once
    // when the page holds nothing of the player's own (or holds this guide), else asked first.
    let arrive = {
        let output = output.clone();
        let own = !matches!(*character, Character::None)
            || companions
                .iter()
                .any(|other| !matches!(other, Character::None));
        let pending_share = pending_share.clone();
        let share_problem = share_problem.clone();
        let open_shared = open_shared.clone();
        Callback::from(move |fragment: String| {
            if web::share::find(&fragment).is_none() {
                return;
            }
            match read_share(&fragment) {
                Err(error) => {
                    share_problem.set(Some((
                        format!("Couldn't open the shared guide: {error}"),
                        false,
                    )));
                    forget_link();
                }
                Ok(opening) => {
                    let same = output
                        .as_ref()
                        .is_some_and(|guide| guide.share == opening.0);
                    if (own || output.is_some()) && !same {
                        pending_share.set(Some(opening));
                    } else {
                        open_shared.emit(opening);
                    }
                }
            }
        })
    };
    // The newest, for the listeners made once.
    let arrive_now = use_mut_ref(|| None::<Callback<String>>);
    *arrive_now.borrow_mut() = Some(arrive);
    // Once the kept guide has been looked for (it may be the player's own to keep).
    {
        let arrive_now = arrive_now.clone();
        use_effect_with(*looked, move |&looked| {
            if looked
                && let Some(fragment) = fragment()
                && let Some(arrive) = arrive_now.borrow().clone()
            {
                arrive.emit(fragment);
            }
            || ()
        });
    }
    {
        let arrive_now = arrive_now.clone();
        use_effect_with((), move |_| {
            let listener =
                gloo::events::EventListener::new(&gloo::utils::window(), "hashchange", move |_| {
                    if let Some(fragment) = fragment()
                        && let Some(arrive) = arrive_now.borrow().clone()
                    {
                        arrive.emit(fragment);
                    }
                });
            move || drop(listener)
        });
    }
    let open_pending = {
        let pending_share = pending_share.clone();
        let open_shared = open_shared.clone();
        Callback::from(move |_: MouseEvent| {
            if let Some(opening) = (*pending_share).clone() {
                open_shared.emit(opening);
            }
        })
    };
    let keep_mine = {
        let pending_share = pending_share.clone();
        Callback::from(move |_: MouseEvent| {
            pending_share.set(None);
            forget_link();
        })
    };
    let dismiss_problem = {
        let share_problem = share_problem.clone();
        Callback::from(move |_: MouseEvent| share_problem.set(None))
    };
    // Open shared, in the header: a link pasted, or the text file picked.
    let open_box = use_state(|| false);
    let open_text = use_state(String::new);
    let open_error = use_state(|| None::<String>);
    let submit_share = {
        let open_box = open_box.clone();
        let open_text = open_text.clone();
        let open_error = open_error.clone();
        let open_shared = open_shared.clone();
        Callback::from(move |text: String| match read_share(&text) {
            Ok(opening) => {
                open_box.set(false);
                open_text.set(String::new());
                open_error.set(None);
                open_shared.emit(opening);
            }
            Err(error) => open_error.set(Some(format!("Couldn't open the shared guide: {error}"))),
        })
    };
    let toggle_open_box = {
        let open_box = open_box.clone();
        let open_error = open_error.clone();
        Callback::from(move |_: MouseEvent| {
            open_error.set(None);
            open_box.set(!*open_box);
        })
    };
    let close_open_box = {
        let open_box = open_box.clone();
        Callback::from(move |_: MouseEvent| open_box.set(false))
    };
    let open_box_keys = {
        let open_box = open_box.clone();
        Callback::from(move |event: KeyboardEvent| {
            if event.key() == "Escape" {
                open_box.set(false);
            }
        })
    };
    let on_open_text = {
        let open_text = open_text.clone();
        Callback::from(move |event: InputEvent| {
            if let Some(area) = event.target_dyn_into::<HtmlTextAreaElement>() {
                open_text.set(area.value());
            }
        })
    };
    let open_pasted = {
        let open_text = open_text.clone();
        let submit_share = submit_share.clone();
        Callback::from(move |_: MouseEvent| submit_share.emit((*open_text).clone()))
    };
    let on_share_file = {
        let open_text = open_text.clone();
        let submit_share = submit_share.clone();
        Callback::from(move |event: Event| {
            let Some(input) = event.target_dyn_into::<HtmlInputElement>() else {
                return;
            };
            let Some(file) = input.files().and_then(|files| files.get(0)) else {
                return;
            };
            // The same file can be picked again.
            input.set_value("");
            let open_text = open_text.clone();
            let submit_share = submit_share.clone();
            yew::platform::spawn_local(async move {
                let text = wasm_bindgen_futures::JsFuture::from(file.text())
                    .await
                    .ok()
                    .and_then(|text| text.as_string())
                    .unwrap_or_default();
                open_text.set(text.clone());
                submit_share.emit(text);
            });
        })
    };
    // The box takes the keyboard as it opens.
    let open_area = use_node_ref();
    {
        let open_area = open_area.clone();
        use_effect_with(*open_box, move |&open| {
            if open && let Some(area) = open_area.cast::<HtmlElement>() {
                let _ = area.focus();
            }
            || ()
        });
    }

    // Skip a quest, or take it back, without planning: that waits for Plan, and the Plan tab
    // counts what waits. From the Skipped quests panel, a dungeon's quests, or a step's Skip
    // button (the player: "When you press skip on the map view, there is no indication that a
    // plan is running. I'm thinking we should add it to the skip list and add a pill on the
    // plan menu tab to indicate there is a change that needs replanning").
    let set_skip = {
        let form = form.clone();
        Callback::from(move |(id, skip): (QuestId, bool)| {
            let mut next = (*form).clone();
            if skip {
                next.skip.insert(id);
            } else {
                next.skip.remove(&id);
            }
            kept::save_skips(&next.skip);
            form.set(next);
        })
    };

    // A tester's report: this page, its settings, the characters pasted in (each with the
    // addon's event log) and what went wrong, copied as one string to paste to the developer
    // (`wgm report` reads it). The player: "make sure they can give me the relevant data when
    // there is a problem".
    let report_copied = use_state(|| false);
    let copy_report = {
        let form = form.clone();
        let character = character.clone();
        let companions = companions.clone();
        let output = output.clone();
        let data = data.clone();
        let failure = failure.clone();
        let report_copied = report_copied.clone();
        Callback::from(move |_: MouseEvent| {
            let mut errors = Vec::new();
            if let Data::Failed(error) = &*data {
                errors.push(format!("quest data: {error}"));
            }
            if let Some(error) = &*failure {
                errors.push(format!("planning: {error}"));
            }
            let pasted = std::iter::once(&*character).chain(companions.iter());
            for (number, pasted) in pasted.clone().enumerate() {
                if let Character::Invalid(error, _) = pasted {
                    errors.push(format!("character {}: {error}", number + 1));
                }
            }
            let window = gloo::utils::window();
            let report = exchange::report::Report {
                build: BUILD.to_owned(),
                release: web::planning::RELEASE.map(str::to_owned),
                time: (js_sys::Date::now() / 1000.0) as i64,
                browser: window.navigator().user_agent().unwrap_or_default(),
                settings: ciborium::Value::serialized(&*form).unwrap_or(ciborium::Value::Null),
                characters: pasted
                    .filter_map(Character::text)
                    .map(str::to_owned)
                    .collect(),
                plan: output.as_ref().map(|guide| guide.summary.clone()),
                errors,
            };
            let _ = window
                .navigator()
                .clipboard()
                .write_text(&exchange::report::to_string(&report));
            report_copied.set(true);
            let report_copied = report_copied.clone();
            gloo::timers::callback::Timeout::new(3000, move || report_copied.set(false)).forget();
        })
    };

    // Reset: everything kept in the browser cleared, and the page as on a first visit. A plan
    // on its way is dropped when it comes.
    let confirm_reset = use_state(|| false);
    let reset = {
        let form = form.clone();
        let target_edited = target_edited.clone();
        let character = character.clone();
        let companions = companions.clone();
        let pasting = pasting.clone();
        let output = output.clone();
        let old = old.clone();
        let copied = copied.clone();
        let view = view.clone();
        let last_step = last_step.clone();
        let steps_built = steps_built.clone();
        let requested = requested.clone();
        let planning = planning.clone();
        let progress = progress.clone();
        let failure = failure.clone();
        let pending_share = pending_share.clone();
        let share_problem = share_problem.clone();
        let confirm_reset = confirm_reset.clone();
        Callback::from(move |_: MouseEvent| {
            kept::forget();
            *requested.borrow_mut() += 1;
            planning.set(false);
            progress.set(None);
            failure.set(None);
            form.set(fresh_form());
            *target_edited.borrow_mut() = false;
            character.set(Character::None);
            companions.set(Vec::new());
            pasting.dispatch(Paste::CloseAll);
            output.set(None);
            old.set(None);
            copied.set(Rc::new(BTreeSet::new()));
            view.set(View::Settings);
            *last_step.borrow_mut() = 1;
            *steps_built.borrow_mut() = None;
            pending_share.set(None);
            share_problem.set(None);
            confirm_reset.set(false);
        })
    };
    let toggle_reset = {
        let confirm_reset = confirm_reset.clone();
        Callback::from(move |_: MouseEvent| confirm_reset.set(!*confirm_reset))
    };
    let cancel_reset = {
        let confirm_reset = confirm_reset.clone();
        Callback::from(move |_: MouseEvent| confirm_reset.set(false))
    };
    let reset_keys = {
        let confirm_reset = confirm_reset.clone();
        Callback::from(move |event: KeyboardEvent| {
            if event.key() == "Escape" {
                confirm_reset.set(false);
            }
        })
    };
    // The confirmation takes the keyboard on Cancel, the safe answer.
    let cancel_button = use_node_ref();
    {
        let cancel_button = cancel_button.clone();
        use_effect_with(*confirm_reset, move |&open| {
            if open && let Some(button) = cancel_button.cast::<HtmlElement>() {
                let _ = button.focus();
            }
            || ()
        });
    }
    let on_copied = {
        let copied = copied.clone();
        Callback::from(move |next: Rc<BTreeSet<usize>>| copied.set(next))
    };

    // Quests every pasted character has done (none unless all are pasted), and those in the
    // guide shown: the skip search leaves out the one and lists the other first.
    let done = use_memo(
        ((*character).clone(), (*companions).clone()),
        |(main, others)| {
            let mut done: Option<BTreeSet<QuestId>> = None;
            for pasted in std::iter::once(main).chain(others) {
                let Character::Ready(snapshot, _) = pasted else {
                    return BTreeSet::new();
                };
                done = Some(match done {
                    None => snapshot.completed.clone(),
                    Some(done) => done.intersection(&snapshot.completed).copied().collect(),
                });
            }
            done.unwrap_or_default()
        },
    );
    let in_guide = {
        let output = output.clone();
        use_memo(output.as_ref().map(|guide| guide.number), move |_| {
            output
                .as_ref()
                .map_or_else(BTreeSet::<QuestId>::new, |guide| {
                    guide.rows.iter().filter_map(|row| row.quest).collect()
                })
        })
    };

    let status = match &*data {
        Data::Loading => html! { <span class="status">{ "Loading quest data…" }</span> },
        Data::Failed(error) => {
            let load = load.clone();
            html! {
                <span class="status error">
                    { format!("Couldn't load the quest data: {error}") }
                    <button class="retry" onclick={Callback::from(move |_: MouseEvent| load.emit(()))}>
                        { "Try again" }
                    </button>
                </span>
            }
        }
        Data::Ready(dataset) => html! {
            <span class="status ready" title="The quest data">{ &dataset.meta.version }</span>
        },
    };

    let current = (*form).clone();
    // The Dungeons goal with none ticked has nothing to plan.
    let no_dungeon = current.dungeons_goal() && current.dungeons_now.is_empty();
    let ready = matches!(*data, Data::Ready(_)) && !no_dungeon;
    let busy = *planning;

    let shown = *view;
    let tab = |to: View| {
        let view = view.clone();
        Callback::from(move |_: MouseEvent| view.set(to))
    };
    let remember = {
        let last_step = last_step.clone();
        Callback::from(move |number: usize| {
            *last_step.borrow_mut() = number;
            kept::save_step(number);
        })
    };
    let planned = output.as_ref().map_or(0, |guide| guide.number);
    if shown == View::Steps && output.is_some() {
        *steps_built.borrow_mut() = Some(planned);
    }
    // Ahead of Steps & map: the continent maps, once a guide is on its way or here.
    {
        let wanted = busy || output.is_some();
        use_effect_with((wanted, (*art).clone()), |(wanted, art)| {
            if *wanted {
                preload_art(art);
            }
            || ()
        });
    }
    // And the view itself, hidden, a moment after its guide shows.
    {
        let steps_built = steps_built.clone();
        let rebuild = use_force_update();
        use_effect_with(planned, move |&planned| {
            let timeout = (planned > 0).then(|| {
                Timeout::new(PREBUILD_MS, move || {
                    if *steps_built.borrow() != Some(planned) {
                        *steps_built.borrow_mut() = Some(planned);
                        rebuild.force_update();
                    }
                })
            });
            move || drop(timeout)
        });
    }
    let keep_steps = *steps_built.borrow() == Some(planned);
    let plan_again = on_plan.clone();
    let dataset = match &*data {
        Data::Ready(dataset) => Some(dataset.clone()),
        _ => None,
    };
    let plan_note = output
        .as_ref()
        .and_then(|guide| inputs::skip_note(&current.skip, &guide.skip));
    let plan_note = if no_dungeon {
        Some("Tick a dungeon to plan".to_owned())
    } else {
        plan_note
    };
    // The skips waiting for Plan, counted on the Plan tab, with the Plan bar's note as hover.
    let waiting = output
        .as_ref()
        .map_or(0, |guide| inputs::skip_changes(&current.skip, &guide.skip));
    let waiting_note = plan_note.clone().unwrap_or_default();

    html! {
        <main class={classes!((old.is_some() || pending_share.is_some() || share_problem.is_some()).then_some("noticed"))}
            data-plan={planned.to_string()} data-looked={looked.to_string()}>
            <header>
                <h1>{ "WoWGuideMaker" }</h1>
                <nav class="tabs" aria-label="Views">
                    <button type="button" aria-current={(shown == View::Settings).then_some("page")}
                        onclick={tab(View::Settings)}>
                        { "Plan" }
                        if waiting > 0 {
                            <span class="count waiting" title={waiting_note}>{ waiting }</span>
                        }
                    </button>
                    <button type="button" aria-current={(shown == View::Guide).then_some("page")}
                        disabled={output.is_none()} title={output.is_none().then_some("Plan first")}
                        onclick={tab(View::Guide)}>{ "Guide" }</button>
                    <button type="button" aria-current={(shown == View::Steps).then_some("page")}
                        disabled={output.is_none()} title={output.is_none().then_some("Plan first")}
                        onclick={tab(View::Steps)}>{ "Steps & map" }</button>
                </nav>
                <span class="spacer" />
                <p class="about">
                    if *newer {
                        <button type="button" class="newer"
                            title="A newer version of the page is out. Reloading gets it; your characters and guide stay."
                            onclick={Callback::from(|_: MouseEvent| {
                                let _ = gloo::utils::window().location().reload();
                            })}>
                            { "New version: reload" }
                        </button>
                    }
                    <button type="button" class="quiet open-shared" onclick={toggle_open_box}
                        aria-expanded={open_box.to_string()}
                        title="Open a guide someone shared: its link, or the text file">
                        { "Open shared" }
                    </button>
                    <button type="button" class="quiet reset" onclick={toggle_reset}
                        aria-expanded={confirm_reset.to_string()}
                        title="Your characters, settings and guide are kept in this browser until you reset">
                        { "Reset" }
                    </button>
                    <button type="button" class="quiet report" onclick={copy_report}
                        title="Something wrong? Copies a report for the developer: this page's version, your settings, the characters you pasted (with what the addon logged) and any error. Paste it in the chat.">
                        { if *report_copied { "Report copied" } else { "Copy report" } }
                    </button>
                    { status }
                    { " · " }
                    <span class="version" title="The commit this page was built from">{ BUILD }</span>
                    if *open_box {
                        <span class="open-box" role="dialog" aria-label="Open shared" onkeydown={open_box_keys}>
                            <strong>{ "Open a shared guide" }</strong>
                            <textarea ref={open_area} rows="4" value={(*open_text).clone()}
                                placeholder="Paste its link" oninput={on_open_text} />
                            if let Some(error) = &*open_error {
                                <span class="error small">{ error }</span>
                            }
                            <span class="muted">
                                { "Its characters, settings and guide take the place of yours here." }
                            </span>
                            <span class="actions">
                                <button type="button" class="open-now" onclick={open_pasted}>{ "Open" }</button>
                                <label class="button quiet file" title="The text file a link too long for a message comes in">
                                    { "Text file…" }
                                    <input type="file" accept=".txt,text/plain" onchange={on_share_file} />
                                </label>
                                <button type="button" class="quiet" onclick={close_open_box}>{ "Cancel" }</button>
                            </span>
                        </span>
                    }
                    if *confirm_reset {
                        <span class="reset-confirm" role="dialog" aria-label="Reset" onkeydown={reset_keys}>
                            <strong>{ "Start over?" }</strong>
                            <span class="muted">
                                { "Clears your characters, settings, skipped quests and guide from this browser." }
                            </span>
                            <span class="actions">
                                <button type="button" class="clear-all" onclick={reset}>{ "Clear" }</button>
                                <button type="button" class="quiet" ref={cancel_button}
                                    onclick={cancel_reset}>{ "Cancel" }</button>
                            </span>
                        </span>
                    }
                </p>
            </header>
            if let Some(opening) = &*pending_share {
                <div class="notice shared-ask" role="dialog" aria-label="Open the shared guide">
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                        stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M10 13a5 5 0 0 0 7.07 0l3-3a5 5 0 0 0-7.07-7.07l-1.5 1.5M14 11a5 5 0 0 0-7.07 0l-3 3a5 5 0 0 0 7.07 7.07l1.5-1.5" />
                    </svg>
                    <span title={opening.1.describe()}><strong>{ "Open the shared guide?" }</strong>
                        <span class="muted">{ opening.1.describe() }</span></span>
                    <span class="spacer" />
                    <button type="button" class="open-now" onclick={open_pending}
                        title="Its characters, settings and guide take the place of yours here">
                        { "Open" }
                    </button>
                    <button type="button" class="quiet keep-mine" onclick={keep_mine}>{ "Keep mine" }</button>
                </div>
            } else if let Some((problem, plannable)) = &*share_problem {
                <div class="notice share-problem" role="alert">
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                        stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="12" cy="12" r="9" />
                        <path d="M12 7v6M12 16.5v.5" />
                    </svg>
                    <span title={problem.clone()}>{ problem }</span>
                    <span class="spacer" />
                    if *plannable {
                        <button type="button" class="plan-again" onclick={plan_again.clone()} disabled={!ready || busy}
                            title="Plan it from the same characters and settings, with this version of the page">
                            { if busy { "Planning…" } else { "Plan it here" } }
                        </button>
                    }
                    <button type="button" class="quiet dismiss" onclick={dismiss_problem}>{ "Dismiss" }</button>
                </div>
            } else if let Some(old) = &*old {
                <div class="notice old-guide" role="status"
                    title={old.readable.then_some("The page has been updated since this guide was planned. The guide still works in game; planning again uses the new version.")}>
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                        stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="12" cy="12" r="9" />
                        <path d="M12 7v5l3 2" />
                    </svg>
                    if old.readable {
                        <span><strong>{ "Planned with an older version" }</strong>
                            <span class="muted">{ old.stamp.describe() }</span></span>
                    } else {
                        <span><strong>{ "Your last guide is from an older version" }</strong>
                            <span class="muted">{ "that this one can't open" }</span></span>
                    }
                    <span class="spacer" />
                    <button type="button" class="plan-again" onclick={plan_again} disabled={!ready || busy}>
                        { if busy { "Planning…" } else { "Plan again" } }
                    </button>
                </div>
            }
            <div class="form" hidden={shown != View::Settings}>
                { inputs::view_characters(&form, &character, &companions, &pasting, &target_edited) }
                <div class="pair">
                    { inputs::view_goal(&data, &form, on_target, start_level) }
                    if !current.dungeons_goal() {
                        { inputs::view_quest_settings(&form) }
                    }
                </div>
                { inputs::view_dungeons(&data, &form, choices.as_deref(), output.as_deref(), &set_skip) }
                <inputs::SkippedPanel dataset={dataset.clone()} form={current.clone()}
                    done={done.clone()} in_guide={in_guide.clone()} on_skip={set_skip.clone()} />
                { inputs::view_plan_bar(ready, busy, progress.as_ref(), plan_note, on_plan) }
            </div>
            if let Some(guide) = &*output {
                <div class="result" hidden={shown != View::Guide}>
                    <GuideTab key={guide.number} guide={guide.clone()}
                        copied={(*copied).clone()} {on_copied} />
                </div>
                // Built a moment after the guide shows (a long guide has thousands of steps),
                // or when opened first, then kept.
                if keep_steps {
                    <StepsView key={guide.number} guide={guide.clone()} dataset={dataset.clone()}
                        set_skip={set_skip.clone()}
                        skipped={current.skip.clone()}
                        art={(*art).clone()} start={*last_step.borrow()} on_step={remember}
                        active={shown == View::Steps} />
                }
            }
            <footer hidden={shown == View::Steps}>
                <p>
                    { "Open source (GPL-3.0). Quest data from QuestieDB. Flight network and transports from " }
                    <a href="https://github.com/openmap-world/openmap">{ "OpenMap" }</a>
                    { ", Copyright (c) 2026 OpenMap contributors (" }
                    <a href="OpenMap-MIT.txt">{ "MIT licence" }</a>
                    { "). Icon and map art © Blizzard Entertainment. Not affiliated with \
                       Blizzard Entertainment, Questie or OpenMap." }
                </p>
            </footer>
        </main>
    }
}
