# WoWGuideMaker

Generates customizable leveling guides (RestedXP-style) for **World of Warcraft: Forever** from
quest, mob and travel data, optimized for the player's own settings: group size, starting zone,
dungeons, class quests and similar.

Ships as a hosted web app (Yew) and later a downloadable standalone application; packaging for
the standalone app is not decided yet. Licensed GPL-3.0 ([LICENSE.md](LICENSE.md)). Every crate
uses `license = "GPL-3.0-only"`.

Start with [docs/README.md](docs/README.md), which links the design docs. Keep those docs in
sync with the code: when a design decision changes, update the doc in the same change.

[docs/how-the-planner-works.md](docs/how-the-planner-works.md) explains the planner in plain
words for the player, who isn't an optimization specialist. When a change touches how routes
are built or judged, update it in the same change, in the same plain words. That covers the
planner, the simulator's time model, travel and the defaults in `PlanOptions`; a rule added,
changed or removed; or a default, setting or measured number it quotes. Check its numbers
against the code, and keep its "When a route looks wrong" table and the settings tables
current.

## Hard rules

- **Rust for everything.** The only exception is code that must run inside the WoW client
  (guide output and the addons). That is Lua, kept minimal, under `addon/`.
- **Core crates are pure.** `sim`, `planner`, `travel`, `export`, `exchange` and the data
  model do no I/O, no threads they spawn themselves, no system time. They must build for
  `wasm32-unknown-unknown`. I/O lives in the `importer`, `cli`, `web`, `e2e` and `terrain`
  crates (`terrain` reads the client's map data, see
  [docs/pathfinding.md](docs/pathfinding.md)).
- **Keep the web app light.** Yew with client-side rendering, built with Trunk, hand-written
  CSS. Don't add UI component libraries or heavy dependencies without discussing it first.
- **Deterministic output.** The same dataset, settings and seed must give the same guide:
  - use seeded RNGs only;
  - don't let `HashMap` iteration order reach output (use `BTreeMap`, or sort first).
- **Data has provenance.** Every imported value records its source and a confidence (for
  drop rates, the sample size). See [docs/data-sources.md](docs/data-sources.md).
- **Be gentle with Wowhead.** Don't add automated crawling of Wowhead pages. Use the tooltip
  check or the saved-page workflow, and always read from the local cache.
