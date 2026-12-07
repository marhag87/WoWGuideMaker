//! The guide on a map: every step's way there as lines (running, flying, sailing, hearthing),
//! the areas its work covered, and a marker where it ends, over the continent's map, or else
//! the world map art of the zones that have steps (when the site has them; see
//! `docs/data-sources.md`). Drawn as SVG, north up,
//! in world yards. Wheel to zoom, drag to pan.
//!
//! Two ways to look at it: following the list (a window of steps from the selected one, the
//! view gliding along as the selection moves), or the whole route at once.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use export::GuideMap;
use export::LegKind;
use export::MapStep;
use export::MarkKind;
use export::Tag;
use gloo::render::AnimationFrame;
use gloo::render::request_animation_frame;
use gloo::storage::LocalStorage;
use gloo::storage::Storage;
use model::Class;
use model::MapId;
use model::Position;
use web_sys::Element;
use yew::prelude::*;

/// How long the view takes to glide to a new window of steps.
const GLIDE_MS: f64 = 350.0;

/// The smallest area a window of steps is shown at, in yards: steps all at one quest giver
/// still show their surroundings.
const MIN_SPAN: f32 = 1200.0;

/// Room around a window of steps, as a share of its size: enough to see where it leads.
const WINDOW_MARGIN: f32 = 0.15;

/// How much of the world the map shows across (its width) when following the list, in yards,
/// until the player zooms: about a zone (Mulgore is 6,150 yards across), the player's "I want
/// it to look something like this", with Mulgore filling the map.
const FOLLOW_SPAN: f32 = 5500.0;

/// Where the browser keeps the zoom following the list keeps, so it stays from step to step,
/// continent to continent, plan to plan (the player: "The zoom level resets when you change
/// continent, make it stay"). Yards across, whatever the map's shape: it was the view's box
/// once, a square, and when Steps & map took the whole window the map became much wider than
/// tall and showed far more than a zone across (the player: "The default zoom level
/// regressed").
const FOLLOW_KEY: &str = "wowguidemaker.map-across";

/// The yards across following the list keeps: the player's last, else [`FOLLOW_SPAN`].
fn follow_across() -> f32 {
    LocalStorage::get::<f32>(FOLLOW_KEY)
        .ok()
        .filter(|across| across.is_finite() && *across >= 100.0)
        .unwrap_or(FOLLOW_SPAN)
}

fn keep_follow_across(across: f32) {
    let _ = LocalStorage::set(FOLLOW_KEY, across);
}

/// The map's height over its width; 1 until it is on the page.
fn aspect(svg: &NodeRef) -> f32 {
    svg.cast::<Element>()
        .map(|element| element.get_bounding_client_rect())
        .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)
        .map_or(1.0, |rect| (rect.height() / rect.width()) as f32)
}

/// The view following the list shows around `step`: `across` yards wide, and as tall as the
/// map's shape makes it.
fn follow_view(step: &MapStep, across: f32, svg: &NodeRef) -> View {
    centered_on(step, across, across * aspect(svg))
}

