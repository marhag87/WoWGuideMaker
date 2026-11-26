# Architecture

## Products

1. **CLI:** for development, CI and power users. It is the first product we build.
2. **Hosted web app:** a Yew client-side app built with Trunk and served as a static site
   (GitHub Pages, Cloudflare Pages). The planner is compiled to WebAssembly and runs in the
   browser, so there is no backend. Keep it very lightweight to start: plain HTML/CSS, no
   component library, and as few dependencies as possible. Move the planner into a Web Worker
   once it gets heavy enough to block the page.
3. **Standalone app:** to be decided later, depending on how heavy the planner gets. Options:
   - the web app in a native shell;
   - a native binary that runs the planner with `rayon` and serves the Yew UI locally;
   - only the CLI, if the web app is fast enough.

All three share the same core crates. The only Lua is inside the game: the generated guide
file and a small logging addon.

## Workspace layout (planned)

```
crates/
  model/      Data types: quests, NPCs, objects, items, flight nodes. Serde, validation,
              and the Thornvale test fixture (feature `fixture`). See data-model.md.
  travel/     Hub network (flights, boats, zeppelins, running), walking and riding speeds.
  sim/        Simulator: XP rules, time model, hotspots, steps; route files (RON).
  planner/    Greedy planner (milestone 4); segments, beam search, ALNS later. See planner.md.
  export/     Guides from a simulated route: Markdown and a RestedXP guide addon.
  importer/   Data pipeline: QuestieDB (TOC store + support files), the in-game dump,
              later the Wowhead cache and logs → dataset. See data-sources.md.
  calibrate/  Parse addon SavedVariables logs, fit time-model parameters.
  cli/        clap front end (`wgm`) over importer / planner / export.
  web/        Yew app (Trunk build): settings, route view, export download.
              Later: a Web Worker running the planner.
  (desktop/)  Not yet decided. See "Products" above.
addon/
  WoWGuideMakerDump/  Records map placements and the flight network for the importer.
  WoWGuideMakerLog/   (later) Logging addon: timestamps, XP gains, loot, positions.
docs/
```

### Crate rules

- `model`, `travel`, `sim`, `planner` and `export` are pure and WASM-compatible: no I/O, no
  system time, no OS threads. Parallelism goes behind a feature flag:
  - `rayon` on native;
  - a single thread on web at first, or `wasm-bindgen-rayon` later if needed.
- `importer` and `calibrate` run on native only. They are maintainer tools that produce the
  dataset.

## Data flow

```
QuestieDB ─┐
Wowhead    ├─► importer ─► dataset file (versioned, compressed) ─┬─► web app (fetched)
DB2 export ┤                                                    └─► CLI / standalone (bundled)
Logs ──────┘ (calibrate → time-model parameters, part of the dataset)

settings + dataset ─► planner (uses sim) ─► route ─► export ─► guide file ─► game
                                                 └─► UI (steps, predicted level/time, map)
```

- **Dataset:** one versioned file containing the model plus calibrated parameters. The web app
  loads it as CBOR (`wgm web-data`): binary but self-describing, so optional fields that are
  skipped when writing still read back (positional formats like `postcard` or `bincode` can't
  do that). Static hosts gzip it; releases bundle it.
- **Settings:** serde types, saved in local storage or a shareable URL on web, and as a file
  for the CLI.

## UI framework

**Yew** for the web app, decided. Start minimal:

- client-side rendering only;
- function components with hooks;
- hand-written CSS;
- no router until there's more than one page.

Watch the WASM bundle size, since the planner and dataset are the heavy parts, not the UI.

## Performance notes

The planner evaluates candidate routes millions of times, so:

- Simulator state must be cheap to clone:
  - fixed-size `ArrayVec` for the quest log;
  - bitsets for completed quests and known flight paths.
- After a route change, re-simulate only from the changed step onward, starting from the cached
  state at that point.
- Use a cheap approximate score inside the search loop, and run the full simulation only when
  accepting a candidate.
