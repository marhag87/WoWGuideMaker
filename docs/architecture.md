# Architecture

## Products

1. **CLI:** for development, CI and power users. It is the first product we build.
2. **Hosted web app:** a Yew client-side app built with Trunk and served as a static site
   (GitHub Pages, Cloudflare Pages). The planner is compiled to WebAssembly and runs in the
   browser, so there is no backend. Keep it very lightweight to start: plain HTML/CSS, no
   component library, and as few dependencies as possible. The planner runs in a Web Worker
   (`gloo-worker`, already part of `gloo`), so the page stays responsive.
3. **Standalone app:** to be decided later, depending on how heavy the planner gets. Options:
   - the web app in a native shell;
   - a native binary that runs the planner with `rayon` and serves the Yew UI locally;
   - only the CLI, if the web app is fast enough.

All three share the same core crates. The only Lua is inside the game: the generated guide
file and three small addons (character logging, the map dump, path checks).

## Workspace layout

```
crates/
  model/      Data types: quests, NPCs, objects, items, flight nodes. Serde, validation,
              and the Thornvale test fixture (feature `fixture`). See data-model.md.
  travel/     Hub network (flights, boats, zeppelins, running), walking and riding speeds,
              and running over the navigation graphs (A* with landmarks).
  sim/        Simulator: XP rules, time model, hotspots, steps; route files (RON).
  planner/    Greedy planner (milestone 4); segments, beam search, ALNS later. See planner.md.
  export/     Guides from a simulated route: Markdown and a RestedXP guide addon.
  exchange/   What passes between the game and the app: guide and character strings, the
              addon's snapshot tables (CBOR values of Lua tables). Pure, for the web app.
  importer/   Data pipeline: QuestieDB (TOC store + support files), the in-game dump,
              later the Wowhead cache and logs → dataset. See data-sources.md.
  terrain/    Reads the game client's map data (local CASC storage) and builds from it the
              walk grid, paths over it and the navigation graphs. Native only. See
              pathfinding.md.
  (calibrate) Fitting time-model parameters from the addon's logs lives in `sim::calibrate`
              for now (a player's pace); pooled calibration may become its own crate.
  cli/        clap front end (`wgm`) over importer / planner / export.
  web/        Yew app (Trunk build): settings, route view, export download. Plans in a Web
              Worker (`src/bin/worker.rs`).
  e2e/        Browser tests: serves the built site and drives headless Chrome.
  (desktop/)  Not yet decided. See "Products" above.
addon/
  WoWGuideMakerDump/  Records map placements and the flight network for the importer.
  WoWGuideMaker/      Character snapshots, event log, guide strings to RestedXP; movement
                      logging is planned (see pathfinding.md).
  WoWGuideMakerPath/  Walks test paths and records them, to check the walk grid.
docs/
```

### Crate rules

- `model`, `travel`, `sim`, `planner`, `export` and `exchange` are pure and WASM-compatible:
  no I/O, no system time, no OS threads. Parallelism goes behind a feature flag:
  - `rayon` on native;
  - a single thread on web at first, or `wasm-bindgen-rayon` later if needed.
- `importer` runs on native only. It is a maintainer tool that produces the
  dataset.

## Data flow

```
QuestieDB ─┐
Wowhead    ├─► importer ─► dataset file (versioned)  ────────────┬─► web app (fetched)
Dump addon ┤                                                    └─► CLI / standalone (bundled)
OpenMap ───┤
Logs ──────┘ (calibration: a player's pace today; shared time-model parameters planned)

settings + dataset ─► planner (uses sim) ─► route ─► export ─► guide file ─► game
                                                 └─► UI (steps, predicted level/time, map)
```

- **Dataset:** one versioned file containing the model (calibrated parameters are planned;
  today the time model is the built-in default, and a player's pace comes from `wgm replan
  --use-pace`). It is RON, uncompressed; the web app
  loads it as CBOR (`wgm web-data`): binary but self-describing, so optional fields that are
  skipped when writing still read back (positional formats like `postcard` or `bincode` can't
  do that). Static hosts gzip it; releases bundle it.
- **Settings:** serde types: a plan file for the CLI. On the web they live in the page while
  it is open (the skipped quests are kept in local storage); shareable URLs are planned.

## UI framework

**Yew** for the web app, decided. Start minimal:

- client-side rendering only;
- function components with hooks;
- hand-written CSS;
- no router until there's more than one page.

Watch the WASM bundle size, since the planner and dataset are the heavy parts, not the UI.

## Performance notes

The planner evaluates candidate routes millions of times, so:

- Simulator state must be cheap to clone. Today it is `Vec`s and `BTreeSet`s (1–5% of a
  step's cost, see simulation.md); fixed-size `ArrayVec`s for the quest log and bitsets for
  completed quests and known flight paths, if that grows.
- After a route change, re-simulate only from the changed step onward, starting from the cached
  state at that point.
- Use a cheap approximate score inside the search loop, and run the full simulation only when
  accepting a candidate.