/// North up: WoW's world `x` points north and `y` west, so the screen is (−y, −x).
fn project(position: &Position) -> (f32, f32) {
    (-position.y, -position.x)
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl View {
    /// The box exactly around `points`; `None` when there are none.
    fn bounds(points: impl Iterator<Item = (f32, f32)>) -> Option<Self> {
        let (mut left, mut top, mut right, mut bottom) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for (x, y) in points {
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        left.is_finite().then_some(Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// The box around `points`, with some room around the edges, and at least `min_span`
    /// across.
    fn around(points: impl Iterator<Item = (f32, f32)>, min_span: f32, margin: f32) -> Self {
        let Some(inner) = Self::bounds(points) else {
            return Self {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 1000.0,
            };
        };
        let margin = (inner.width.max(inner.height) * margin).max(60.0);
        let width = (inner.width + 2.0 * margin).max(min_span);
        let height = (inner.height + 2.0 * margin).max(min_span);
        Self {
            x: inner.x + inner.width / 2.0 - width / 2.0,
            y: inner.y + inner.height / 2.0 - height / 2.0,
            width,
            height,
        }
    }

    /// Zoom by `factor` (below 1 zooms in) around a point.
    fn zoom(self, factor: f32, around: (f32, f32)) -> Self {
        let factor = factor.clamp(0.2, 5.0);
        Self {
            x: around.0 - (around.0 - self.x) * factor,
            y: around.1 - (around.1 - self.y) * factor,
            width: self.width * factor,
            height: self.height * factor,
        }
    }

    /// Part way (`t` from 0 to 1) from this view to another.
    fn towards(&self, to: &Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            x: mix(self.x, to.x),
            y: mix(self.y, to.y),
            width: mix(self.width, to.width),
            height: mix(self.height, to.height),
        }
    }

    /// The yards across the map shows of this view, drawn "meet": a box of another shape than
    /// the map's has more around it one way.
    fn across(&self, svg: &NodeRef) -> f32 {
        self.width.max(self.height / aspect(svg))
    }

    fn overlaps(&self, other: &Self) -> bool {
        other.x < self.x + self.width
            && other.x + other.width > self.x
            && other.y < self.y + self.height
            && other.y + other.height > self.y
    }

    /// User units per screen pixel for an element of this size, as `preserveAspectRatio`'s
    /// default ("meet") draws it, and the offset of the drawing inside the element.
    fn scale(&self, rect: &web_sys::DomRect) -> (f32, f32, f32) {
        let scale = (self.width / rect.width() as f32).max(self.height / rect.height() as f32);
        let left = (rect.width() as f32 - self.width / scale) / 2.0;
        let top = (rect.height() as f32 - self.height / scale) / 2.0;
        (scale, left, top)
    }

    /// The map point under the mouse.
    fn point(&self, element: &Element, event: &MouseEvent) -> (f32, f32) {
        let rect = element.get_bounding_client_rect();
        let (scale, left, top) = self.scale(&rect);
        (
            self.x + (event.client_x() as f32 - rect.left() as f32 - left) * scale,
            self.y + (event.client_y() as f32 - rect.top() as f32 - top) * scale,
        )
    }
}

#[derive(Properties, PartialEq)]
pub struct MapProps {
    pub map: Rc<GuideMap>,
    /// The step selected (scrolled to or clicked), and the one under the mouse in the list.
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
    /// The steps to show, first and last (inclusive); `None` shows all of them.
    pub window: Option<(usize, usize)>,
    /// The steps to show at all (one character's of a group); `None`: every step.
    #[prop_or_default]
    pub only: Option<Rc<BTreeSet<usize>>>,
    /// A step clicked on the map.
    pub on_select: Callback<usize>,
    /// The map art in `maps/`: zone maps and continent maps.
    pub art: Rc<web::planning::Art>,
    /// More buttons for the toolbar (the page's Show all steps).
    #[prop_or_default]
    pub children: Html,
}

/// The continents (map ids) the route touches, in order.
fn maps_of(map: &GuideMap) -> Vec<MapId> {
    let mut maps = vec![map.start.map];
    for step in &map.steps {
        for position in step
            .path
            .iter()
            .flat_map(|leg| [leg.from, leg.to])
            .chain(std::iter::once(step.at))
        {
            if !maps.contains(&position.map) {
                maps.push(position.map);
            }
        }
    }
    maps
}

/// The continents by name; other maps (Forever's new lands, instances) by the first zone the
/// route reaches on them.
fn map_name(guide: &GuideMap, map: MapId) -> String {
    match map.0 {
        0 => "Eastern Kingdoms".to_owned(),
        1 => "Kalimdor".to_owned(),
        other => guide
            .zones
            .iter()
            .find(|zone| zone.corners[0].map == map)
            .map_or_else(|| format!("Map {other}"), |zone| zone.name.clone()),
    }
}

/// Whether a step is in the window (all of them without one).
fn in_window(window: Option<(usize, usize)>, number: usize) -> bool {
    window.is_none_or(|(first, last)| (first..=last).contains(&number))
}

/// Whether a step is drawn: in the window, and among the steps shown at all.
fn shows(only: Option<&BTreeSet<usize>>, window: Option<(usize, usize)>, number: usize) -> bool {
    in_window(window, number) && only.is_none_or(|only| only.contains(&number))
}

/// The view fitting the steps in the window (all without one) on one map.
fn fit(
    map: &GuideMap,
    shown: MapId,
    window: Option<(usize, usize)>,
    only: Option<&BTreeSet<usize>>,
) -> View {
    let on = |position: &Position| position.map == shown;
    let start = window
        .is_none_or(|(first, _)| first <= 1)
        .then_some(map.start);
    let steps = map
        .steps
        .iter()
        .filter(|step| shows(only, window, step.number));
    // Areas count with their radius, so their circles fit too.
    let areas = |step: &MapStep| {
        step.areas
            .iter()
            .filter(|area| on(&area.center))
            .flat_map(|area| {
                let (x, y) = project(&area.center);
                let r = area.radius;
                [(x - r, y - r), (x + r, y + r)]
            })
            .collect::<Vec<_>>()
    };
    View::around(
        start
            .into_iter()
            .chain(steps.clone().flat_map(|step| {
                step.path
                    .iter()
                    .flat_map(|leg| [leg.from, leg.to])
                    .chain(std::iter::once(step.at))
            }))
            .filter(on)
            .map(|position| project(&position))
            .chain(steps.flat_map(areas)),
        if window.is_some() { MIN_SPAN } else { 0.0 },
        if window.is_some() {
            WINDOW_MARGIN
        } else {
            0.06
        },
    )
}

/// The view with `step` in the middle, `width` × `height` yards.
fn centered_on(step: &MapStep, width: f32, height: f32) -> View {
    let (x, y) = project(&step.at);
    View {
        x: x - width / 2.0,
        y: y - height / 2.0,
        width,
        height,
    }
}

/// The view with `step` in the middle that also shows the steps in the window around it.
fn fit_around(
    map: &GuideMap,
    step: &MapStep,
    window: (usize, usize),
    only: Option<&BTreeSet<usize>>,
) -> View {
    let shown = step.at.map;
    let (cx, cy) = project(&step.at);
    let bounds = fit(map, shown, Some(window), only);
    // As far from the middle as the farthest edge of the fitted box, both ways.
    let half_width = (bounds.x - cx)
        .abs()
        .max((bounds.x + bounds.width - cx).abs());
    let half_height = (bounds.y - cy)
        .abs()
        .max((bounds.y + bounds.height - cy).abs());
    centered_on(step, 2.0 * half_width, 2.0 * half_height)
}

/// The map a step is on.
fn map_of(map: &GuideMap, number: usize) -> Option<MapId> {
    map.steps
        .get(number.wrapping_sub(1))
        .map(|step| step.at.map)
}

type Glide = Rc<RefCell<Option<AnimationFrame>>>;

/// Move the view smoothly to `to`, a frame at a time. A new glide, or dropping the handle,
/// stops the old one.
fn glide(view: UseStateHandle<View>, frame: Glide, from: View, to: View, started: Option<f64>) {
    let next = frame.clone();
    let handle = request_animation_frame(move |now| {
        let started = started.unwrap_or(now);
        let t = ((now - started) / GLIDE_MS).clamp(0.0, 1.0) as f32;
        // Ease out: quick at first, settling gently.
        let eased = 1.0 - (1.0 - t).powi(3);
        view.set(from.towards(&to, eased));
        if t < 1.0 {
            glide(view, next, from, to, Some(started));
        }
    });
    *frame.borrow_mut() = Some(handle);
}

#[derive(Properties)]
struct StepOnMapProps {
    map: Rc<GuideMap>,
    number: usize,
    /// The map shown: only what is on it is drawn.
    shown: MapId,
    focused: bool,
    /// Its opacity in percent: following the list, the steps ahead fade.
    fade: u8,
    /// Following the list: a number beside each marker.
    numbers: bool,
    /// User units per screen pixel, for the current step's ring and callout and the numbers;
    /// `None` for the others, whose markers take their size from the map's `--unit` (CSS), so
    /// that zooming doesn't redraw them all.
    unit: Option<f32>,
    on_select: Callback<usize>,
}

// The map by pointer: comparing a 1-60 guide's steps for every one of them would be slow.
impl PartialEq for StepOnMapProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.map, &other.map)
            && self.number == other.number
            && self.shown == other.shown
            && self.focused == other.focused
            && self.fade == other.fade
            && self.numbers == other.numbers
            && self.unit == other.unit
            && self.on_select == other.on_select
    }
}