- **No third-party raw data in git.** Saved pages and QuestieDB checkouts go in ignored cache
  folders. Only commit small test fixtures. The client's map data is read locally and never
  committed; navigation data built from it ships only inside the dataset. Zone map images
  (Blizzard's art, in the ignored `zones/` folder) are never committed either; the web app
  hosts JPEG copies made by `wgm web-data --maps`, and continent maps composed from them
  (`--continent`), credited "Map art © Blizzard Entertainment" (see
  docs/data-sources.md#zone-map-art). Likewise the page's icon, the game's spyglass cut from
  the client by `wgm web-data --client`.

## Conventions

- Work directly on `main`. Don't create feature branches: there is no parallel work.
- Commit on your own when a coherent piece of work is done and tests, clippy and fmt pass.
  No need to ask first. Don't push unless asked.
- Rust edition 2024, Cargo workspace with crates under `crates/`.
- CLI: `clap` (derive). Logging: `tracing` + `tracing-subscriber`. Errors: `thiserror` in
  libraries, `Box<dyn Error>` or `anyhow` only in binaries.
- One `use` per imported item (`use std::fs::read;`, not grouped braces).
- Tests: unit tests next to the code; `testresult::TestResult` for fallible tests.
  - For tests that need world data, use `model::fixture::thornvale()` (dev-dependency on
    `model` with `features = ["fixture"]`).
  - Extend the fixture when a feature needs new cases, rather than writing one-off datasets.
- Shared dependency versions go in `[workspace.dependencies]`, and crates use
  `dep.workspace = true`. Every crate has `[lints] workspace = true`.
- Units:
  - time in seconds (`f32`);
  - distance in yards;
  - positions as `(map_id, x, y)` in world coordinates.

  Convert zone percentages from Questie/Wowhead at import time.

## Commands

```
cargo build
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt
```

Check that the core crates still build for the web:

```
cargo build -p model -p travel -p sim -p planner -p export -p exchange --features model/fixture --target wasm32-unknown-unknown
```

### Real data (local only, never committed)

Questie's release bundle (Questie, QuestieDB and QuestieTrace, the zip of a release at
<https://github.com/Questie/Questie/releases>) is unpacked in the ignored `cache/questie/`:
the import, `compose-maps` and `questie` commands read it by default, so the player needn't
run Questie. To update it: `gh release download <tag> -R Questie/Questie -p "Questie-*.zip" -D
cache/questie-download`, then unzip into a new `cache/questie/` (in place of the old one).

- **Real-data tests** are `#[ignore]`d, so `cargo test` lists them as ignored; run them with
  `-- --ignored` and their input set. `QUESTIEDB_TOC` (the full path of
  `cache/questie/QuestieDB/QuestieDB_Forever.toc`: tests run from their crate's folder) for
  `crates/importer/tests/questie_real.rs`:
  `cargo test -p importer -- --ignored`.
- **Inspect QuestieDB:** `cargo run --release -p cli -- questie stats`, or
  `questie inspect` / `questie key` for raw rows.
- **Full import:**

  ```
  cargo run --release -p cli -- import --dump <SavedVariables/WoWGuideMakerDump.lua> --openmap <OpenMap dir> --openmap-saved <SavedVariables/OpenMap.lua> --client "D:\Games\World of Warcraft" --out out/dataset.ron
  ```

  The dump comes from the in-game addon; see `addon/WoWGuideMakerDump/README.md`. The
  OpenMap addon is at `Interface/AddOns/OpenMap`. Both OpenMap flags are optional. `--client`
  reads the terrain's areas for zone borders (a few seconds); without it, zones come from
  QuestieDB's spawns and the zone maps alone. Questie's
  quest blacklist (quests QuestieDB has that aren't in Forever, such as Season of Discovery's
  and those of content phases not out yet, from its `ContentPhases` files), and its area names
  (for quests filed under an area only named like their dungeon: Ruins of Lordaeron's),
  are read from the `Questie` folder next to QuestieDB, both from `cache/questie` (`--questie`
  and `--questie-addon` for others); the import stops without one that has Forever's phase
  files (`--without-questie-addon` to go on: about 460 quests not in Forever come in). Hand-made
  enclosures (mesas), travel spells (teleports, portals), in-world portals (Rut'theran's up to
  Darnassus; Sanath Lim-yo's teleport up Xylem's tower), which faction may take each boat,
  zeppelin and airship, and dungeon runs (the kills of a full clear, the wings of Scarlet
  Monastery, Dire Maul, Blackrock Spire and Stratholme, and bosses summoned with an item:
  Gahz'rilla's mallet) come from
  `data/forever/enclosures.ron`, `travel_spells.ron`, `portals.ron`,
  `transport_factions.ron` and `dungeons.ron` by default, locked doors' keys and the quests
  giving them from `doors.ron`, objective counts (seen in game, or
  Wowhead's) from `objective_counts.ron`, quests kept out by hand from `hidden_quests.ron`,
  XP QuestieDB lacks from `quest_xp.ron`, loot chances set by hand where the imported ones
  are wrong from `drop_rates.ron`, how long quest items last that spoil (the Undamaged Venom
  Sac, 30 minutes) from `item_durations.ron`, items any mob may drop that are never farmed (the
  Pendant of Myzrael; those QuestieDB gives rates for, like Jade, the import finds itself) from
  `world_drops.ron`, the factions whose standing opens a way or quests (Timbermaw
  Hold: start and kills) from `reputations.ron`, class trainers that teach only up to a level
  (the starting areas', to 6) from `trainers.ron`; run from the repo root.
  SavedVariables are in `D:\Games\World of Warcraft\_forever_\WTF\Account\<ACCOUNT>\SavedVariables`.
- **Simulate a route:** `cargo run --release -p cli -- simulate --dataset out/dataset.ron
  --route routes/northshire-human-warrior.ron` prints the predicted timeline.
- **Real-route test:** `WGM_DATASET=out/dataset.ron cargo test -p sim -- --ignored` replays
  the Northshire route (`routes/northshire-human-warrior.ron`, `crates/sim/tests/real_route.rs`)
  and checks the predictions are plausible.
- **Quest givers reachable:** `WGM_DATASET=out/dataset-nav.ron cargo test --release -p travel
  --test real_reach -- --ignored --nocapture` checks that every quest giver and ender outside
  instances can be walked to from a race's start (with boats, zeppelins and flights) and back,
  over the dataset's navigation graphs, and lists the ones that can't by zone. Run it after
  rebuilding the graphs.
- **Plan quality baseline:** `WGM_DATASET=out/dataset.ron cargo test --release -p planner
  --test real_plans -- --ignored` plans every `plans/*.ron` and compares time, level, quests
  and training levels with `plans/baseline.ron` (`crates/planner/tests/real_plans.rs`). Run
  it after planner or simulator changes. When a change is meant to move the numbers, rerun
  with `WGM_UPDATE_BASELINE=1` and say why in the commit.
- **Travel costs compared:** `WGM_DATASET=out/dataset-nav.ron cargo test --release -p planner
  --test travel_costs -- --ignored --nocapture` plans every `plans/long/*.ron` (six 1-60s)
  under each way of weighing travel (`PlanOptions::travel_cost` and others, the greedy planner
  of before 2026-12-16 too) and writes `out/travel-costs.md`; see docs/planner.md#travel-costs.
  About an hour and a half on 6 threads, a zone sweep (the default) about 1.4 times as long as
  the greedy planner (`WGM_THREADS`, 3 by default,
  500 MB each; run it at below-normal priority);
  `WGM_PLANS` and `WGM_VARIANTS` pick some, `WGM_PLAN_DIR=plans` plans the short ones and
  `WGM_REPORT` names the report.
- **No straight runs:** with a dataset that has navigation graphs, `WGM_DATASET=out/dataset-nav.ron
  cargo test --release -p planner --test real_plans plans_never_run_straight -- --ignored`
  fails on any run of any `plans/*.ron` drawn as a straight line where a graph is (the
  player: "There should never be straight paths"); `wgm plan` and `replan` print them as
  warnings too. Run it after travel, graph or planner changes (about 10 minutes).
- **Landmarks find the same ways:** `WGM_DATASET=out/dataset-nav.ron cargo test --release -p
  travel --test real_landmarks -- --ignored --nocapture` searches over a thousand pairs of
  quest NPCs with and without the graph's landmarks, checks the costs match and prints the
  times. Run it after changing the search or the graphs' build.
- **Re-plan from the character's snapshot** (addon `addon/WoWGuideMaker`, `/reload` in game):
  `cargo run --release -p cli -- replan --dataset out/dataset.ron --plan
  plans/tauren-hunter-1-10.ron --snapshot <SavedVariables/WoWGuideMaker.lua> --guide
  out/replan.md --restedxp out/WoWGuideMaker_Guide`. A group plan takes `--snapshot` once per
  character (each account's SavedVariables), the main first.
- **Navigation graphs** (the client's terrain, local only; see docs/pathfinding.md): build one
  per continent, about 18 minutes for Kalimdor and 14 for the Eastern Kingdoms:
  `cargo run --release -p cli -- terrain graph --client "D:/Games/World of Warcraft" --map
  Kalimdor --dataset out/dataset.ron --out out/kalimdor.nav` (`--map Azeroth --map-id 0`,
  `--map Zephras --map-id 2991`; run from the repo root, as it links the elevators in
  `data/forever/elevators.ron`, walls off the locked doors in `data/forever/doors.ron`, such
  as the Searing Gorge gate, with a way through for those holding the key, and Timbermaw
  Hold's tunnels, through from Unfriendly, and shuts the borders in
  `data/forever/borders.ron`, the hills round those tunnels, along the zones' chunks from
  `--dataset`),
  then `terrain docks --client ... --navigation out/kalimdor.nav --dataset
  out/dataset.ron` (same `--map`/`--wdt`; a few minutes, longer where the walk grids aren't
  stored yet) to put every NPC's and object's spawn on its own floor (the lowest the graph
  walks to and from: in a cave, the cave's floor, not the hill over it), the zeppelins' and
  airships' boarding floors, NPC teleports' spots and the spawns in `data/forever/floors.ron`
  (on the floor seen in game, where it isn't the lowest) on it, and to mark the mobs that attack on sight with no way round them (a run
  past one fights it), then `terrain attach --dataset out/dataset.ron --navigation
  out/kalimdor.nav` for each. `terrain way --navigation <graph> --from x,y --to x,y` shows one
  route (`--key 5396` with the Key to Searing Gorge, `--standing 576=Unfriendly` through
  Timbermaw Hold); `terrain recode` rewrites an old graph in the current format (`--prune` also prunes
  it). A build works on each row's clusters with `--threads` threads (by default half the
  logical processors less two, leaving the rest free) and gives the same graph whatever the
  count. The user plays on this machine: run heavy jobs one at a time at below-normal
  priority, e.g. from PowerShell `$p = Start-Process -FilePath .\target\release\wgm.exe
  -ArgumentList '...' -NoNewWindow -PassThru; $p.PriorityClass = 'BelowNormal';
  $p.WaitForExit()`, not as three full-speed processes at once. Tiles' walk grids are kept
  in `out/grid-cache` once built and read back until the grid code, rules or client change
  (`--no-grid-cache` to leave it). To try a fix in one place, rebuild just that area into the
  continent's graph: `terrain graph --client ... --tiles X0_Y0 X1_Y1 --into out/kalimdor.nav
  --dataset out/dataset.ron --out out/kalimdor-try.nav` (half a minute for 3 × 3 tiles;
  spawns, docks and teleports' spots there anchored again),
  then `terrain diff --navigation out/kalimdor.nav --against out/kalimdor-try.nav` lists what
  changed, and attach it for the reach test; build whole once the fix is right. `terrain survey
  --client .. --tiles X0_Y0 X1_Y1 [--builder]` maps how open the ground is.
- **Web app:** `cargo run --release -p cli -- web-data --dataset out/dataset.ron --maps zones`
  writes `crates/web/data/dataset.cbor` (the worker's), `page.cbor` (the page's, without
  navigation graphs) and the zone map art in `crates/web/data/maps/` (all ignored by git; leave out `--maps` to keep the art already there; add `--navigation` to
  keep the dataset's navigation graphs, `--client "D:\Games\World of Warcraft"` for the
  page's icon); then `trunk serve --release --port 8080`
  from `crates/web` (Trunk must run from that folder). Check it with
  `cargo clippy -p web --target wasm32-unknown-unknown -- -D warnings`.
- **Continent maps** (the hosted ones): `cargo run --release -p cli -- compose-maps --dataset
  out/dataset.ron --client "D:\Games\World of Warcraft"` blends
  the zone art over the client's terrain and paints the sea and the land between, into
  `out/composed/<continent>.png` + `.ron` (about 15 seconds); `cargo run --release -p cli --
  web-data --continent out/composed/kalimdor.png` puts one on the web map (no `--dataset`:
  only the art is written); see docs/data-sources.md#continent-maps. By hand instead:
  `cargo run --release -p cli -- stitch-maps --dataset out/dataset.ron` lays the `zones/` art
  out where each zone lies, one layered PSD per continent in `out/continents/` (a few
  seconds; it won't write over PSDs already there without `--overwrite`), for merging in
  Photopea, then `web-data --continent out/continents/kalimdor.psd`. A closed trial, kept for
  reference: `cargo run --release -p cli -- openmap-tiles --openmap <OpenMap dir> --dataset
  out/dataset.ron` stitches the OpenMap addon's blended world tiles into
  `out/openmap/<continent>.png` + `.ron`; local only, never hosted (it would need OpenMap's
  permission, and Santiago Reyes's for his gap paintings in the tiles).
- **Release:** `cargo run --release -p cli -- release` (after `web-data`, with everything
  committed, or `--allow-dirty`) builds the site for hosting into `out/release/<id>/`, every
  file named by its content, with the addon zip; see docs/distribution.md. `cargo run
  --release -p cli -- upload out/release/<id>` puts it in the R2 bucket (credentials from
  `WGM_R2_*` in the environment), `--to out/release/site` in a local stand-in served by the
  `release-site` preview (port 8083). Uploading to R2 publishes it to the testers: only when
  the player says so.
- **A tester's report** (the web app's "Copy report", pasted into a file): `cargo run
  --release -p cli -- report <file>` prints it and writes the characters pasted in to
  `out/report/character-N.txt` for `replan --snapshot`.
- **Browser tests:** `crates/e2e` drives the built site in headless Chrome (DevTools protocol,
  no driver to install). After `trunk build --release` (or with `trunk serve` running, which
  keeps `crates/web/dist` current), run `cargo test -p e2e -- --ignored`. Run them after every
  change to the web app, and extend `crates/e2e/tests/web.rs` with each new feature.
- **Addon Lua:** can't run here; `crates/importer/tests/addon_syntax.rs` parses every Lua
  file under `addon/` with full_moon and checks file-level locals are declared before they're
  used, so such mistakes fail `cargo test`.
- **Read the client's terrain** (`crates/terrain`, see
  [docs/pathfinding.md](docs/pathfinding.md)): `cargo run --release -p cli -- terrain tiles
  --client "D:\Games\World of Warcraft"` lists Kalimdor's tiles (`--decode` decodes them
  all; `--map Azeroth` for the Eastern Kingdoms); `terrain tile --client ... --tile 39_33
  --point=-950,-3950 --text --png out/tile.png` decodes one tile (or `--at x,y`) and prints
  ground, water and depth at points (`--chunk ROW,COLUMN` dumps a chunk). The real-data test:
  `WGM_CLIENT="D:\Games\World of Warcraft" cargo test --release -p terrain -- --ignored`.
- **Walk a route over the terrain:** `cargo run --release -p cli -- terrain path --client ...
  --from=-902.2,-3759.1 --to=-825.5,-4920.9` (world x,y; `--png`, or `--maps zones --dataset
  out/dataset.ron --overlay out/paths/name` for zone maps). `terrain addon --client ...` plans
  `data/forever/path-checks.ron` into `addon/WoWGuideMakerPath/Paths.lua` for walking in game.
  `terrain track --client ... --saved <SavedVariables/WoWGuideMakerPath.lua>` checks the
  recorded runs against the grid (`--run 0` lists them; `--maps zones --dataset ...
  --overlay ...` draws them); `terrain cells --client ... --at x,y` prints the grid's
  surfaces around a point. To find why a place is shut in, `terrain cells ... --at x,y --flood
  <z> --radius 60` walks out from the floor nearest `z` and lists the refused steps off its
  edge; `--toward x,y,z` (a point on the open network, with a radius that holds it) lists
  where the two areas come nearest and `--png file` draws them. `--corners` lists each
  surface's solid near the cell's corners, which decides diagonal steps past a blocked cell
  (a doorway at an angle to the grid).
- **Navigation graph** (pathfinding step 3): `cargo run --release -p cli -- terrain graph
  --client ... --out out/kalimdor.nav` (about 18 minutes for Kalimdor), then `terrain attach
  --dataset out/dataset.ron --navigation out/kalimdor.nav --out out/dataset-nav.ron`; plans
  with that dataset run over the real terrain. `terrain compare --client ... --navigation
  out/kalimdor.nav [--pairs 60 --dataset out/dataset.ron]` measures the graph against the
  walk grid.
- **Compare with a reference run** (`data/reference/`, real runs' level times):
  `cargo run --release -p cli -- plan --dataset out/dataset.ron --plan
  plans/long/nightelf-hunter-1-60.ron --quiet --compare
  data/reference/classic-era-ssf-nightelf-hunter.ron` (1-60 in 10-level segments; about 3 minutes).
- **Time RestedXP's guides** (local only: the guides are RestedXP's and never committed):
  `cargo run --release -p cli -- rxp --dataset out/dataset.ron --plan
  plans/long/orc-rogue-1-60.ron --guides "D:\Games\World of
  Warcraft\_forever_\Interface\AddOns\RXPGuides\Guides\forever" --guides <RestedXP's Forever
  guides, .lua> --route out/route.ron --log out/rxp.log` follows the guides the addon shows
  the plan's character, step by step, with the simulator (a second or two), and prints when
  each level comes, where the XP came from, the slowest quests and what was skipped;
  `--route` (a route from `wgm plan --out` for the same plan) sets ours beside it. See
  docs/planner.md#restedxps-guides-timed.
- **Plan a route:** `cargo run --release -p cli -- plan --dataset out/dataset.ron --plan
  plans/human-warrior-1-10.ron --out out/route.ron --guide out/guide.md --restedxp
  out/WoWGuideMaker_Guide`. A split group's plan (`plans/tauren-druid-orc-rogue-1-12.ron`,
  each starting in its own zone) prints the meetings tried and takes `--guide` and
  `--restedxp`, not `--out`.
