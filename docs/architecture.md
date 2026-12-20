# Architecture

## Products

1. **CLI:** for development, CI and power users. It is the first product we build.
2. **Hosted web app:** a Yew client-side app built with Trunk and served as a static site
   (Cloudflare R2, see [distribution.md](distribution.md)). The planner is compiled to
   WebAssembly and runs in the browser, so there is no backend. Keep it very lightweight to
   start: plain HTML/CSS, no component library, and as few dependencies as possible. The
   planner runs in a Web Worker (`gloo-worker`, already part of `gloo`), so the page stays
   responsive.
3. **Standalone app:** to be decided later, depending on how heavy the planner gets. Options:
   - the web app in a native shell;
   - a native binary that runs the planner with `rayon` and serves the Yew UI locally;
   - only the CLI, if the web app is fast enough.

   A gpui UI (native, and in the browser through gpui's WebGPU backend) was tried and set
   aside: its browser build needs nightly Rust. See [standalone-app.md](standalone-app.md).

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
  planner/    Greedy planner with an improvement pass and visits rebuilt (a first piece of
              ALNS), in level segments; groups, split starts and dungeons. Beam search and
              the rest of ALNS later. See planner.md.
  export/     Guides from a simulated route: Markdown and a RestedXP guide addon.
  exchange/   What passes between the game and the app: guide and character strings, the
              addon's snapshot tables (CBOR values of Lua tables), testers' reports. Pure,
              for the web app.
  importer/   Data pipeline: QuestieDB (TOC store + support files), Questie's blacklist and
              area names,
              the in-game dump, OpenMap, the client's terrain areas, the hand-made files in
              data/forever → dataset. See data-sources.md.
  terrain/    Reads the game client's map data (local CASC storage) and builds from it the
              walk grid, paths over it and the navigation graphs. Native only. See
              pathfinding.md.
  (calibrate) Fitting time-model parameters from the addon's logs lives in `sim::calibrate`
              for now (a player's pace); pooled calibration may become its own crate.
  cli/        clap front end (`wgm`): import, simulate, plan, replan, terrain, web data,
              maps, release and upload, reports.
  web/        Yew app (Trunk build): settings, the guide, steps & map. Plans in a Web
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
  no I/O, no system time, no OS threads. Parallelism, if it's ever needed, goes behind a
  feature flag (none yet):
  - `rayon` on native;
  - a single thread on web at first, or `wasm-bindgen-rayon` later if needed.
- `importer` runs on native only. It is a maintainer tool that produces the
  dataset.

## Data flow

```
QuestieDB ────────┐
Wowhead (by hand) ┤
Dump addon ───────┤
OpenMap ──────────┼─► importer ─► dataset file (versioned) ─┬─► web app (fetched)
data/forever ─────┤                    ▲                     └─► CLI / standalone (bundled)
Game client ──────┴─► terrain ─────────┘ (zone areas; navigation graphs, `wgm terrain attach`)
Logs ─────────────► objective counts; calibration (a player's pace today; shared time-model
                    parameters planned)

settings + dataset ─► planner (uses sim) ─► route ─► export ─► guide file ─► game
                                                 └─► UI (steps, predicted level/time, map)
```

- **Dataset:** one versioned file containing the model (calibrated parameters are planned;
  today the time model is the built-in default, and a player's pace comes from `wgm replan
  --use-pace`). It is RON, uncompressed; the web app
  loads it as CBOR (`wgm web-data`, two files: the worker's, and the page's without the
  navigation graphs): binary but self-describing, so optional fields that are skipped when
  writing still read back (positional formats like `postcard` or `bincode` can't do that).
  `wgm upload` sends them gzipped; releases bundle them.
- **Settings:** serde types: a plan file for the CLI. On the web they're kept in the browser
  between visits (settings, characters and the view in local storage, the planned guide in
  IndexedDB); shareable URLs are planned.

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

### Where planning time goes (profiled 2026-11-30)

The Night Elf Hunter 1-60 (`plans/long/nightelf-hunter-1-60.ron`) over the navigation graphs,
planner of 4c45e79, timed with scratch counters (not kept) around the planner's phases, the
simulator's steps and the travel queries. With the timers it took 1,194 s, against about 14
minutes without them (about 3 without the graphs). Seconds include what is nested inside, so
rows overlap:

| Part | Calls | Seconds |
|---|---:|---:|
| Greedy planning (6 segments of 10 levels) | 6 | 380 |
| Improvement pass, each segment | 6 | 629 |
| Improvement pass, long moves over the whole route | 1 | 183 |
| Simulated steps | 4.1 M | 1,166 |
| — replaying candidate routes (`improve::finish`) | 563 k | 683 |
| — the planner's trials (`Planner::trial`) | 418 k | 367 |
| Travel times (`Network::time`) | 25.5 M | 486 |
| — hubs near a point (`Network::near`) | 59 M | 218 |
| Walks over a graph (`nav::length`) | 403 M | 669 |
| — locating both ends on the graph (`nav::end`) | 817 M | 361 |
| — first-time searches (A* with landmarks; the rest are cache hits) | 244 k | 208 |
| Building travel networks (one per set of known flight points) | 34 | 3.5 |
| Building landmarks | 3 | 1.4 |

- **Nearly all of it is simulating steps** (1,166 of 1,194 s), most of that for the improvement
  pass's replays and the planner's trials.
- **The graphs' cost is repetition, not searching.** What they add (about 670 s, the gap
  between 14 and 3 minutes) is mostly asking the same walks again: the 403 M walks were only
  283,049 distinct pairs of end points. Each walk locates both ends anew (the cluster, the
  anchors in the nine clusters around, the sample spot) before its cached way is looked up.
  Each travel time also walks to and from up to 12 hubs near each end (`NEAR_HUBS` × 2).
- **A memo of walks by their exact ends** (tried in the same profile, about 15 MB) cut the run
  to 823 s (−31%), with the same guide to the second.
- **Built 2026-12-01 as two memos** instead: each point's spot on the graph, by its exact
  coordinates (`NavMemo::ends`, beside the ways already cached by spot pair), and each
  network's runs to the hubs near a point (`Network::near`). Over the graphs, the Tauren
  Hunter 1-10 plans in 11.1 s instead of 14.9 (−25%) and the Undead pair's 24-34 in 73.6 s
  instead of 116.7 (−37%), each guide byte for byte the same.
- **Kills on the way were the rest of it** (profiled again 2026-12-01, the pair's 24-34): with
  walks following the graph's turns, a trip has about 20 running legs, and each leg went
  through every spawn of every mob the log wanted (9.8 M legs, 38.6 of 75 s, 9 of them listing
  the wanted mobs again). They are now gathered once a trip, only those near its way
  (`Simulator::spawns_along`). The Tauren Hunter 1-10 plans in 6.9 s and the pair's 24-34 in
  36.1 s (from 14.9 and 116.7 this morning), the guides the same.
- **In the browser** (2026-12-01, default settings: a Tauren Hunter 1-20, 347 steps): from
  pressing Plan to the guide took 156 s on the release before these changes, with the
  worker loading its dataset and building the graphs' landmarks only then, and 48.7 s after,
  the page having asked the worker to load and prepare as it opened.
- **What is left** (the pair, 41 s with the timers): first-time A* searches 11 s, the
  simulator's camp choices (`camp_plan`, `best_hotspot`) about 10 s, finding the group's travel
  network for a state 6.5 s (2.1 M times, building the flight points everyone knows anew
  each time), the rest spread out.
- **After that, first-time searches are the biggest travel cost** (226 s): what working out
  ways in advance would save (between quest givers, camps and flight masters, by the levels
  they are visited at), or each one's walk to its nearest flight masters. Outside travel, the
  biggest costs are the improvement pass's replays and the trials.