/// One step on the map: the way to it, the areas it works and its marker. A component, so that
/// panning, hovering or picking a step redraws only the steps it changes: showing all of a
/// 1-60 guide, redrawing its 2,000 steps on every move made the page crawl (the player:
/// "Pressing 'Show all steps' on a large guide slowdowns the browser to near unusability").
#[function_component(StepOnMap)]
fn step_on_map(props: &StepOnMapProps) -> Html {
    let Some(step) = props.map.steps.get(props.number.wrapping_sub(1)) else {
        return html! {};
    };
    let number = step.number;
    let focused = props.focused;
    let on = |position: &Position| position.map == props.shown;
    let select = {
        let on_select = props.on_select.clone();
        Callback::from(move |event: MouseEvent| {
            event.stop_propagation();
            on_select.emit(number);
        })
    };
    let title = html! { <title>{ format!("{number}. {}", step.label) }</title> };
    // The way as a line per stretch of one kind (running, flying, ...), not one per leg: a way
    // over the terrain has dozens of legs.
    let mut stretches: Vec<(LegKind, Vec<(f32, f32)>)> = Vec::new();
    for leg in step.path.iter().filter(|leg| on(&leg.from) && on(&leg.to)) {
        let (from, to) = (project(&leg.from), project(&leg.to));
        match stretches.last_mut() {
            Some((kind, points)) if *kind == leg.kind && points.last() == Some(&from) => {
                points.push(to);
            }
            _ => stretches.push((leg.kind, vec![from, to])),
        }
    }
    let legs = stretches.into_iter().map(|(kind, points)| {
        let kind = match kind {
            LegKind::Run => "run",
            LegKind::Fly => "fly",
            LegKind::Sail => "sail",
            LegKind::Hearth => "hearth",
        };
        let points: Vec<String> = points
            .iter()
            .map(|(x, y)| format!("{x:.1},{y:.1}"))
            .collect();
        html! { <polyline class={classes!("leg", kind)} points={points.join(" ")} /> }
    });
    let areas = step
        .areas
        .iter()
        .filter(|area| on(&area.center))
        .map(|area| {
            let (cx, cy) = project(&area.center);
            html! {
                <circle class="area" cx={cx.to_string()} cy={cy.to_string()}
                    r={area.radius.to_string()} />
            }
        });
    let marker = on(&step.at).then(|| {
        let (cx, cy) = project(&step.at);
        let kind = match step.kind {
            MarkKind::Accept => "accept",
            MarkKind::Complete => "complete",
            MarkKind::TurnIn => "turnin",
            MarkKind::Service => "service",
            MarkKind::Other => "other",
        };
        // A dungeon quest's mark is a diamond; a class quest's has a ring in the class's colour
        // round it (one per class), as the tags in the list show them.
        let dungeon = step.tags.iter().any(|tag| matches!(tag, Tag::Dungeon(_)));
        let rings = step.tags.iter().filter_map(|tag| match tag {
            Tag::Class(class) => Some(*class),
            Tag::Dungeon(_) => None,
        });
        // Their sizes come from CSS (`r`, and the diamond's scale, by the map's `--unit`).
        html! {
            <>
                if let (true, Some(unit)) = (focused, props.unit) {
                    // A ring that pulses round the current step, so the eye finds it.
                    <circle class="pulse" cx={cx.to_string()} cy={cy.to_string()}
                        r={(unit * 16.0).to_string()} />
                }
                { for rings.enumerate().map(|(index, class)| html! {
                    <circle class="class-ring" cx={cx.to_string()} cy={cy.to_string()}
                        style={format!("--class: {}; --ring: {index}", class_colour(class))} />
                }) }
                if dungeon {
                    <g transform={format!("translate({cx} {cy})")}>
                        <path class={classes!("mark", kind, "dungeon")} d="M0 -6L6 0L0 6L-6 0Z" />
                    </g>
                } else {
                    <circle class={classes!("mark", kind)} cx={cx.to_string()} cy={cy.to_string()} />
                }
                if let Some(unit) = props.unit {
                    if focused {
                        <text class="callout" x={(cx + unit * 13.0).to_string()}
                            y={(cy + unit * 5.0).to_string()} font-size={(unit * 15.0).to_string()}>
                            <tspan class="callout-number">{ number }</tspan>
                            { format!("  {}", short(&step.label)) }
                        </text>
                    } else if props.numbers {
                        <text class="number quiet"
                            x={(cx + unit * 8.0).to_string()} y={(cy - unit * 8.0).to_string()}
                            font-size={(unit * 12.0).to_string()}>
                            { number }
                        </text>
                    }
                }
            </>
        }
    });
    html! {
        <g class={classes!("step", focused.then_some("focus"))} data-step={number.to_string()}
            data-zone={step.zone.map(|zone| zone.0.to_string()).unwrap_or_default()}
            style={format!("opacity: {:.2}", f32::from(props.fade) / 100.0)} onclick={select}>
            { title }
            { for areas }
            { for legs }
            { marker.unwrap_or_default() }
        </g>
    }
}

