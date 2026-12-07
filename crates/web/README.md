# WoWGuideMaker web app

A lightweight Yew app, built with Trunk: pick a character and settings, plan a guide in the
browser, read it, and download it as Markdown or as a RestedXP guide addon (a zip that unpacks
into `Interface/AddOns/WoWGuideMaker_Guide`).

Everything runs client-side. The page fetches the dataset as a static file and plans in the
browser, so it can be hosted anywhere static: the testers' site is on Cloudflare R2 (see
[docs/distribution.md](../../docs/distribution.md)).

## Build and run

The dataset is derived from QuestieDB, so it isn't committed. Make it from an imported dataset
(see "Full import" in CLAUDE.md, and `addon/WoWGuideMakerDump/README.md` for the dump), then
serve the app from this folder (add `--navigation` to keep the navigation graphs):

```powershell
cargo run --release -p cli -- web-data --dataset out\dataset.ron --maps zones
```

A continent's map merged by hand (docs/data-sources.md#continent-maps) goes in with
`--continent`; without `--dataset`, only the map art is written and the datasets stay:

```powershell
cargo run --release -p cli -- web-data --continent out\continents\kalimdor.psd
```

```powershell
cd crates\web; trunk serve --release --port 8080
```

`trunk build --release` writes the static site to `crates/web/dist`. In the Claude desktop
app, `.claude/launch.json` has the same `trunk serve` as the `web` preview. `wgm release` builds
the site for hosting, every file named by its content (docs/distribution.md).

## Testing

`crates/e2e` tests the built site in headless Chrome, driven over the DevTools protocol (like
Selenium, without a driver to install). It serves `dist` itself:

```powershell
cd crates\web; trunk build --release; cd ..\..
```

```powershell
cargo test -p e2e -- --ignored
```

