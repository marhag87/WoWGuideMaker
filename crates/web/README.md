# WoWGuideMaker web app

A lightweight Yew app, built with Trunk: pick a character and settings, plan a guide in the
browser, read it, and download it as Markdown or as a RestedXP guide addon (a zip that unpacks
into `Interface/AddOns/WoWGuideMaker_Guide`).

Everything runs client-side. The page fetches the dataset as a static file and plans in the
browser, so it can be hosted anywhere static (GitHub Pages, Cloudflare Pages).

## Build and run

The dataset is derived from QuestieDB, so it isn't committed. Make it from an imported dataset
(see "Full import" in CLAUDE.md, and `addon/WoWGuideMakerDump/README.md` for the dump), then
serve the app from this folder (add `--navigation` to keep the navigation graphs):

```powershell
cargo run --release -p cli -- web-data --dataset out\dataset.ron --maps zones
```

```powershell
cd crates\web; trunk serve --release --port 8080
```

`trunk build --release` writes the static site to `crates/web/dist`. In the Claude desktop
app, `.claude/launch.json` has the same `trunk serve` as the `web` preview.

## Testing

`crates/e2e` tests the built site in headless Chrome, driven over the DevTools protocol (like
Selenium, without a driver to install). It serves `dist` itself:

```powershell
cd crates\web; trunk build --release; cd ..\..
```

```powershell
cargo test -p e2e -- --ignored
```