#[function_component(GuideMapView)]
pub fn guide_map_view(props: &MapProps) -> Html {
    let maps = maps_of(&props.map);
    let first_map = props
        .selected
        .and_then(|number| map_of(&props.map, number))
        .unwrap_or(maps[0]);
    let shown = use_state(|| first_map);
    let view = use_state(|| {
        match (
            props.window,
            props
                .selected
                .and_then(|number| props.map.steps.get(number.wrapping_sub(1))),
        ) {
            // Square until the map is on the page and its shape known: then the view is set
            // again, at once (see below).
            (Some(_), Some(step)) => centered_on(step, follow_across(), follow_across()),
            _ => fit(&props.map, first_map, props.window, props.only.as_deref()),
        }
    });
    let frame: Glide = use_mut_ref(|| None);
    // The yards across following the list keeps: changed only by zooming or Fit while
    // following, never by a glide under way, nor by moving to another continent.
    let follow_size = use_mut_ref(follow_across);
    let drag = use_mut_ref(|| None::<(f32, f32)>);
    let svg = use_node_ref();
    // Whether the view has been set for the map on the page: the first time, it is set at once.
    let placed = use_mut_ref(|| false);

    // Following the list: keep the current step in the middle, at the zoom the map has (a
    // set one when following starts). Showing all steps: fit the whole route.
    {
        let shown = shown.clone();
        let view = view.clone();
        let frame = frame.clone();
        let map = props.map.clone();
        let selected = props.selected;
        let follow_size = follow_size.clone();
        let svg = svg.clone();
        let placed = placed.clone();
        use_effect_with((props.window, props.only.clone()), move |(window, only)| {
            let only = only.as_deref();
            let step = selected.and_then(|number| map.steps.get(number.wrapping_sub(1)));
            let target_map = step.map_or(*shown, |step| step.at.map);
            let target = match (window, step) {
                (Some(_), Some(step)) => follow_view(step, *follow_size.borrow(), &svg),
                _ => fit(&map, target_map, *window, only),
            };
            let first = !std::mem::replace(&mut *placed.borrow_mut(), true);
            if target_map != *shown || first {
                shown.set(target_map);
                *frame.borrow_mut() = None;
                view.set(target);
            } else if target != *view {
                let from = *view;
                glide(view, frame, from, target, None);
            }
            || ()
        });
    }
    // Showing all steps: a step selected on another map switches to it.
    {
        let shown = shown.clone();
        let view = view.clone();
        let map = props.map.clone();
        let all = props.window.is_none();
        let only = props.only.clone();
        use_effect_with(props.selected, move |selected| {
            if all
                && let Some(selected_map) = selected.and_then(|number| map_of(&map, number))
                && selected_map != *shown
            {
                shown.set(selected_map);
                view.set(fit(&map, selected_map, None, only.as_deref()));
            }
            || ()
        });
    }

    let current = *view;
    // Sizes that stay the same on screen whatever the zoom.
    let unit = current.width.max(current.height) / 600.0;
    let shown_map = *shown;
    let on = |position: &Position| position.map == shown_map;
    let focus = props.hovered.or(props.selected);

    // Zooming while following the list sets the zoom it keeps; zooming the whole route
    // doesn't. Ctrl + wheel zooms (a trackpad's pinch too, which comes as one): the wheel alone
    // is the steps view's, moving from step to step (the player: "make scroll always step. Use
    // Ctrl + Scroll to zoom the map").
    let following = props.window.is_some();
    let on_wheel = {
        let view = view.clone();
        let svg = svg.clone();
        let frame = frame.clone();
        let follow_size = follow_size.clone();
        Callback::from(move |event: WheelEvent| {
            if !event.ctrl_key() {
                return;
            }
            // Not the browser's zoom of the whole page.
            event.prevent_default();
            *frame.borrow_mut() = None;
            let Some(element) = svg.cast::<Element>() else {
                return;
            };
            let around = view.point(&element, &event);
            let factor = if event.delta_y() > 0.0 { 1.25 } else { 0.8 };
            let zoomed = view.zoom(factor, around);
            if following {
                let across = zoomed.across(&svg);
                *follow_size.borrow_mut() = across;
                keep_follow_across(across);
            }
            view.set(zoomed);
        })
    };
    let on_down = {
        let view = view.clone();
        let svg = svg.clone();
        let drag = drag.clone();
        let frame = frame.clone();
        Callback::from(move |event: MouseEvent| {
            *frame.borrow_mut() = None;
            if let Some(element) = svg.cast::<Element>() {
                *drag.borrow_mut() = Some(view.point(&element, &event));
            }
        })
    };
    let on_move = {
        let view = view.clone();
        let svg = svg.clone();
        let drag = drag.clone();
        Callback::from(move |event: MouseEvent| {
            let Some(start) = *drag.borrow() else {
                return;
            };
            if event.buttons() == 0 {
                *drag.borrow_mut() = None;
                return;
            }
            let Some(element) = svg.cast::<Element>() else {
                return;
            };
            let now = view.point(&element, &event);
            view.set(View {
                x: view.x - (now.0 - start.0),
                y: view.y - (now.1 - start.1),
                ..*view
            });
        })
    };
    let on_up = {
        let drag = drag.clone();
        Callback::from(move |_: MouseEvent| *drag.borrow_mut() = None)
    };
    let zoom_button = |factor: f32| {
        let view = view.clone();
        let frame = frame.clone();
        let follow_size = follow_size.clone();
        let svg = svg.clone();
        Callback::from(move |_: MouseEvent| {
            *frame.borrow_mut() = None;
            let center = (view.x + view.width / 2.0, view.y + view.height / 2.0);
            let zoomed = view.zoom(factor, center);
            if following {
                let across = zoomed.across(&svg);
                *follow_size.borrow_mut() = across;
                keep_follow_across(across);
            }
            view.set(zoomed);
        })
    };
    let on_fit = {
        let view = view.clone();
        let frame = frame.clone();
        let map = props.map.clone();
        let window = props.window;
        let selected = props.selected;
        let follow_size = follow_size.clone();
        let only = props.only.clone();
        let svg = svg.clone();
        Callback::from(move |_: MouseEvent| {
            // Following the list: the current step in the middle, the steps ahead in view.
            let step = selected.and_then(|number| map.steps.get(number.wrapping_sub(1)));
            let only = only.as_deref();
            let target = match (window, step) {
                (Some(window), Some(step)) => fit_around(&map, step, window, only),
                _ => fit(&map, shown_map, window, only),
            };
            if window.is_some() {
                let across = target.across(&svg);
                *follow_size.borrow_mut() = across;
                keep_follow_across(across);
            }
            glide(view.clone(), frame.clone(), *view, target, None);
        })
    };

    // A continent's map merged by hand lies under everything on its continent, instead of the
    // zones' own art.
    let continent = props
        .art
        .continents
        .iter()
        .find(|art| art.map == shown_map.0)
        .and_then(|art| {
            let fourth = [
                art.right[0] + art.down[0] - art.origin[0],
                art.right[1] + art.down[1] - art.origin[1],
            ];
            // North up, as `project`: the screen is (−y, −x).
            let corners = [art.origin, art.right, art.down, fourth].map(|[x, y]| (-y, -x));
            Some((art, View::bounds(corners.into_iter())?))
        });
    let zone_art =
        |zone: &export::MapZone| continent.is_none() && props.art.zones.contains(&zone.id.0);
    // Zone art in view, for the zones that have steps. Each zone's art paints its
    // surroundings too, so what is on top matters: the current step's zone over everything,
    // then the zones of the other steps shown, then the rest; within each, the largest first,
    // so cities draw over the zones around them.
    let mut art: Vec<(&export::MapZone, View)> = props
        .map
        .zones
        .iter()
        .filter(|zone| zone.has_steps && on(&zone.corners[0]) && zone_art(zone))
        .filter_map(|zone| Some((zone, View::bounds(zone.corners.iter().map(project))?)))
        .filter(|(_, bounds)| current.overlaps(bounds))
        .collect();
    let area = |bounds: &View| bounds.width * bounds.height;
    let current_zone = focus
        .or(props.selected)
        .and_then(|number| props.map.steps.get(number.wrapping_sub(1)))
        .and_then(|step| step.zone);
    let only = props.only.as_deref();
    let zones_shown: BTreeSet<u32> = props
        .map
        .steps
        .iter()
        .filter(|step| shows(only, props.window, step.number))
        .filter_map(|step| step.zone.map(|zone| zone.0))
        .collect();
    let layer = |zone: &export::MapZone| {
        if Some(zone.id) == current_zone {
            2
        } else if zones_shown.contains(&zone.id.0) {
            1
        } else {
            0
        }
    };
    art.sort_by(|a, b| {
        layer(a.0)
            .cmp(&layer(b.0))
            .then(area(&b.1).total_cmp(&area(&a.1)))
            .then(a.0.id.cmp(&b.0.id))
    });
    let has_continent = continent.is_some();
    let with_art = has_continent || !art.is_empty();
    // The legend's keys for the tags' marks: a class quest's ring in the first class's colour.
    let tags = || props.map.steps.iter().flat_map(|step| &step.tags);
    let dungeon_quests = tags().any(|tag| matches!(tag, Tag::Dungeon(_)));
    let class_quests = tags().find_map(|tag| match tag {
        Tag::Class(class) => Some(*class),
        Tag::Dungeon(_) => None,
    });
    let continent = continent.map(|(art, bounds)| {
        html! {
            <image class="continent-art" data-map={art.map.to_string()}
                href={web::planning::map_art(&art.file)}
                x={bounds.x.to_string()} y={bounds.y.to_string()}
                width={bounds.width.to_string()} height={bounds.height.to_string()}
                preserveAspectRatio="none" />
        }
    });
    let art = art.into_iter().map(|(zone, bounds)| {
        html! {
            <image class="zone-art" data-zone={zone.id.0.to_string()}
                href={web::planning::map_art(&format!("{}.jpg", zone.id.0))}
                x={bounds.x.to_string()}
                y={bounds.y.to_string()} width={bounds.width.to_string()}
                height={bounds.height.to_string()} preserveAspectRatio="none" />
        }
    });

    let zones = props
        .map
        .zones
        .iter()
        // Zones with art show their shape and name already: an outline would cut across it.
        .filter(|zone| {
            zone.has_steps
                && on(&zone.corners[0])
                && !has_continent
                && !props.art.zones.contains(&zone.id.0)
        })
        .map(|zone| {
            let points: Vec<String> = zone
                .corners
                .iter()
                .map(|corner| {
                    let (x, y) = project(corner);
                    format!("{x:.0},{y:.0}")
                })
                .collect();
            let (cx, cy) = zone
                .corners
                .iter()
                .map(project)
                .fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x / 4.0, sy + y / 4.0));
            html! {
                <g class="zone" data-zone={zone.id.0.to_string()}>
                    <polygon points={points.join(" ")} />
                    <text x={cx.to_string()} y={cy.to_string()} font-size={(unit * 14.0).to_string()}>
                        { &zone.name }
                    </text>
                </g>
            }
        });

    // A component per step, so that panning, hovering or picking a step redraws only the
    // steps it changes (see `StepOnMap`).
    let numbers = props.window.is_some();
    let draw_step = |step: &MapStep| {
        let number = step.number;
        let focused = focus == Some(number);
        // Following the list, the current step stands out and the ones ahead fade.
        let fade = if focused {
            1.0
        } else {
            props.window.map_or(1.0, |(first, last)| {
                let ahead = number.saturating_sub(first) as f32;
                0.75 - 0.4 * ahead / (last.saturating_sub(first)).max(1) as f32
            })
        };
        html! {
            <StepOnMap key={number} map={props.map.clone()} {number} shown={shown_map} {focused}
                fade={(fade * 100.0).round() as u8} {numbers}
                unit={(focused || numbers).then_some(unit)} on_select={props.on_select.clone()} />
        }
    };
    // Earlier steps under later ones, and the focused step on top of everything.
    let shown_steps: Vec<&MapStep> = props
        .map
        .steps
        .iter()
        .filter(|step| shows(only, props.window, step.number))
        .collect();
    let others = shown_steps
        .iter()
        .rev()
        .filter(|step| focus != Some(step.number))
        .map(|step| draw_step(step));
    let focused = shown_steps
        .iter()
        .filter(|step| focus == Some(step.number))
        .map(|step| draw_step(step));
    let start = (on(&props.map.start) && in_window(props.window, 1)).then(|| {
        let (x, y) = project(&props.map.start);
        html! {
            <rect class="start" x={(x - unit * 5.0).to_string()} y={(y - unit * 5.0).to_string()}
                width={(unit * 10.0).to_string()} height={(unit * 10.0).to_string()}>
                <title>{ "Start" }</title>
            </rect>
        }
    });

    html! {
        <div class={classes!("map", with_art.then_some("with-art"))}>
            { now_bar(props) }
            <div class="map-tools">
                { for maps.iter().map(|&map| {
                    let shown = shown.clone();
                    let view = view.clone();
                    let frame = frame.clone();
                    let guide = props.map.clone();
                    let window = props.window;
                    let only = props.only.clone();
                    let follow_size = follow_size.clone();
                    let svg = svg.clone();
                    html! {
                        <button class={classes!("tab", (map == shown_map).then_some("active"))}
                            onclick={Callback::from(move |_: MouseEvent| {
                                *frame.borrow_mut() = None;
                                shown.set(map);
                                // Following the list: the first step ahead on that map, at
                                // the zoom following keeps; else all of the steps there.
                                let ahead = window.and_then(|window| {
                                    guide.steps.iter().find(|step| {
                                        step.at.map == map
                                            && shows(only.as_deref(), Some(window), step.number)
                                    })
                                });
                                view.set(match ahead {
                                    Some(step) => follow_view(step, *follow_size.borrow(), &svg),
                                    None => fit(&guide, map, window, only.as_deref()),
                                });
                            })}>
                            { map_name(&props.map, map) }
                        </button>
                    }
                }) }
                { props.children.clone() }
                <span class="spacer" />
                <button class="zoom" title="Zoom in (or Ctrl + scroll)" onclick={zoom_button(0.66)}>{ "+" }</button>
                <button class="zoom" title="Zoom out (or Ctrl + scroll)" onclick={zoom_button(1.5)}>{ "−" }</button>
                <button class="zoom" title="Fit the steps shown" onclick={on_fit}>{ "Fit" }</button>
            </div>
            <svg ref={svg} viewBox={format!("{} {} {} {}", current.x, current.y, current.width, current.height)}
                style={format!("--unit: {unit}")} onwheel={on_wheel} onmousedown={on_down} onmousemove={on_move} onmouseup={on_up}
                role="img" aria-label="Map of the guide's route">
                { continent.unwrap_or_default() }
                { for art }
                { for zones }
                { for others }
                { start.unwrap_or_default() }
                { for focused }
            </svg>
            <p class="legend">
                <span class="key run" />{ "run" }
                <span class="key fly" />{ "fly" }
                <span class="key sail" />{ "boat" }
                <span class="key hearth" />{ "hearth" }
                <span class="dot area" />{ "area worked" }
                <span class="dot accept" />{ "accept" }
                <span class="dot complete" />{ "do" }
                <span class="dot turnin" />{ "turn in" }
                <span class="dot service" />{ "trainer, inn" }
                // The tags' marks, when the route has them.
                if dungeon_quests {
                    <span class="key-diamond" />{ "dungeon quest" }
                }
                if let Some(class) = class_quests {
                    <span class="key-ring" style={format!("--class: {}", class_colour(class))} />
                    { "class quest" }
                }
                if with_art {
                    <span class="credit">{ "Map art © Blizzard Entertainment" }</span>
                }
            </p>
        </div>
    }
}