One scenario covers loading the data, the settings as redesigned (a Main card, no
professions, no improvement toggle), planning, the tabs (Guide and Steps & map wait for a
plan, a plan opens the Guide, a Skip waits for Plan), the Guide tab's figures and copy
icons (the clipboard caught in the page), Steps & map (the page never scrolls, the step picked
sits a quarter down the list, the wheel over the list and the map, Ctrl + wheel zooming, the
keys, the last step reaching the line, the bar beside the list dragged to the top and clicked
half way, each quest step's Wowhead link), the map (a group per step, lines, areas, zone names,
and selection both ways between list and map), the default target, a target of 60 (the Plan
button doesn't move), the progress shown while planning, both downloads (caught in the page and
checked), the guide string, a pasted character string (a bad one and a good one with a
surname, re-planned from; with the clipboard readable, taken without the paste box opening),
a second race, skipping a quest (no plan until Plan, then planned without it, kept across a
reload, then unskipped;
from the Plan tab by id and by name, without planning, and taken back),
and what the page keeps across a reload (the settings, the character, the guide and its tab;
a guide from another version marked, Plan again, one it can't read; Reset, cancelled then
done). It also checks that the dataset
is fetched with its hash, that OpenMap's licence is served, that the page keeps responding
while the worker plans with the improvement pass, and (a second test) that a failed dataset
load can be retried. After the first plan the page is opened with `?quick`, which plans
without the improvement pass, for the tests alone. Other scenarios cover dungeons (the
Dungeons goal and along the way, every level band shown whatever the target, Scarlet
Monastery's wings, picking quests with their chains and follow-ups on hover), guides over 250
steps in parts (a column each in the Guide's grid), groups (a row each, one guide for a Hunter
and a Warrior, one character's steps alone, starting apart, where they meet and the one guide
together across both rows, a full party of five in one row) and group quests, and sharing (a
pasted character's guide opened from its link in a second browser: the same guide, its
character and settings, Steps & map; the text file pasted and picked; a few words and a
damaged link refused; another guide asked about first, Keep mine and Open; a route that no
longer runs, then Plan it here; a group starting apart, its link meeting at the same place). It
takes about 3 minutes.

## What it does

- **Settings** (`src/inputs.rs`, redesigned on a canvas with the player: "There is too much
  text. A lot of it is obvious", so explanations are hover text), in panels:
  - **Characters:** a card each, the main first with its Main badge, up to a full party of five
    in one row ("Add a character" by the heading until then). A card has its race (the main's
    faction for the others; a main of the other faction takes them along) and class, and
    buttons: paste from the game (it reads the clipboard; when that holds no character, or the
    browser is slow to answer, a box opens for Ctrl+V), clear
    a pasted character, remove. A pasted card shows the character's full name and level
    (Forever's characters have surnames: "Bertram Greenfall"), its summary on hover.
  - **Goal:** Level up (to a level) or Dungeons (a guide for one dungeon now, from where you
    are, see docs/planner.md#dungeons).
  - **Quests:** highest quest level (your level by default; higher only when nothing else is
    left), how strongly to prefer quests at your level (None, Mild, Strong, Very strong), group
    quests (elites: on when there's more than one character, until you change it). "Prefer
    kill quests" was here for a day: it didn't avoid quests with items to collect (see
    docs/planner.md).
  - **Dungeons along the way** (leveling only): a box each, in bands by the group finder's
    lowest level, all of them whatever the target level, so the page keeps its height (the
    player: "I don't like the page changing height when you change target level").
    Each ticked dungeon folds out its quests to tick: level, "chain first", "starts inside",
    "needs the Mallet of Zul'Farrak" (how it's made on hover), "follow-ups" (the names on
    hover), the XP; once planned, what it all took (getting the mallet counted for its quest). For Dungeons,
    the one dungeon's quests, with how far each is from your level.
  - **Skipped quests** as pills, and the Plan button in a bar at the bottom of the window,
    with planning's progress beside it.
- The route is always improved (the improvement pass; the player: "it should always be on");
  `?quick` in the address plans without it, for the browser tests. Professions and the run's
  minutes and Boosted were dropped from the page; a run takes an hour.
- **Group:** for multiboxing or a static group. New characters from different starting areas
  each level alone from their own first and then meet (you can't do another race's first
  quests; the page shows where they meet); same start, together; pasted characters start where
  they are, all where the main is. The group gets one guide when RestedXP can tell its
  characters apart, else a guide each; starting apart, a guide each alone, then one together
  (see `docs/groups.md`).
- **Flight paths:** a new character knows its home city's (a Tauren Thunder Bluff's, an Orc or
  Troll Orgrimmar's) and gets the others as the route passes a flight master ("Get the **Crossroads** flight path from **Devrak**"); flights only use those. A
  pasted character starts with the flight points it knows.
- **Target level:** 20 by default, or the pasted character's level + 10 when that's higher
  (at most 60; the lowest character's, in a group), until you set it yourself: 1-20 for a new
  character, 5-20 for a pasted level 5 one, 15-25 for a level 15 one
  (`planning::default_target`). Pasting a character sets it to that again, a target set by
  hand having been for the characters before (the player: "The target level should update if
  you copy over a character"). Any target up to 60 works:
  with the improvement pass, 1-60 takes about 3 minutes (a Tauren Hunter in Chrome, 2,230
  steps), and the progress bar shows how far it has got. (A warning under the field used to
  say so; it appeared as you left the field and pushed the Plan button down, so it went.)
- **Long guides:** the step list is a component per row (`StepRow`), so picking or hovering a
  step re-renders only the rows it changes: about 20 ms per step on a 1-60 guide, against 50
  to 65 ms when every row re-rendered. The guide's props compare by pointer, so the page
  doesn't compare a whole guide each time it re-renders. The map too has a component per step
  (`map::StepOnMap`), each way drawn as a line per stretch of one kind (running, flying, ...)
  rather than one per leg, and its markers sized by CSS from the map's `--unit` (user units per
  pixel), so zooming, panning, hovering or picking a step redraws only the steps it changes
  (the player: "Pressing 'Show all steps' on a large guide slowdowns the browser to near
  unusability"). On a 1,032-step Tauren Hunter 1-40, showing all steps drew 12,133 lines and every hover, step or pan took 36 to 47 ms; now 705 lines, 8 to 19 ms, and "Show all steps" itself 78 ms instead of 244.
- **Planning:** in a Web Worker (`src/bin/worker.rs`, built by Trunk; shared code in
  `src/planning.rs`), started as `worker.js?v=<build id>` (a hash of the sources, from
  `build.rs`) so a browser never runs a cached worker from another build. The worker loads the dataset and builds the simulator's
  world once, then plans each request; messages are CBOR. The page stays responsive and shows
  "Planning…" until the answer to the newest request arrives.
- **Progress:** while it plans, the worker sends progress reports (`Response::Progress`, from
  `planner::plan_with_progress`), and the page shows a bar beside the Plan button with the
  levels being planned, what the planner is doing (planning the route at level N, improving
  it pass N of 3, or taking quests along from earlier visits) and an estimated percentage.
  Only the newest request's reports are shown. A long plan (1-60) takes minutes, so this is
  how you know it's still going.
- **Loading:** the page loads `page.cbor`, the dataset without the navigation graphs (only
  planning needs them), so the settings and the dungeon list show without waiting for them;
  with the graphs they took 1.5 s more to decode, at 80 MB. The worker loads the full
  `dataset.cbor` on its own, as soon as the page's data is in (`Ask::Prepare`), and gets the
  navigation graphs' landmarks and parts ready (`travel::prepare_graph`), so the first plan
  waits for neither while the player pastes characters and picks settings. Each is fetched as `<file>?v=<hash>` (`build.rs` hashes the
  files), so a cached dataset never meets a newer page. When the load fails, the page says why and
  offers Try again.
- **Credits:** the footer credits QuestieDB and OpenMap, and links OpenMap's MIT licence,
  which ships next to the page (`OpenMap-MIT.txt`, from `licenses/`).
- **Tabs** (`src/main.rs`, the result redesigned on the canvas with the player: "a tab thing
  for the steps/map view you can swap to and only generate it if the user clicks it"): Plan
  (the settings), Guide and Steps & map, the last two waiting for a plan. Plan opens the Guide
  once it's planned; a Skip on Steps & map waits for Plan, counted on the Plan tab. The
  settings stay in the page while another tab shows. Steps & map is built out of sight half a
  second after the guide shows (a 1-60 guide has over 2,000 steps; at first it was built only
  once opened), its continent maps fetched while planning, then kept in the page, hidden on
  the other tabs, so coming back is instant (the player: "There is a notable delay when you
  swap to Steps & map"): fixed under the header on
  every tab and hidden with `content-visibility`, which keeps its layout (laying a 1-40
  guide's rows out again took 130 ms; coming back now takes about 20 ms, the first opening
  about 210). Its keys are off while hidden. It opens on the step last picked rather than scrolling down to it (the player: "Make
  it start there without scrolling"); a new plan starts it from the first. The header is as
  wide as the Plan tab's settings (1320 px, centred) on every tab, Steps & map too, with the
  scrollbar's room kept whether a tab scrolls or not, so it stays put (the player: "The header
  width should match the Plan tab, and stay when you switch to Guide or Steps & map").
  Beside the list, a bar with a handle where the step picked is among them all: dragged, or
  the bar clicked, it moves through the steps fast, the list jumping to each, with the level
  there beside the handle while dragged (the player: "add a scrollbar in the steps window so
  you can drag quickly and see where you are"). The handle lights up when it is hovered or
  dragged, not when the pointer is elsewhere on the bar. Each quest step has a link to the
  quest on Wowhead's WoW Forever database by its Skip button, both at the end of the step's
  place line, so they never widen the time's column under a long title. After the place,
  tags say what kind of quest a step is about (`export::Tag`; the player: "Tags on the steps &
  map for dungeon and class quests"): a dungeon's quest (one the Plan tab lists under it), its
  run and the item a boss there is summoned with get the dungeon's name with a diamond (a
  quest in every wing's list gets the wing the route runs it in, else the name the wings share,
  "Dire Maul"); a quest only some classes can take gets the class's name with a ring in its
  colour (the game's class colours). The map draws them the same way: a dungeon quest's marker
  is a diamond, a class quest's has a ring round it, and the legend adds both when the route
  has them; the bar above the map shows the current step's tags too. "Find a quest…" over the
  list finds a quest of the steps shown by name or id, with its tags and a button for each of
  its steps. The steps stay left
  of the map at any width: the page is for desktops (the old phone layout put the map first
  below 900 px).
- **Guide tab** (`src/result.rs`): the plan's name, four figures (predicted time, levels,
  quests, steps), then the guide strings as a grid: a row per guide (Everyone, the character
  alone, or a row per character), a column per part headed by its levels ("Alone" over a split
  group's parts alone), and a copy icon in each cell, ticked once copied (the hover text says
  how to import it). Then where a group that started apart meets, and the files.
- **Steps & map** (`src/result.rs`): the whole window, and the page never scrolls (the player:
  "The steps/map should take up the rest of the page so that scrolling only selects the step,
  no other movement"). Every step with what to do, where, the predicted time, and mobs to kill
  on the way, grouped by predicted level, in a column of at most 560 px; the map fills the rest.
  The step picked sits on a line a quarter down the list, so the steps before it show too, and
  the list has room below its last step so every step can reach the line. The wheel moves one
  step a notch anywhere in the view, over the list and the map alike (a trackpad's worth of
  one, at most one step every 150 ms, so it never skips a step; the player: "make scroll always
  step"); Ctrl + wheel zooms the map. The arrow keys step too, Page Up and Page Down ten, Home
  and End to the ends (not while typing in a field). The view takes the keyboard when it opens
  and whenever a key steps, so the tab's button, or a button clicked last, doesn't light up
  with a focus ring. Clicking a step in the list or on the map
  puts its row on the line. Above the list, "N of M", and for a group, "Steps for" shows
  everyone's steps or one character's: the list and the map leave out the steps only others do
  (each row and map step says who it is for, `export::Row::members`), the levels are that
  character's, and the keys, the wheel and the map's buttons step through that character's
  steps only.
- **Map** (`src/map.rs`), beside the steps: the route as SVG, north up, in world yards, from
  `export::GuideMap`. Lines for the way to each step (running solid, flying dashed, boats
  dotted, hearthing dash-dot), dashed circles for the camps and spots each step worked, and a
  marker where each step ends, coloured by kind (accept, do, turn in, trainer or inn). Under
  it, the continent's map merged by hand where there is one (`maps/continents.json`, from
  `wgm web-data --continent`; docs/data-sources.md#continent-maps), the whole continent at
  once. Else the world map of each zone the guide has steps in (a step ends or works there;
  Blizzard's art, from `wgm web-data --maps`, credited on the map; see
  docs/data-sources.md#zone-map-art). Zones without art are outlined and named instead; the
  art shows its zone's shape and name itself, so outlines would only cut across it. Each
  zone's art paints some of the land around it, so the current step's zone is drawn on top,
  then the zones of the other steps shown, then the rest. Without the art, just the
  outlines.
  Ctrl + wheel to zoom, drag to pan, ± and Fit; a tab per continent or separate map (Forever's Zephras
  Isle) the route visits. It is there to check a generated guide at a glance, without
  loading it in the game.
  - **Following the list** (the default): the map shows the step picked and the next 10
    steps, fading ahead, and glides to keep it in the middle; not every step has to be in view.
    It starts 5500 yards across the map's width (about a zone: Mulgore fills it), whatever the
    map's shape, and keeps the zoom you set while following (Ctrl + wheel, ±, Fit) from step to
    step and continent to continent; the browser keeps it, in yards across, for later plans and
    visits (local storage). It was a square view once, which showed far more across when the
    map became wider than tall (the player: "The default zoom level regressed"). Zooming the whole route ("Show all steps")
    doesn't change it. Fit zooms to the steps ahead around the current one, and a continent's
    tab shows the first step ahead there at that zoom.
  - **The current step** stands out: a bar above the map with its number and what to do, and
    ◀ ▶ to step back and forth; on the map, a pulsing ring, bright lines and areas, and its
    number and name beside it; in the list, a tinted row with a bar and its number in colour.
  - **Show all steps** (in the map's toolbar): the whole route at once (the spaghetti), with the clicked or hovered
    step highlighted; "Follow the list" goes back.
- **Your character:** paste the string from the addon (`/wgm`, Copy my character) into a
  card; the page plans from where you are, with race, class and progress from it.
- **Skipping quests:** each quest step has a Skip button: the quest is never planned (and
  abandoned if it's in your log) from the next Plan; the button says "Skipped" (click again to
  take it back) and the Plan tab counts the skips waiting for Plan. On the Plan tab, the
  Skipped quests panel has a search box ("Skip a quest…"): two letters or more of a name, or
  a quest id, list
  up to eight quests the group could be planned (its faction and classes, no profession, PvP or
  raid quests, none skipped or done by every pasted character), the guide's own first and
  tagged "in the guide", each with its level, the zone it starts in and a link to Wowhead's
  WoW Forever database. Arrows and Enter, or a click, skip one. Skipped quests are pills (with
  the level when another quest has the name, and the Wowhead link) whose cross takes them
  back. Neither re-plans: the Plan bar says when the skipped quests have changed since the
  guide was planned. Kept in the browser (`wgm.skip`), and in the guides: each guide string
  lists the quests it was planned without (`-- WoWGuideMaker skipped: …` after its build
  line), the addon hands them back with the character string, and a page without skipped
  quests (after Reset, or in another browser) takes a pasted character's (the player: "Save
  skipped quests in exports so we don't have to reenter them if we reset the web"). A page
  with its own keeps them.
- **Kept in the browser** (`src/kept.rs`): the settings, the pasted characters, the tab and
  step you were at and the guide parts copied, in local storage (`wgm.*`); the guide itself,
  several megabytes for a long one, in IndexedDB (database `wowguidemaker`, store `kept`),
  stamped with the page's version. The page opens as you left it. A guide planned with another
  version (another release, or other sources: `WGM_BUILD_ID`) is still shown, with a notice
  under the header, "Planned with an older version" (its commit and when), and Plan again; one
  that version can't read leaves only the notice. **Reset** (the header) asks "Start over?",
  then clears it all.
- **Version:** the page shows the commit it was built from (`build.rs` sets `WGM_BUILD`; a
  `+` means uncommitted changes), and stamps it into the guide strings it makes, as
  `-- WoWGuideMaker web app <commit>` after `#version`. Guides from the page are named with
  it instead of `v1`: "Tauren Hunter 1-16 (from level 11) b9d50ff".
- **Releases** (`wgm release`, docs/distribution.md): every file fetched by its content's name,
  and "New version: reload" in the header when the server has a newer release; "Get the addon"
  on the Characters panel, and a warning on a card copied with an older addon. A card of
  level 10 or more with no flight paths recorded (by the addon or by OpenMap) says "No flight
  paths: open a flight master, then copy again" (the addon records them when a flight map
  opens; without them the plan walks). The worker reads pasted characters through
  `sim::resolved`: OpenMap's flight points by id, and of the bags and bank only what a plan
  counts on, which is all a share link carries of them.
- **Copy report** (the header): one string for the developer with the page's version, the
  settings, the characters as pasted (with the addon's log), the plan and any error; `wgm
  report` reads it.
- **Guide strings for the game** (the Guide tab's grid): each a string for the addon (right-click
  its minimap button, Ctrl+V), which hands it to RestedXP. No files. A long guide (over 250
  steps) is in parts, each a RestedXP guide leading to the next, a column each ("Copy part 2 of
  9: levels 14–19" to screen readers): import them one at a time, later parts when you get to
  them. A group gets one guide for everyone (one row, to import in each character's game), or,
  when two characters can't be told apart (or for a split group's parts alone), a row per
  character ("Copy Hunter 2's guide"). A split group's guides alone lead on to one guide
  together for everyone, a cell across every row (see docs/groups.md).
- **Files** (the Guide tab): Markdown, and the RestedXP addon as a stored (uncompressed) zip
  written by `export::zip`.
- **Share** (the Guide tab, `src/share.rs`; the player: "If two people want to run together it
  would be nice if they could see the map etc."): Copy link copies a link to the page whose
  part after `#` (never sent to the server) is a share code: the form, the pasted characters
  as planning reads them (no event log, money or realm), the route's steps (a split group's
  each alone and together, with the meetings tried) and the page's version. Opening it, the
  worker replays the route through the simulator (`planning::replay`, `Ask::Replay`), nothing
  planned, in about half a second: the same guide, map and steps, its characters (kept as
  `WGM1P:` strings) and settings on the Plan tab, Steps & map open on everyone's steps. A page holding a guide or characters of its own
  asks first ("Open the shared guide?", Open or Keep mine); the same guide opens at once. A
  page of another version replays too, noted "times may differ slightly"; a step that no
  longer runs (a quest taken out of the data) says which, with "Plan it here", which plans
  from the same settings. The panel shows the link's length: past Discord's 2,000 characters
  it says to send the text file instead, `<guide>.txt`, the link and how to open it. **Open
  shared** (the header) takes a pasted link or the text file. About 590 characters for a
  1-10, 1,270 for a 1-20, 1,690 for a pair 1-20, 1,920 for a pair starting apart to 12,
  1,230 for a pasted level 20 to 24, 3,160 for a 1-40.

## Sizes

- `dataset.cbor` (the worker's): 6.8 MB, about 1.4 MB gzipped, without the navigation
  graphs; 82.3 MB with all three (`wgm web-data --navigation`). `wgm upload` sends it
  gzipped (about 40 MB).
- `page.cbor` (the page's): always without the graphs, so 6.8 MB.
- The app: about 1.9 MB of WebAssembly for the page, and 1.7 MB for the worker.

## Not yet

- Starting areas other than Northshire and Camp Narache are Classic's **(verify)**; Forever's
  Skyborne races aren't offered yet.