One scenario covers loading the data, planning, the map (a group per step, lines, areas, zone
names, and selection both ways between list and map), the default target, a target of 60
(the Plan button doesn't move), the progress shown while planning, the profession and
camping checkboxes, both
downloads (caught in the page and checked), the guide string, a pasted character string (a bad
one and a good one, re-planned from), a second race, and skipping a quest (re-planned without
it, kept across a reload, then unskipped). It also checks that the dataset is fetched with
its hash, that OpenMap's licence is served, that the page keeps responding while the worker
plans with the improvement pass, and (a second test) that a failed dataset load can be
retried. Other scenarios cover dungeons (now and along the way, Scarlet Monastery's wings,
run minutes and Boosted, picking quests), guides over 250 steps in parts, groups (copies, one
guide for a Hunter and a Warrior, starting apart) and group quests. It takes about 3
minutes.

## What it does

- **Settings:** race (with its starting area), class, the rest of the group, target level,
  highest quest level (your level by default; higher only when nothing else is left), how
  strongly to prefer quests at your level, group quests (elites: on when there's more than one
  character, until you change it), professions, Camping 101 recipes, dungeons ("Dungeon now"
  for a guide of one dungeon alone, or "Dungeons along the way"; "Dungeon runs": minutes at a
  dungeon and Boosted; each chosen dungeon's quests to tick), and whether to run the
  improvement pass.
- **Group:** for multiboxing or a static group, Add a character: its race (the first one's
  faction), class and, optionally, its pasted character string. Everyone starts where the
  first character is, unless "Start in their own zones" is ticked (then the page shows where
  they meet). The group gets one guide when RestedXP can tell its characters apart, else a
  guide each (see `docs/groups.md`).
- **Flight paths:** a new character knows its home city's (a Tauren Thunder Bluff's, an Orc or
  Troll Orgrimmar's) and gets the others as the route passes a flight master ("Get the **Crossroads** flight path from **Devrak**"); flights only use those. A
  pasted character starts with the flight points it knows.
- **Target level:** 20 by default, or the pasted character's level + 10 when that's higher
  (at most 60), until you set it yourself: 1-20 for a new character, 5-20 for a pasted level 5
  one, 15-25 for a level 15 one (`planning::default_target`). Any target up to 60 works:
  with the improvement pass, 1-60 takes about 3 minutes (a Tauren Hunter in Chrome, 2,230
  steps), and the progress bar shows how far it has got. (A warning under the field used to
  say so; it appeared as you left the field and pushed the Plan button down, so it went.)
- **Long guides:** the step list is a component per row (`StepRow`), so picking or hovering a
  step re-renders only the rows it changes: about 20 ms per step on a 1-60 guide, against 50
  to 65 ms when every row re-rendered. The guide's props compare by pointer, so the page
  doesn't compare a whole guide each time it re-renders.
- **Planning:** in a Web Worker (`src/bin/worker.rs`, built by Trunk; shared code in
  `src/planning.rs`), started as `worker.js?v=<build id>` (a hash of the sources, from
  `build.rs`) so a browser never runs a cached worker from another build. The worker loads the dataset and builds the simulator's
  world once, then plans each request; messages are CBOR. The page stays responsive and shows
  "Planning…" until the answer to the newest request arrives.
- **Progress:** while it plans, the worker sends progress reports (`Response::Progress`, from
  `planner::plan_with_progress`), and the page shows a bar under the Plan button with the
  levels being planned, what the planner is doing (planning the route at level N, improving
  it pass N of 3, or taking quests along from earlier visits) and an estimated percentage.
  Only the newest request's reports are shown. A long plan (1-60) takes minutes, so this is
  how you know it's still going.
- **Loading:** the dataset is fetched as `dataset.cbor?v=<hash>` (`build.rs` hashes the file),
  so a cached dataset never meets a newer page. When the load fails, the page says why and
  offers Try again.
- **Credits:** the footer credits QuestieDB and OpenMap, and links OpenMap's MIT licence,
  which ships next to the page (`OpenMap-MIT.txt`, from `licenses/`).
- **Route view:** every step with what to do, where, the predicted time, and mobs to kill on
  the way, grouped by predicted level.
- **Map** (`src/map.rs`), beside the steps, filling the rest of the window's width (the
  guide spans the whole window; the steps are a column of at most 560 px) and its height: the route as SVG, north up, in world yards, from
  `export::GuideMap`. Lines for the way to each step (running solid, flying dashed, boats
  dotted, hearthing dash-dot), dashed circles for the camps and spots each step worked, and a
  marker where each step ends, coloured by kind (accept, do, turn in, trainer or inn). Under
  it, the world map of each zone the guide has steps in (a step ends or works there;
  Blizzard's art, from `wgm web-data --maps`, credited on the map; see
  docs/data-sources.md#zone-map-art). Zones without art are outlined and named instead; the
  art shows its zone's shape and name itself, so outlines would only cut across it. Each zone's art paints some of the
  land around it, so the current step's zone is drawn on top, then the zones of the other steps
  shown, then the rest. Without the art, just the outlines.
  Wheel to zoom, drag to pan, Fit; a tab per continent or separate map (Forever's Zephras
  Isle) the route visits. It is there to check a generated guide at a glance, without
  loading it in the game.
  - **Following the list** (the default): the step whose row is at the scroll line (96 px from
    the top of the window, so it only moves once the list has reached the top and the map is
    pinned in full view) is selected. The map shows it and the next 10 steps, fading ahead,
    and glides to keep it in the middle; not every step has to be in view. It starts 1800
    yards across and keeps the zoom you set (wheel, ±); Fit zooms to the steps ahead around
    the current one. Over the list, the mouse wheel moves one step a notch (a trackpad's
    worth of one, at most one step every 150 ms), so it never skips a step; above the first
    step and below the last it scrolls the page. The left and right arrow keys step too (not
    while typing in a field). Clicking a step in the list or on the map scrolls its row to the
    line, so clicking and scrolling agree. The list has room below its last step (the window's
    height less the line), so every step can reach the line.
  - **The current step** stands out: a bar above the map with its number and what to do, and
    ◀ ▶ to step back and forth; on the map, a pulsing ring, bright lines and areas, and its
    number and name beside it; in the list, a tinted row with a bar and its number in colour.
  - **Show all steps** (in the map's toolbar): the whole route at once (the spaghetti), with the clicked or hovered
    step highlighted; "Follow the list" goes back.
- **Your character:** paste the string from the addon (`/wgm`, Copy my character); the page
  re-plans from where you are, with race, class and progress from it.
- **Skipping quests:** each quest step has a Skip button: the quest is never planned (and
  abandoned if it's in your log) and the page re-plans. Skipped quests are listed with the
  settings, each with Unskip, and kept in the browser's local storage (`wgm.skip`).
- **Version:** the page shows the commit it was built from (`build.rs` sets `WGM_BUILD`; a
  `+` means uncommitted changes), and stamps it into the guide strings it makes, as
  `-- WoWGuideMaker web app <commit>` after `#version`. Guides from the page are named with
  it instead of `v1`: "Tauren Hunter 1-16 (from level 11) b9d50ff".
- **Copy guide for the game:** the guide as a string for the addon's Import guide box, which
  hands it to RestedXP. No files. A long guide (over 250 steps) is in parts, each a RestedXP
  guide leading to the next, with a copy button per part ("Copy part 2 of 9: levels 14–19"):
  import them one at a time, later parts when you get to them. A group gets one guide for
  everyone (one button, to import in each character's game), or, when two characters can't be
  told apart (or for a split group's parts alone), a guide per character with its own button
  ("Copy Hunter 2's guide").
- **Downloads:** Markdown, and the RestedXP addon as a stored (uncompressed) zip written by
  `src/zip.rs`.

## Sizes

- `dataset.cbor`: 6.8 MB, about 1.4 MB gzipped, without the navigation graphs; 82.3 MB with
  all three (`wgm web-data --navigation`). Static hosts compress it.
- The app: about 1.5 MB of WebAssembly for the page, and 1.7 MB for the worker.

## Not yet

- Shareable settings URLs, and the other settings kept in local storage.
- Starting areas other than Northshire and Camp Narache are Classic's **(verify)**; Forever's
  Skyborne races aren't offered yet.