/// A step's label cut down for the map: the first part, before its objectives.
fn short(label: &str) -> String {
    let first = label.split(':').next().unwrap_or(label);
    if first.chars().count() > 48 {
        format!("{}…", first.chars().take(47).collect::<String>())
    } else {
        first.to_owned()
    }
}

/// The current step above the map, with buttons to the one before and after.
fn now_bar(props: &MapProps) -> Html {
    let Some(step) = props
        .selected
        .and_then(|number| props.map.steps.get(number.wrapping_sub(1)))
    else {
        return html! {};
    };
    let number = step.number;
    // The steps before and after, among those shown at all.
    let shown = |number: &usize| props.only.as_ref().is_none_or(|only| only.contains(number));
    let before = (1..number).rev().find(shown);
    let after = (number + 1..=props.map.steps.len()).find(shown);
    let go = |to: Option<usize>| {
        let on_select = props.on_select.clone();
        Callback::from(move |_: MouseEvent| {
            if let Some(to) = to {
                on_select.emit(to);
            }
        })
    };
    html! {
        <div class="now" data-step={number.to_string()}>
            <button class="step-back" title="The step before" disabled={before.is_none()}
                onclick={go(before)}>{ "◀" }</button>
            <span class="now-number">{ number }</span>
            <span class="now-label">{ &step.label }{ tag_pills(&step.tags) }</span>
            <button class="step-next" title="The next step" disabled={after.is_none()}
                onclick={go(after)}>{ "▶" }</button>
        </div>
    }
}

