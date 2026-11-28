//! The guide on a map: every step's way there as lines (running, flying, sailing, hearthing),
//! the areas its work covered, and a marker where it ends, over the world map art of the zones
//! that have steps (when the site has it; see `docs/data-sources.md`). Drawn as SVG, north up,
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
use gloo::render::AnimationFrame;
use gloo::render::request_animation_frame;
use model::MapId;
use model::Position;
use wasm_bindgen::JsCast;
use web_sys::Element;
use yew::prelude::*;

/// How long the view takes to glide to a new window of steps.
const GLIDE_MS: f64 = 350.0;

/// The smallest area a window of steps is shown at, in yards: steps all at one quest giver
/// still show their surroundings.
const MIN_SPAN: f32 = 1200.0;

/// Room around a window of steps, as a share of its size: enough to see where it leads.
const WINDOW_MARGIN: f32 = 0.15;

/// How much of the world the map shows across when it starts following the list, in yards.
/// Zooming changes it; following then keeps it.
const FOLLOW_SPAN: f32 = 1800.0;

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
    /// A step clicked on the map.
    pub on_select: Callback<usize>,
    /// Zone maps that have art in `maps/`, by UiMap id.
    pub art: Rc<BTreeSet<u32>>,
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

/// The view fitting the steps in the window (all without one) on one map.
fn fit(map: &GuideMap, shown: MapId, window: Option<(usize, usize)>) -> View {
    let on = |position: &Position| position.map == shown;
    let start = window
        .is_none_or(|(first, _)| first <= 1)
        .then_some(map.start);
    let steps = map
        .steps
        .iter()
        .filter(|step| in_window(window, step.number));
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
fn fit_around(map: &GuideMap, step: &MapStep, window: (usize, usize)) -> View {
    let shown = step.at.map;
    let (cx, cy) = project(&step.at);
    let bounds = fit(map, shown, Some(window));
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
            (Some(_), Some(step)) => centered_on(step, FOLLOW_SPAN, FOLLOW_SPAN),
            _ => fit(&props.map, first_map, props.window),
        }
    });
    let frame: Glide = use_mut_ref(|| None);
    // The zoom following the list keeps, in yards across: set when following starts, changed
    // only by zooming or Fit, never by a glide under way.
    let follow_size = use_mut_ref(|| (FOLLOW_SPAN, FOLLOW_SPAN));
    let drag = use_mut_ref(|| None::<(f32, f32)>);
    let svg = use_node_ref();

    // Following the list: keep the current step in the middle, at the zoom the map has (a
    // set one when following starts). Showing all steps: fit the whole route.
    {
        let shown = shown.clone();
        let view = view.clone();
        let frame = frame.clone();
        let map = props.map.clone();
        let selected = props.selected;
        let was_following = use_mut_ref(|| false);
        let follow_size = follow_size.clone();
        use_effect_with(props.window, move |window| {
            let step = selected.and_then(|number| map.steps.get(number.wrapping_sub(1)));
            let target_map = step.map_or(*shown, |step| step.at.map);
            let starting = window.is_some() && !*was_following.borrow();
            *was_following.borrow_mut() = window.is_some();
            let target = match (window, step) {
                (Some(_), Some(step)) => {
                    if starting || target_map != *shown {
                        *follow_size.borrow_mut() = (FOLLOW_SPAN, FOLLOW_SPAN);
                    }
                    let (width, height) = *follow_size.borrow();
                    centered_on(step, width, height)
                }
                _ => fit(&map, target_map, *window),
            };
            if target_map != *shown {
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
        use_effect_with(props.selected, move |selected| {
            if all
                && let Some(selected_map) = selected.and_then(|number| map_of(&map, number))
                && selected_map != *shown
            {
                shown.set(selected_map);
                view.set(fit(&map, selected_map, None));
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

    let on_wheel = {
        let view = view.clone();
        let svg = svg.clone();
        let frame = frame.clone();
        let follow_size = follow_size.clone();
        Callback::from(move |event: WheelEvent| {
            event.prevent_default();
            *frame.borrow_mut() = None;
            let Some(element) = svg.cast::<Element>() else {
                return;
            };
            let around = view.point(&element, &event);
            let factor = if event.delta_y() > 0.0 { 1.25 } else { 0.8 };
            let zoomed = view.zoom(factor, around);
            *follow_size.borrow_mut() = (zoomed.width, zoomed.height);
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
        Callback::from(move |_: MouseEvent| {
            *frame.borrow_mut() = None;
            let center = (view.x + view.width / 2.0, view.y + view.height / 2.0);
            let zoomed = view.zoom(factor, center);
            *follow_size.borrow_mut() = (zoomed.width, zoomed.height);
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
        Callback::from(move |_: MouseEvent| {
            // Following the list: the current step in the middle, the steps ahead in view.
            let step = selected.and_then(|number| map.steps.get(number.wrapping_sub(1)));
            let target = match (window, step) {
                (Some(window), Some(step)) => fit_around(&map, step, window),
                _ => fit(&map, shown_map, window),
            };
            if window.is_some() {
                *follow_size.borrow_mut() = (target.width, target.height);
            }
            glide(view.clone(), frame.clone(), *view, target, None);
        })
    };

    // Zone art in view, for the zones that have steps. Each zone's art paints its
    // surroundings too, so what is on top matters: the current step's zone over everything,
    // then the zones of the other steps shown, then the rest; within each, the largest first,
    // so cities draw over the zones around them.
    let mut art: Vec<(&export::MapZone, View)> = props
        .map
        .zones
        .iter()
        .filter(|zone| zone.has_steps && on(&zone.corners[0]) && props.art.contains(&zone.id.0))
        .filter_map(|zone| Some((zone, View::bounds(zone.corners.iter().map(project))?)))
        .filter(|(_, bounds)| current.overlaps(bounds))
        .collect();
    let area = |bounds: &View| bounds.width * bounds.height;
    let current_zone = focus
        .or(props.selected)
        .and_then(|number| props.map.steps.get(number.wrapping_sub(1)))
        .and_then(|step| step.zone);
    let zones_shown: BTreeSet<u32> = props
        .map
        .steps
        .iter()
        .filter(|step| in_window(props.window, step.number))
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
    let with_art = !art.is_empty();
    let art = art.into_iter().map(|(zone, bounds)| {
        html! {
            <image class="zone-art" data-zone={zone.id.0.to_string()}
                href={format!("maps/{}.jpg?v={}", zone.id.0, web::planning::MAPS_HASH)}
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
            zone.has_steps && on(&zone.corners[0]) && !props.art.contains(&zone.id.0)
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

    let draw_step = |step: &MapStep| {
        let number = step.number;
        let focused = focus == Some(number);
        let select = {
            let on_select = props.on_select.clone();
            Callback::from(move |event: MouseEvent| {
                event.stop_propagation();
                on_select.emit(number);
            })
        };
        // Following the list, the current step stands out and the ones ahead fade.
        let fade = if focused {
            1.0
        } else {
            props.window.map_or(1.0, |(first, last)| {
                let ahead = number.saturating_sub(first) as f32;
                0.75 - 0.4 * ahead / (last.saturating_sub(first)).max(1) as f32
            })
        };
        let title = html! { <title>{ format!("{number}. {}", step.label) }</title> };
        let legs = step
            .path
            .iter()
            .filter(|leg| on(&leg.from) && on(&leg.to))
            .map(|leg| {
                let (x1, y1) = project(&leg.from);
                let (x2, y2) = project(&leg.to);
                let kind = match leg.kind {
                    LegKind::Run => "run",
                    LegKind::Fly => "fly",
                    LegKind::Sail => "sail",
                    LegKind::Hearth => "hearth",
                };
                html! {
                    <line class={classes!("leg", kind)} x1={x1.to_string()} y1={y1.to_string()}
                        x2={x2.to_string()} y2={y2.to_string()} />
                }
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
            let radius = unit * if focused { 8.0 } else { 4.5 };
            html! {
                <>
                    if focused {
                        // A ring that pulses round the current step, so the eye finds it.
                        <circle class="pulse" cx={cx.to_string()} cy={cy.to_string()}
                            r={(unit * 16.0).to_string()} />
                    }
                    <circle class={classes!("mark", kind)} cx={cx.to_string()} cy={cy.to_string()}
                        r={radius.to_string()} />
                    if focused {
                        <text class="callout" x={(cx + unit * 13.0).to_string()}
                            y={(cy + unit * 5.0).to_string()} font-size={(unit * 15.0).to_string()}>
                            <tspan class="callout-number">{ number }</tspan>
                            { format!("  {}", short(&step.label)) }
                        </text>
                    } else if props.window.is_some() {
                        <text class="number quiet"
                            x={(cx + unit * 8.0).to_string()} y={(cy - unit * 8.0).to_string()}
                            font-size={(unit * 12.0).to_string()}>
                            { number }
                        </text>
                    }
                </>
            }
        });
        html! {
            <g class={classes!("step", focused.then_some("focus"))} data-step={number.to_string()}
                data-zone={step.zone.map(|zone| zone.0.to_string()).unwrap_or_default()}
                style={format!("opacity: {fade:.2}")} onclick={select}>
                { title }
                { for areas }
                { for legs }
                { marker.unwrap_or_default() }
            </g>
        }
    };
    // Earlier steps under later ones, and the focused step on top of everything.
    let shown_steps: Vec<&MapStep> = props
        .map
        .steps
        .iter()
        .filter(|step| in_window(props.window, step.number))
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
                    html! {
                        <button class={classes!("tab", (map == shown_map).then_some("active"))}
                            onclick={Callback::from(move |_: MouseEvent| {
                                *frame.borrow_mut() = None;
                                shown.set(map);
                                view.set(fit(&guide, map, window));
                            })}>
                            { map_name(&props.map, map) }
                        </button>
                    }
                }) }
                { props.children.clone() }
                <span class="spacer" />
                <button class="zoom" title="Zoom in" onclick={zoom_button(0.66)}>{ "+" }</button>
                <button class="zoom" title="Zoom out" onclick={zoom_button(1.5)}>{ "−" }</button>
                <button class="zoom" title="Fit the steps shown" onclick={on_fit}>{ "Fit" }</button>
            </div>
            <svg ref={svg} viewBox={format!("{} {} {} {}", current.x, current.y, current.width, current.height)}
                onwheel={on_wheel} onmousedown={on_down} onmousemove={on_move} onmouseup={on_up}
                role="img" aria-label="Map of the guide's route">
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
    let last = props.map.steps.len();
    let go = |to: usize| {
        let on_select = props.on_select.clone();
        Callback::from(move |_: MouseEvent| on_select.emit(to))
    };
    html! {
        <div class="now" data-step={number.to_string()}>
            <button class="step-back" title="The step before" disabled={number <= 1}
                onclick={go(number.saturating_sub(1).max(1))}>{ "◀" }</button>
            <span class="now-number">{ number }</span>
            <span class="now-label">{ &step.label }</span>
            <button class="step-next" title="The next step" disabled={number >= last}
                onclick={go((number + 1).min(last))}>{ "▶" }</button>
        </div>
    }
}

/// The scroll line, in pixels from the top of the window: scrolling selects the step whose
/// row is there, and selecting a step scrolls its row there. Near the top, so the selection
/// only moves once the guide's list has reached the top of the window, and the map beside it
/// is pinned and fully in view.
pub const SCROLL_LINE: f64 = 96.0;

/// Where step `number`'s row starts, in pixels from the top of the window.
pub fn row_top(number: usize) -> Option<f64> {
    gloo::utils::document()
        .query_selector(&format!("li.step[data-step=\"{number}\"]"))
        .ok()
        .flatten()
        .map(|row| row.get_bounding_client_rect().top())
}

/// The step whose row is at the scroll line: the first row reaching below it.
pub fn step_at_scroll_line() -> Option<usize> {
    let rows = gloo::utils::document().query_selector_all("li.step").ok()?;
    (0..rows.length())
        .filter_map(|index| rows.item(index)?.dyn_into::<Element>().ok())
        .find(|row| row.get_bounding_client_rect().bottom() > SCROLL_LINE)?
        .get_attribute("data-step")?
        .parse()
        .ok()
}

/// Scroll the guide's list so step `number`'s row is at the scroll line.
pub fn scroll_to_step(number: usize) {
    let row = gloo::utils::document()
        .query_selector(&format!("li.step[data-step=\"{number}\"]"))
        .ok()
        .flatten();
    let (Some(window), Some(row)) = (web_sys::window(), row) else {
        return;
    };
    let top = row.get_bounding_client_rect().top();
    let options = web_sys::ScrollToOptions::new();
    options.set_top(top - SCROLL_LINE + 1.0);
    options.set_behavior(web_sys::ScrollBehavior::Smooth);
    window.scroll_by_with_scroll_to_options(&options);
}
