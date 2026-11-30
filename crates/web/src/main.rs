//! The WoWGuideMaker web app: pick a character and settings, plan a route in the browser, read
//! it, and download the guide (Markdown, or a RestedXP guide addon).
//!
//! Everything runs client-side: the dataset is a static file (`dataset.cbor`, from
//! `wgm web-data`), and planning happens in a Web Worker (`web::planning`), so the page stays
//! responsive. Built with Trunk; see `README.md`.

mod inputs;
mod map;
mod result;
mod zip;

use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::storage::LocalStorage;
use gloo::storage::Storage;
use gloo::worker::Spawnable;
use gloo::worker::WorkerBridge;
use inputs::Character;
use model::Dataset;
use model::QuestId;
use planner::Progress;
use planner::dungeon::DungeonChoices;
use result::GuideTab;
use result::StepsView;
use web::planning::BUILD;
use web::planning::Cbor;
use web::planning::Form;
use web::planning::Output;
use web::planning::PAGE_DATASET;
use web::planning::PAGE_DATASET_HASH;
use web::planning::PlanWorker;
use web::planning::Request;
use web::planning::Response;
use web::planning::default_target;
use web::planning::load_dataset;
use web_sys::HtmlInputElement;
use yew::prelude::*;

/// The dataset's absolute address, next to the page.
fn dataset_address() -> String {
    let page = gloo::utils::window().location().href().unwrap_or_default();
    web_sys::Url::new_with_base("dataset.cbor", &page)
        .map(|url| url.href())
        .unwrap_or_else(|_| "dataset.cbor".to_owned())
}

/// Browser storage key for the skipped quests, kept between visits.
const SKIP_KEY: &str = "wgm.skip";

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

/// The page's tabs: the settings, the guide planned, and its steps and map.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Settings,
    Guide,
    Steps,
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

#[function_component(App)]
fn app() -> Html {
    let data = use_state(|| Data::Loading);
    let form = use_state(|| {
        let mut form = Form::new(load_skips());
        form.improve = !quick();
        form
    });
    let output = use_state(|| None::<Rc<Output>>);
    let planning = use_state(|| false);
    // The tab shown. A plan from the Plan button opens the Guide; one after skipping a quest
    // (from the steps) stays where it is.
    let view = use_state(|| View::Settings);
    let open_guide = use_mut_ref(|| false);
    // The step last picked in Steps & map, to come back to.
    let last_step = use_mut_ref(|| 1usize);
    // The plan whose Steps & map has been opened: kept in the page from then on, hidden on the
    // other tabs, so coming back is instant (the player: "There is a notable delay when you
    // swap to Steps & map"); still built only once opened.
    let steps_built = use_mut_ref(|| None::<u32>);
    // How far the worker has got with the newest request.
    let progress = use_state(|| None::<Progress>);
    let character = use_state(|| Character::None);
    // The other characters' pasted strings, one per `Form::others`.
    let companions = use_state(Vec::<Character>::new);
    // The characters whose paste box is open, by card (0: the main).
    let pasting = use_state(BTreeSet::<usize>::new);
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
                // The page's light copy: settings show without waiting for the graphs.
                data.set(match load_dataset(PAGE_DATASET, PAGE_DATASET_HASH).await {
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
        let view = view.clone();
        let open_guide = open_guide.clone();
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
                        if std::mem::take(&mut *open_guide.borrow_mut()) {
                            view.set(View::Guide);
                        }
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
        let open_guide = open_guide.clone();
        let last_step = last_step.clone();
        Callback::from(move |_: MouseEvent| {
            // A new plan opens the Guide and starts its steps from the first; a re-plan after a
            // Skip stays on the step it was at.
            *open_guide.borrow_mut() = true;
            *last_step.borrow_mut() = 1;
            run.emit((*form).clone());
        })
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

    let ready = matches!(*data, Data::Ready(_));
    let busy = *planning;
    let current = (*form).clone();

    let shown = *view;
    let tab = |to: View| {
        let view = view.clone();
        Callback::from(move |_: MouseEvent| view.set(to))
    };
    let remember = {
        let last_step = last_step.clone();
        Callback::from(move |number: usize| *last_step.borrow_mut() = number)
    };
    let planned = output.as_ref().map_or(0, |guide| guide.number);
    if shown == View::Steps && output.is_some() {
        *steps_built.borrow_mut() = Some(planned);
    }
    let keep_steps = *steps_built.borrow() == Some(planned);

    html! {
        <main
            data-plan={planned.to_string()}>
            <header>
                <h1>{ "WoWGuideMaker" }</h1>
                <nav class="tabs" aria-label="Views">
                    <button type="button" aria-current={(shown == View::Settings).then_some("page")}
                        onclick={tab(View::Settings)}>{ "Plan" }</button>
                    <button type="button" aria-current={(shown == View::Guide).then_some("page")}
                        disabled={output.is_none()} title={output.is_none().then_some("Plan first")}
                        onclick={tab(View::Guide)}>{ "Guide" }</button>
                    <button type="button" aria-current={(shown == View::Steps).then_some("page")}
                        disabled={output.is_none()} title={output.is_none().then_some("Plan first")}
                        onclick={tab(View::Steps)}>{ "Steps & map" }</button>
                </nav>
                <span class="spacer" />
                <p class="about">
                    { status }
                    { " · " }
                    <span class="version" title="The commit this page was built from">{ BUILD }</span>
                </p>
            </header>
            <div class="form" hidden={shown != View::Settings}>
                { inputs::view_characters(&form, &character, &companions, &pasting) }
                <div class="pair">
                    { inputs::view_goal(&data, &form, on_target, start_level) }
                    if current.dungeon_now.is_none() {
                        { inputs::view_quest_settings(&form) }
                    }
                </div>
                if current.dungeon_now.is_some() {
                    { inputs::view_dungeon_now_quests(&data, &current, choices.as_deref(), output.as_deref(), &pick) }
                } else {
                    { inputs::view_dungeons(&data, &form, choices.as_deref(), output.as_deref(), &pick) }
                }
                { inputs::view_skipped(&data, &current.skip, &set_skip) }
                { inputs::view_plan_bar(ready, busy, progress.as_ref(), on_plan) }
            </div>
            if let Some(guide) = &*output {
                <div class="result" hidden={shown != View::Guide}>
                    <GuideTab key={guide.number} guide={guide.clone()} />
                </div>
                // Built when first opened (a long guide has thousands of steps), then kept.
                if keep_steps {
                    <StepsView key={guide.number} guide={guide.clone()} set_skip={set_skip.clone()} {busy}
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
                    { "). Not affiliated with Blizzard Entertainment, Questie or OpenMap." }
                </p>
            </footer>
        </main>
    }
}