/// A class's colour, as the game writes class names.
pub(crate) fn class_colour(class: Class) -> &'static str {
    match class {
        Class::Warrior => "#c69b6d",
        Class::Paladin => "#f48cba",
        Class::Hunter => "#aad372",
        Class::Rogue => "#fff468",
        Class::Priest => "#ffffff",
        Class::Shaman => "#0070dd",
        Class::Mage => "#3fc7eb",
        Class::Warlock => "#8788ee",
        Class::Druid => "#ff7c0a",
    }
}

/// A step's tags as pills (the player: "Tags on the steps & map for dungeon and class
/// quests"): the dungeon's name with a diamond, as its mark on the map; the class's name with a
/// ring in its colour, as round its mark.
pub(crate) fn tag_pills(tags: &[Tag]) -> Html {
    html! {
        { for tags.iter().map(|tag| match tag {
            Tag::Dungeon(name) => html! {
                <span class="tag dungeon" title={format!("For the dungeon {name}")}>
                    <svg class="tag-diamond" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                        <path d="M5 0.5L9.5 5L5 9.5L0.5 5Z" />
                    </svg>
                    { name }
                </span>
            },
            Tag::Class(class) => html! {
                <span class="tag class" style={format!("--class: {}", class_colour(*class))}
                    title="A class quest: only some classes can take it">
                    <span class="tag-ring" />
                    { class.name() }
                </span>
            },
        }) }
    }
}
