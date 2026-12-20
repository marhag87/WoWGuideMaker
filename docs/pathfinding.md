# Pathfinding

Status: **in progress, top priority** (decided 2026-11-26). Steps 1 to 3 are built for
Kalimdor, the Eastern Kingdoms and Zephras Isle: `crates/terrain`, `wgm terrain`, and routing
over the graphs in `travel`. Travel goes over a map's navigation graph where the dataset has
one, and falls back to straight lines through the hand-made enclosures elsewhere. See "Steps"
for what is left.

## Why

Before the navigation graph, travel was a hub network (flights, boats, zeppelins) with
straight-line running between places, stretched by a winding factor, plus hand-made enclosures
(Red Cloud Mesa, Thunder Bluff's elevators). It knew nothing about water, cliffs, mountains,
caves or floors, so routes and times were wrong wherever the straight line was:

- **Water:** from Ratchet the guide pointed straight across the bay to Durotar. Swimming is
  slower than running, and a Tauren loses the Plainsrunning speed ramp.
- **Cliffs and mountains:** mesas, Thousand Needles, the walls between zones. A zone entrance
  can mean going far south and back north for a quest that looks close.
- **Caves and floors:** Ceasing Operations' target is deep in a cave on another level; the
  Venture Co. mine has one entrance.

This changes which quests are worth doing, not just how long the guide says they take, so it
comes before other planner work.

## Decision

1. **Primary: navigation data built from the game client's own map data.** We read the
   terrain, water and buildings of each continent from the installed Forever client, and
   build our own navigation data from them.
2. **Backup: hand-made touch-ups,** for what the extraction gets wrong or can't see:
   enclosures as today, plus blocked areas, forced paths and entrances. Committed, small.
3. **Backup: logged movement.** The addon records where players actually walk and swim. It
   checks the navigation data, finds spots it gets wrong, and calibrates speeds.

**Licensing.** The client's map data is Blizzard's and stays on the machine that reads it: it
is never committed or hosted. The navigation data we build from it (which cells can be walked,
what water costs, where entrances are) is our own derived work **(verify)**: check that
shipping data derived from the client's terrain is acceptable before the first public release,
as for Wowhead's numbers. It ships inside the dataset like the rest of
the imported data (`out/dataset.ron`, the web app's `dataset.cbor`), neither of which is in
git. Small test fixtures are hand-made.

## What the client gives us

Forever is the product `wowf` (client 1.60.1.71139) in the Battle.net storage (`Data/` next
to the `_forever_` folder; CASC: `.idx` indexes, `data.NNN` archives, BLTE-encoded files,
looked up by FileDataID through the root and encoding manifests).

Per continent (map 0 Eastern Kingdoms, map 1 Kalimdor):

- **WDT:** which of the 64 × 64 tiles exist (533⅓ yards each) and their files' FileDataIDs.
- **ADT tiles:** terrain heights (16 × 16 chunks per tile, 9 × 9 + 8 × 8 height points per
  chunk: a point every ~4.2 yards), holes in the terrain (cave mouths), and liquids (`MH2O`:
  water level and type per chunk cell, so depth = water level − ground).
- **WMO:** buildings and caves, placed on the tiles: collision geometry, with indoor/outdoor
  flags per group. Cave entrances are where outdoor ground meets an indoor group.
- **M2 doodads:** trees, rocks and fences. Those with collision are read with the rest and
  block the walk grid (step 2); models without collision don't.

Forever's own changes (new Skyborne areas, changed terrain) come with the client, which is
the point of reading it rather than another version's data.

What reading it showed (client 1.60.1.71139):

- **The storage is shared.** One Battle.net `Data/` folder holds every installed product
  (`wow`, `wow_classic`, `wowf`, …); `.build.info` names each product's build config, and
  the `.idx` indexes cover them all. We read the `enUS` locale.
- **The WDTs have no names.** The root manifest no longer lists paths for map files, so
  the continents' WDTs are looked up by FileDataID: Kalimdor 782779, Eastern Kingdoms
  (`Azeroth`) 775971, the same as in the other clients. Each WDT's `MAID` chunk gives its
  tiles' FileDataIDs. Kalimdor has 988 tiles, the Eastern Kingdoms 736; all of them decode.
- **Root ADTs are the split format:** heights (`MCVT`), holes and `MH2O` in the root file;
  textures and object placements (WMOs, doodads) in `_tex0` and `_obj0`/`_obj1`.
- **Liquid types are Forever's own ids,** not Classic's 1–4: around Ratchet the sea is type
  1250 and the Southfury River 1240, and Kalimdor has about 200 type/object pairs in all.
  Every layer on both continents names a liquid object (42 for the sea) instead of a vertex
  format, and an object's format lives in the client's database tables, which we don't read
  yet. Every vertex format but depth-only starts with the surface heights, so we take those
  when they fit the layer's min and max level, and treat the surface as flat otherwise. All
  276 sloped layers on Kalimdor get their heights this way. Telling water from magma and
  slime needs `LiquidType` from the database tables (an open question below).
- **Waterfalls aren't liquid.** The Southfury River sits at 17.8 yards and stops where its
  mouth drops to the sea; the slope between has no liquid layer. Fine for walking; a swim
  across a river mouth has to be found from the levels on either side.

## Pipeline

```
client (CASC) ──terrain crate──▶ walk grid per continent ──▶ travel graph ──▶ dataset
                                     ▲          ▲
                    touch-ups (RON) ─┘          └─ logged movement (checks, calibration)
```

1. **Read the client** (new I/O crate `terrain`; `wgm terrain` in the CLI). Open the local
   CASC storage, find each continent's WDT and tiles, decode heights, holes, liquids and WMO
   placements. Our own CASC reader (`terrain::casc`): the format is well documented and we
   only need to read local files.
2. **Walk grid** (fine, about a yard per cell, built offline). Per cell: ground height, water
   depth, and whether it can be walked. A cell is blocked when the ground is too steep, or
   sits under or inside WMO collision outdoors. Neighbouring cells connect when the height step
   between them can be walked (up and down differ: you can drop off a ledge you can't climb).
   Deep water connects at swim speed. Every floor with room over it is a surface of its own
   (a building's floors, a cave's under the terrain), joined to the ground at entrances.
3. **Travel graph** (what ships). The fine grid is too big for the browser and too slow to
   search for every leg the planner tries. It is coarsened into regions with portal points
   between them, hierarchical path search in the style of HPA*. Shortest paths over it give
   times and waypoints. Legs whose straight line crosses only open land keep the fast
   straight-line estimate. Target: a few MB per continent, compressed.
4. **Touch-ups** (`data/forever/`, hand-made, committed): blocked polygons, forced waypoints,
   entrances, elevators and other connections the geometry can't show. Today's enclosures
   become one kind of touch-up.
5. **Travel crate** (pure, WASM): route over the graph with run, swim and ramp speeds, flights
   and transports as today. Ways are cached per pair of sample spots, since the planner asks
   the same legs again and again.

## In the guide

- **Passages get markers, turns don't.** A walk gets a `.goto` of its own where it boards an
  elevator and where it crosses into another zone ("Out of Undercity into Tirisfal Glades"),
  not at its turns: "We were a bit overzealous with the travel waypoints. It would be enough
  with "take elevator", "take zeppelin", "enter city", "exit city", "enter cave", "exit cave"
  etc." (see [planner.md](planner.md), the RestedXP guide).
- **Cave and building entrances get markers** (still to do: the graph doesn't know what is
  indoors yet): "Enter the cave" at the entrance, then the target inside. Leaving goes back
  the same way.
- **Swims say so** (still to do): "Swim across the river here" on a short crossing that beats
  the long way round.
- The elevator and zone-border steps are in the RestedXP guide only. Markdown and the web page
  show each step's place (or its camps), and the web map draws the way walked.
- **The way drawn in game: tried, set aside** (2026-12-04, to revisit later). Commit 0783ff4
  wrote each step's stretch of the walk as RestedXP's `.line` (its own guides draw patrols
  with it), on every zone map the walk crosses; reverted after. RestedXP draws lines only for
  the active step, only on the world map, and at a fixed frame level (2010) that OpenMap's
  stitched art covers, so the player saw none. It also about doubled a guide (the Tauren
  Hunter 1-60 from 88 to about 170 KB compressed). Next time: our addon drawing the active
  step's walk itself, above OpenMap's art and on the minimap too.

## Logged movement (backup)

Planned (step 7): the addon records the position every couple of seconds while playing, with
flags: swimming, indoors, mounted, on a flight. Today only the path-check addon
(`WoWGuideMakerPath`) records positions, once a second during a check run, flagged swimming,
falling and mounted, and `wgm terrain track` compares them with the walk grid. Logging all play
would be cheap and useful:

- compare walked paths and times with what the navigation data predicts, and flag big gaps;
- find blocked spots and shortcuts the extraction missed, as candidate touch-ups;
- calibrate run, swim and Plainsrunning speeds, and remove the winding factor where real
  paths are known.

It goes into the character string and the SavedVariables like the event log, trimmed to recent
play.

## Steps

1. **Read the client.** ✅ Open CASC for `wowf`, list Kalimdor's tiles, decode one tile's
   heights and water. Done when the Ratchet tile's water and shore come out right.
   - `crates/terrain`: `casc` (build info, indexes, BLTE, encoding table, root manifest),
     `wdt` (tile list), `adt` (heights, holes, liquids; ground and water level at any
     point, interpolated the way the client draws it), `coords` (tiles, chunks and world
     coordinates).
   - `wgm terrain tiles` lists a continent's tiles (`--decode` decodes them all and counts
     liquids); `wgm terrain tile` prints a tile's summary, samples points (`--point x,y`),
     dumps chunks, and draws it as text or a PNG.
   - Ratchet's tile (`39_33`): the town is dry at ~11 yards, the pier stands over 18 yards of
     sea, the bay east of it is ~50 yards deep, Durotar's shore across the bay is dry,
     and the Southfury River runs into the bay from the north. The chunk headers' own
     positions agree with ours. `crates/terrain/tests/client_real.rs` checks this when
     `WGM_CLIENT` is set (ignored tests: `-- --ignored`).
2. **Walk grid for Kalimdor,** terrain and water only. Done when Ratchet to Sen'jin goes round
   by land or crosses the river where it's narrow, and Red Cloud Mesa needs no enclosure.
   ✅ Done (walked in game; Thunder Bluff's elevators came later, as links on the graph):
   - `terrain::grid`: 512 × 512 cells per tile (~1.04 yards), built as a search reaches
     them (a route across Ratchet and Durotar takes 3–4 s, seven to nine tiles). Moves
     between the 8 neighbours: up a rise no steeper than `max_slope` (55°), down a drop of
     at most `max_drop` (4 yards a cell) or into deep water from any height, swimming
     in water at least `swim_depth` (1.5 yards) deep, and out of it where the bank is a
     walkable rise. A surface is **steep** where the ground right at the cell's centre, or the
     model triangle forming it, is steeper than `max_slope`: steep surfaces are only slid
     down, or climbed by a ledge no higher than a `jump` (1.5 yards) onto them or off them.
     From steep ground to higher steep ground only along a crease (a gully's floor: lower
     than the ground on both sides, one or two cells away) no steeper than `crease_slope`
     (40°): a face isn't climbed jump after jump. Sampling steepness a quarter cell around the
     centre, or rasterizing the terrain's own triangles (as for models), was tried and
     matched the walked runs worse.
   - **Preferences, not just time:** `climb_cost` (0.3 s per yard climbed) and `steep_cost`
     (0.5 s per move on or onto steep ground) make paths go round hills and avoid jumps and
     slides unless going over saves a lot, as players do. Reported times leave them out
     (`WalkRules::plain`), and so does the track check, which asks what can be done.
   - **Straightened paths:** after the search, any stretch where a straight line can be
     walked at no more than the path's own cost replaces the 8-direction staircase (found by
     doubling, then halving, the reach from each corner). Lengths and times run along the
     lines. Run 7 yards/s, swim
     4.72. Holes have no ground (a model's floor may fill them).
   - The rules come from walking: 50° rejected climbs onto Durotar that were walked; from 55°
     they pass and the chute at Durotar 48.2, 70.2 (a 66° ledge about 2.5 yards high, "taller
     than my character") stays blocked. 55° is the lowest limit the walks allow (verify
     between 55° and 60°).
   - `terrain::path`: A* over the grid, and the path as waypoints (Ramer-Douglas-Peucker, 3
     yards) with the steepest rise and fall on each leg.
   - `wgm terrain path --from x,y --to x,y` prints a route; `--png` draws it on the terrain,
     `--maps zones --dataset out/dataset.ron --overlay <name>` on the zone maps it crosses.
   - `wgm terrain addon` plans the routes in `data/forever/path-checks.ron` for the
     WoWGuideMakerPath addon (`addon/WoWGuideMakerPath`), which shows the way in game and
     records where the player actually went.
   - Walked in game: Ratchet to Sen'jin works (round by land, over the river's end, with
     jumps up 41–49° slopes onto Durotar). The way back doesn't: the grid crosses a dry dip
     below the river's end that is really the waterfall (a model, not terrain water), and in
     game you go by the Hidden Path (Durotar 41.4, 73.5) and jump into the water.
   - Red Cloud Mesa, terrain only: the grid goes straight down the north face (40–50°) and
     back up it. With models (below) both ways go by the ramp at Antur Fallow and the road,
     187 s against the 160 s measured with Plainsrunning: no enclosure needed. Confirmed in
     game: a large fence (a model) runs along the north edge, and the ramp is the only way.
   - **Models, pulled forward from step 5.** Walking route 1 with the addon ran into rock walls
     in Durotar's gullies on flat terrain: the rocks are M2 models, and Durotar's canyons are
     built from them. And models are also walked on (docks, bridges, Aldrassil's ramp). So
     the grid reads every tile's placements (`_obj0`: `MDDF` for M2s, `MODF` for WMOs, by
     FileDataID), each model's collision mesh (M2: the header's collision triangles; WMO:
     each group's triangles flagged collision, or rendered and not detail), places them
     (scale, rotation `Rz·Ry·Rx` of the stored degrees, position), and rasterizes them with
     the terrain into solid spans per cell, as Recast does (`terrain::voxel`). Each span top
     with 2 yards of headroom is a surface; a cell can have several (the seabed and the dock
     over it). Moves go between surfaces of neighbouring cells under the same rules, with
     headroom. Ratchet's pier and buildings come out right. `wgm terrain path --terrain-only`
     leaves the models out; `wgm terrain tile --objects 40 --point x,y` lists the models near
     a point, and `wgm terrain model <FileDataID>` prints one's collision mesh.
   - Not read yet: WMO doodads (furniture and props inside buildings), WMO liquids (cave
     pools), and models without collision. The Southfury's waterfall (7545278) is one of
     those, so the grid still walks the dip below the river's end.
   - A point without a height (all quest data) stands on its cell's lowest surface that
     can be stood on (not steep, not under deep water): the ground beside a tent, the pier
     over the sea; else in the water there; else in the nearest cell within two that has
     either (a player beside a rock can be in a cell the rock fills). Zeppelin and airship
     docks and NPC teleports' spots are the exception: they're boarded from high up, or stood
     on a ledge (see the graph's anchors, step 3).
   - **Recorded runs** (`wgm terrain track`): the addon saves each run's positions every
     second; the command checks every step against the grid (is there a way no more than
     twice as long?) and draws the track, the grid's path and the disagreements on the zone
     maps. Mounting and Plainsrunning don't skew it: it compares distances. With 2-yard
     cells the first three runs (Ratchet to Sen'jin twice, back once) disagreed at two narrow
     spots on the way back: the Hidden Path (Durotar 41.2, 72.8) is a ledge about 2 yards
     wide cut into a steep hillside, which 2-yard cells couldn't tell from the chute. With
     1-yard cells only the Hidden Path step is left, and there the grid finds a 25-yard way
     for 7 yards walked (110 before). Half-yard cells are the next step if more ledges show
     up (TrinityCore's navmesh for WoW uses about a quarter of a yard).
   - Run 4 (Ratchet to Sen'jin) found the chute's west side impassable too ("not passable"
     at Durotar 48.2, 70.4) and went round to the north; with the crease rule the grid goes
     round there as well. Runs 1, 3 and 4 agree with the grid at every step; run 2 (the way
     back) at all but the Hidden Path and one step in a gully near it.
   - Walked feedback (2026-11-27): the paths worked but zig-zagged, and went over hills with
     odd jumps a player would run round; hence the preferences and the straightening.
   - Runs 5 and 6 (Sen'jin to Ratchet and back, following the straightened paths): the grid
     has a way for every step, and the tracks lie on the planned paths. 1,435 and 1,415
     yards in 164 s and 172 s on foot; with Plainsrunning the travel model's ramp gives about
     156 s and 155 s.
3. **Travel graph and routing** in `travel`, used by the simulator. Real routes replace
   straight lines; check plan times and planning speed against today.
   ✅ Done for Kalimdor, the Eastern Kingdoms and Zephras Isle:
   - **The graph** (`model::navigation::NavGraph`, built by `terrain::navgraph`, HPA*
     style): clusters of 256 × 256 cells (half a tile, ~267 yards). Along each border between
     neighbouring clusters, runs of cells that connect the same pair of surfaces, in one
     connected part of their cluster on each side, are openings. Within a run, stretches
     that cross the same ways (both, one way down, one way up) each get a portal pair, on the
     crossing nearest the stretch's middle, joined by the step across; one-way stretches of
     up to 8 cells beside a two-way one join it, and pieces are at most 128 cells. Crossings
     into a part of fewer than 16 cells (a cell up a steep face, a rock top) get none.
     - Before, a run went on as long as the layer numbers matched, and the middle cell's
       steps stood for all of it: the climb onto the Venture Co. camp's shelf in Mulgore is a
       one-way crossing up inside a run that only went down there, so the graph went round
       by the south, 2,880 yards against the walk grid's 1,814, past the planner's search
       limit, which drew that run straight. Now 1,823 yards.
     - A portal for every change of ways made Kalimdor's graph 132 MB (from 37): on slopes
       the crossings flip between both ways and one way from cell to cell. Joining short
       one-way stretches brings 16 tiles of Stonetalon from 3.2 to 1.1 MB; at 32 cells the
       Venture Co. climb is lost again, at 16 it isn't, so 8 leaves a margin.
   - **Within a cluster,** a search from every portal over its cells (forward, and backward over the moves in reverse) gives the
     edges to the cluster's other portals and the costs to and from 8 × 8 sample spots (the
     standable surface nearest each block's centre), so a point is located without the walk
     grid. A spot is on ground joined to the cluster's portals where its block has any: the
     standable surface nearest a block's centre can be a roof or a rock top cut off from
     the rest, and Bloodhoof's was, so the graph had no way from Bloodhoof to Red Cloud Mesa
     and the planner, falling back to a straight line, sent a level 6 character back up the
     mesa for wolves. A point whose own spot is cut off uses the nearest one that isn't.
     A spot cut off one way from the rest of the graph also gives way, to one beside it
     (same part of the cluster, within 80 yards): one that leads back into a main part of
     the graph (at least 64 nodes that all reach each other: Kalimdor, Teldrassil) while
     nothing there reaches it, or the other way round. Fizsprocket stands in the Venture
     Co. mine, and the spot over it was a ledge only dropped onto, so the Crossroads had no
     way there and the map drew a line over the mountains; now 2,328 yards. Cut off both
     ways (Thunder Bluff's top, joined by elevators) keeps its spot. Cave interiors (Fel
     Rock, the mine) were rough at first, the way going to ground beside them; since the
     terrain is a sheet with floors under it (see "Floors under the terrain and elevators"),
     cave floors are on the graph.
     Costs and lengths are yards at running speed (a swum yard counts 1.48); costs add the
     preferences, lengths don't.
   - Kalimdor: 988 tiles, 3,952 clusters, 87,966 nodes, 991,884 edges; 58.8 MB as bytes
     with the edges' shapes, in 25 minutes (`wgm terrain graph --client ... --out
     out/kalimdor.nav`); the web dataset with it is 65.9 MB. Before the openings followed
     the ways they cross: 63,194 nodes, 634,441 edges, 37.4 MB. Ratchet to Sen'jin is now
     1,368 yards (walk grid 1,414; before 1,598), the Venture Co. camp 1,823 (1,814; before
     2,880). Narrower openings (64, 32 cells) had shortened Ratchet to Sen'jin only to 1,561
     and 1,533 yards for 1.4 and 2.7 times the size, so 128 stays.
   - Eastern Kingdoms (`--map Azeroth --map-id 0`): 736 tiles, 2,944 clusters, 60,229
     nodes, 758,925 edges; 42.6 MB, in 24 minutes. Northshire Abbey to Goldshire is 571
     yards (walk grid 592). Against the walk grid over 40 NPC pairs: a median 1.00 times
     (quartiles 0.97 and 1.12), one pair 2.2 times. Plans 1-10, no graph → with both graphs:
     Human Warrior 2:22:58 → 2:11:36, Dwarf Hunter 2:43:38 → 2:24:07, Undead Mage 2:43:10 →
     2:50:35. The Undead route itself takes 14 minutes longer over the graph, nearly all in
     the camps of The Mills Overrun and Rattling the Rattlecages (fenced yards; the trips to
     and from them agree with the walk grid): to check in game. With both graphs the web
     dataset is 108.5 MB (42.5 MB gzipped), too much to load as it is (see the binary format
     below: 52.9 MB).
   - Zephras Isle (Forever's own continent, map 2991, `--map Zephras --map-id 2991`): the
     client no longer names map folders, so `wgm terrain maps` lists every WDT (files of a
     WDT's size, from the encoding table's sizes, that parse as one) with where its tiles
     are; the one whose tiles cover the isle's zones and hold its ground (a floating island,
     606 to 835 yards up) is FileDataID 7198644. Two others over the same area are flat
     and empty. 72 tiles, 112 clusters with ground, 3,816 nodes, 24,588 edges; 1.8 MB, in
     48 seconds. Against the walk grid over 24 NPC pairs: a median 1.01 times (quartiles
     0.97 and 1.05); the walk grid has no way for 16 more, mostly from points on platforms
     and buildings it can't leave. Between the two airship docks: 627 yards (straight
     462). No 1-20 plan tried (Tauren, Human, Dwarf, Undead) does quests there; routes
     change airships there.
   - **Docks up high (anchors):** zeppelins and airships stop in the air beside a tower's top
     or a platform, and the docks (OpenMap's, from the game's tables) have no height. On the
     lowest surface, routes ended on the ground below: Mulgore's airship stops off a platform
     at 192 yards over a valley at 96, so the way from the Wildmane well ran along the valley
     to the foot of the cliff, while in game the platform is reached from the plateau. Nothing
     we read has the height (the client's transport paths do, but this client's TaxiPathNode
     isn't at its usual FileDataID). So the geometry decides (`navgraph::anchor_boarding`):
     a zeppelin or airship is boarded from the highest floor raised over other ground (a
     surface with another below it in its cell, so a tower's top or a platform, never a hill)
     within 20 yards of where it stops, that can be stood on and is joined both ways,
     through its cluster's portals, to a main part of the graph (not a roof on its own, nor a
     piece of a tower cut off from the rest; joined to any portal wasn't enough: Durotar's
     tower has a floor at 37 yards whose portals lead only into more of the tower). Its spot
     becomes the graph's **anchor** for the dock: a cluster keeps a list of places (x, y) with
     a spot of their own after its block spots (`NavCluster::anchors`), in the cluster the
     floor is in (Mulgore's stop is 2 yards south of a cluster's edge and its platform north
     of it), with costs to and from the portals worked out over the cluster's cells like a
     sample spot's. `travel` locates a point within a yard of an anchor's place at its spot.
     `wgm terrain docks --client ... --navigation <graph> --dataset <dataset>` adds them, a
     few seconds a continent, before `terrain attach`. Anchors came with the graph format
     `WGMNAV4` (after each cluster's samples; older graphs still read, with none).
     - Results (2026-11-28): Mulgore's airship boards at 192 (96 above the valley), Durotar's
       zeppelins at 54 and 56 (30 to 33 above the ground), Grom'gol's at 32 and 34, Zephras
       Isle's airships at 645 and 664 (the isle floats over ground far below). From the
       Wildmane well to Mulgore's airship the way is now 927 yards up to the platform (the
       walk grid's: 783) instead of 619 to the valley floor below it.
     - Tirisfal's tower top (about 97 to 101 yards) wasn't reached until a border was crossed
       on each floor (see "Floors under the terrain and elevators"): the tower stands on a
       border between clusters and its spiral ramp crosses it again and again. Alterac's
       airship platform (110 yards) is reached since then too.
     - The way up to Mulgore's platform goes round the ridge's south face, climbing 100 to
       188 yards at about 40° **(verify in game)**; the road round by the north is the way
       you'd take, so the climb may be steeper than it looks to the grid.
     - **NPC teleports' spots** (2026-12-03) get anchors too, on the one floor of their own
       cell (`navgraph::anchor_standing`; none where the cell has two). Sanath Lim-yo's
       teleport puts you on a ledge at 227 yards up Archmage Xylem's tower, which no walk
       reaches: a spot only dropped from. Unanchored, `travel` let the nearest spot the rest
       of the graph reaches stand in for it, at the foot of the cliff in the same cluster, and
       the cluster's straight-across shortcut (same part, joined by a move either way) then
       climbed from there to Xylem: plans walked up instead of asking Sanath. `terrain
       docks` anchors where each teleport's NPC stands and where it puts you; a rebuilt
       area's anchors with no floor to board from are put back the same way.
     - **Spawns over stacked floors** (2026-12-04): a block's spot stands on one floor, the
       lowest of a cell's where they tie, and QuestieDB's spawns have no height, so a place
       over a cave under another cave took the lower one. Broodmother Valraxx's spawn has
       floors at 102, 120, 198.6, 212, 215 and 230 yards; the graph took 102, a cave entered
       150 yards to the south-west, while she is level with her brood at about 198 (the
       player: "The broodmother was in the wrong place, there are probably two caves in
       different z levels", then "Level with the spiders"). No rule finds the floor by itself:
       the floor neighbours stand on would put Undercity's NPCs on the ruins above. So the
       floor seen in game is data, `data/forever/floors.ron` (docs/data-sources.md#floors),
       and `terrain docks` anchors each place there on the floor nearest its height
       (`navgraph::anchor_floor`, joined both ways to a main part of the graph); a rebuilt
       area's anchors in the file are put back on theirs. From Muln Earthfury the way to her
       is now 673 yards east along the brood's level, not 860 round to the cave below.
     - **Every spawn on its own floor** (2026-12-20): a place takes its block's spot, the floor
       nearest the block's centre, and that one floor stands for the whole block, 33 yards a
       side. In the Burning Blade Coven (Durotar's Valley of Trials) the centre of Yarrog
       Baneshadow's block is in the hill's rock, so its spot was on the hill at 121 yards, 60
       over his floor at 62. Ways to him went round the hill to its north side and over the
       top: 1,706 yards from Thazz'ril's Pick, 62 yards away in the same cave. RestedXP's
       guide, timed by `wgm rxp`, took 4:04 for that step. Now `terrain docks` puts every
       NPC's and object's spawn on its own floor (`navgraph::anchor_places`): the lowest of
       its cell's that can be stood on and is joined both ways to the continent's network
       (`NavGraph::largest_reach`), else the lowest of the nearest cell's within two; where
       none is, the same joined to an island's own network (`NavGraph::network_reach`, each
       piece's largest part: Teldrassil's). That is the walk grid's rule for a point without a
       height, with "joined" added. Not to any main part (`main_reach`, every part of 64 nodes
       or more): under Stormwind's streets is a space of its own, big enough to count, that
       the city drops into and no way leads out of. The first build put the city's people
       there, and the reach test found 73 of its quest givers reached with no way back. The pick's own cell is the rock: a steep
       face, a hollow over the cave's roof that nothing reaches, and the hill. So the pick
       stands on the cave floor a yard east. The place gets an anchor there when its block's
       spot is on other ground (another part of the cluster), or a walk either way within the
       cluster more than 15 yards (`SPOT_SLACK`) past half again the straight way. Yarrog's
       way from the pick is now 218 yards; the walk grid's is 179. Spawns over Orgrimmar's
       void stay on the streets: the void is only dropped into, not joined both ways. The
       floors file still decides where the lowest floor is the wrong one (Valraxx's), and
       docks' and teleports' anchors win over a spawn's. A partial rebuild (`terrain graph
       --into`) anchors the spawns in its clusters again, so it now needs `--dataset`. In the
       coven's 20 clusters 70 of 945 spawns got an anchor. On the continents: Kalimdor 3,702
       of 40,434 spawns (1,890 with no floor near joined to the graph keep their block's
       spot), the Eastern Kingdoms 4,618 of 44,003 (2,030), Zephras Isle 206 of 4,430 (185);
       each graph about 1% bigger (Kalimdor 40.3 to 40.6 MB), `terrain docks` 12 and 10
       minutes with the walk grids built anew (10 and 9 read back from the cache). The graph format is unchanged: they are anchors
       like the docks'.
       - Orc Rogue 1-12, planned over the graphs: level 6 at 49:29 (1:04:05 before), the
         medallion and the pick now fetched in one visit; level 12 at 3:44:40 (3:45:38).
         Tauren Hunter 1-12: 3:36:29 (3:49:47). RestedXP's Orc guide in `wgm rxp`: the
         medallion's step 2:49 (5:47), but the way out to Razor Hill is now the cave's,
         1,448 yards with 12 fights where the passage leaves no way round the Burning Blade
         (600 over the hill before), so its level 6 comes at 58:04 (56:20).
   - **In the dataset:** `Dataset::navigation`, one graph per map behind an `Rc` (the
     networks share it and its cache), serialized as one binary block (base64 in RON).
     `wgm terrain attach --dataset ... --navigation out/kalimdor.nav` adds it.
   - **The binary format** (now `WGMNAV10`, which ends with the spawns that have no way
     round them, see "Mobs with no way round"; `WGMNAV9`'s links carry what lets one through
     a wall: a locked door's key or a faction's standing; `WGMNAV1` to `WGMNAV9` still read, a
     `WGMNAV8` link's key as a key, and `wgm terrain recode` rewrites an old file without building
     it again). Clusters come first, so an
     edge names its target by its place in the cluster's portals (one byte, mostly); edge
     lengths are quarter yards and costs the quarter yards above the length, as LEB128
     numbers. A sample spot stores which portals it reaches and is reached from as bit
     masks, then only those costs, in 2-yard steps: the cost there as steps above the
     straight line to the portal (worked out with `sqrt`, exactly rounded on every
     platform, so the CLI and the browser read the same numbers), the cost back as steps
     above the cost there. Shape points are 8-bit fractions of the cluster (a yard; they're
     only drawn), and an edge whose edge back is as long, with as many points, uses its
     shape reversed. Reading it back and writing it again gives the same bytes. Kalimdor 58.8
     → 25.8 MB, Eastern Kingdoms 42.6 → 19.3 MB, Zephras Isle 1.8 → 0.7 MB; the web dataset
     with all three 108.5 → 52.9 MB (42.5 → 25.2 MB gzipped). Routes stay within a yard
     (Venture Co. camp 1,823 → 1,822), and replayed routes within seconds. Of Kalimdor's
     25.8 MB, shapes are 9 MB, sample costs 8 and edges 5: letting an edge share a shape
     with an edge back within 2% of its length saved only 0.5 MB more.
   - **Routing** (`travel`, pure): a point's sample spot, then A* over the portals from the
     spot's portals to the goal spot's; for two points in the same connected part of one
     cluster, the straight line (×1.1, or an open cluster's own factor) when that is cheaper.
     Ways between spots are cached (in the graph, shared by every
     network), with the portals they turn at; one not found holds only up to the limit it
     was searched with. Ends on different islands of the graph (union-find, worked out once)
     have no way at once. `Network::run_time` uses the graph wherever it covers both ends,
     searching as far as it takes, and falls back to the straight line × winding through the
     enclosures otherwise, or where the graph finds no way. Through an enclosure's exits, each
     piece between them still goes over the graph where it has a way: from Thunder Bluff's
     elevator to the Barrens' harpies was one straight line over the mountains, as the whole
     run had no way (the bluff's top isn't joined). Picking a query's nearest hubs measures
     running time only to the 12 nearest by straight line.
   - **No straight lines** (2026-11-29). The player, of Blackfathom Deeps now: "there is a
     straight path from Stonetalon to Ashenvale. There should never be straight paths, if
     there is I would consider it a bug, not just for this plan". Two limits drew them:
     runs over 2,500 yards in a straight line weren't searched at all (Sun Rock Retreat to
     Zoram'gar Outpost, 2,550 yards; 3,676 over the graph), and searches gave up past 4 times
     the straight line plus 500 yards of cost (Skull Rock's medallion, 62 yards off and 1,706
     round by the cave's mouth; Sharing the Land, 789 and 6,464). Every one had a way. Now
     the search has no limit. A run over 2,500 yards (to or from a hub, or all the way) first
     counts at its floor, 0.8 of its straight line at full speed, which no way beats (ways
     through portals are scaled back by 1/1.15); the best way so far is worked out for real
     until it is all real (`Network::best`), and a long run between hubs is searched only
     when its floor beats the way there already is (`Network::new`). A quest giver on the
     other continent, far from every hub there, cost 12 long searches each without that:
     Tauren Hunter 1-10 planned in 94 s instead of 17. With it 22 s (Undead Mage 1-12 38 s
     from 27, Tauren Druid and Orc Rogue 1-12 247 s from 189), and none of the four plans
     checked has a straight run left (7 before). Routes report the straight pieces left
     (`Route::straight`, `StepReport::straight`); `wgm plan` and `replan` print them as
     warnings, and `plans_never_run_straight` (`crates/planner/tests/real_plans.rs`, with
     a dataset that has graphs) fails on any.
     A real way always wins (2026-11-30): `Network::best` first looks only at runs the graph
     has a way for (the direct run and those to and from the nearest hubs), and only when
     nothing reaches that way at all does it take a straight line where a graph has no way
     (a few quest givers still have none, see "Every quest giver reachable"). Before, the
     line was priced like any run, so it won whenever it was shorter: with Rut'theran
     Village's portal in the data (data-sources.md, "In-world portals"), the Night Elf Hunter
     1-60 took Darnassus' portal down and ran a straight line up the trunk to Dolanaar,
     1,019 yards, instead of walking out of Darnassus.
   - **Landmarks** (2026-11-29, ALT: A*, landmarks, triangle inequality). The straight line
     to the goal knows nothing of the mountains in between, so a long search fanned out over
     much of a continent first. Each graph now gets 8 landmarks the first time it is
     searched: nodes of its largest island, each as far by the graph from those before as
     can be, with the cost from each to every node and back (two searches of the whole
     graph each, about a second a continent; whole yards, 2 bytes a node each way, kept in
     the graph's cache, not in the dataset). What is left from a node is at least, for each
     landmark, the difference between its costs to the goal and to the node, and between the
     node's and the goal's costs to it (less 2 yards for the rounding); the search takes the
     largest of those and the straight line. Over 1,116 pairs of quest NPCs near and far
     (`crates/travel/tests/real_landmarks.rs`): every way costs exactly what it did (66 are
     another way as cheap, another length: a portal pair a yard apart), and searching took
     1.5 s instead of 11.2 on the Eastern Kingdoms, 1.3 instead of 7.0 on Kalimdor. 4
     landmarks were slower on the Eastern Kingdoms (2.3 s), 16 no faster than 8 and twice as
     long to set up. Plans: Tauren Hunter 1-10 18 s (17 before today's changes, 22 without
     landmarks), Undead Mage 1-12 28 s (27, 38), and the browser tests 182 s (about 155,
     282). Tauren Druid and Orc Rogue 1-12 now meet at level 8 in Thunder Bluff, 7:29:41 in
     all, against level 10 in Durotar, 8:02:44, before: the druid's run to Durotar was the
     straight line, 6,185 yards over the mountains, and timed so.
   - **Accuracy** (`wgm terrain compare --pairs 60 --dataset ...`, NPC spawns 100 to 1,500
     yards apart): the graph's ways were a median 1.15 times the walk grid's (quartiles
     1.10 and 1.20), from the bends through each opening's middle and the eight directions
     of the searches in clusters; scaled back by that. The walk grid's ways themselves were a
     median 1.10 times the straight line (quartiles 1.05 and 1.30), against today's winding
     factor of 1.3. A query takes 0.1–0.4 ms.
   - **Turns in routes:** a run over the graph turns at the portals it passes (one of each
     border pair), so its legs carry them as waypoints, as runs through an enclosure carry
     its exit. The planner looks for quests on the way along those legs: without them it
     looked along the straight line and missed Antur Fallow's A Task Unfinished at the foot
     of Red Cloud Mesa's ramp, which the run from Camp Narache to Bloodhoof passes (seen on
     the web map).
   - **Shapes:** each edge within a cluster keeps the points its way turns at between its
     two portals (the search's cells, simplified to within 3 yards by Ramer-Douglas-Peucker),
     and a run's turns include them. The simulator records every run leg's end in the
     step report's `trail` (with how many rides came before it), and the map draws the trail
     instead of one straight line per step, which hadn't shown whether the way to Mulgore's
     Venture Co. camp went up the mountain or through the mine. (The RestedXP guide now takes
     its elevator and zone-border steps from it too.) Stored as 16-bit fractions of the cluster of
     the edge's first node (`WGMNAV2`, 8-bit since `WGMNAV3`; `WGMNAV1` graphs still read, with
     no shapes):
     Kalimdor's graph grows from 27.6 to 37.4 MB, the web dataset to 44.5 MB. Plans:
     Tauren Hunter 1-10 2:40:56 (6.4 s), Night Elf Priest 1-10 2:10:17 (3.1 s), as kills on
     the way are now looked for along the real way.
   - **Plans** (same dataset, with and without the graph, the planner as of d05ceb9):
     Tauren Hunter 1-10 2:51:16 → 2:42:02 (planned in 2.7 s → 5.1 s), Night Elf Priest 1-10
     2:17:15 → 2:10:50 (1.2 s → 3.7 s); Human Warrior 1-10 (no graph there) unchanged. With
     the planner before it (684e67a): Tauren 2:52:49 → 2:39:49, Priest 2:18:32 → 2:21:21.
     Night Elf Hunter 1-60 against the real run in `data/reference/` (planner of 684e67a):
     predicted 118:17 → 116:13 hours to level 60, 1.39 → 1.36 times the real run (the gap
     is the planner's and the time model's, not travel's). Without a graph nothing changes:
     the planner's baseline (`plans/baseline.ron`) still matches.
4. **Guide markers** for detours and swims. ⏳ Elevator and zone-border steps are built (the
   RestedXP guide, see "In the guide"); swims and cave entrances are still to do.
5. **WMOs:** buildings block, caves and floors as a second layer, entrance markers (the
   model reading itself came early, in step 2). Done when
   Ceasing Operations and the Venture Co. mine route through their entrances, and Thunder
   Bluff works without its hand-made enclosure. ⏳ WMO collision, floors under the terrain
   and Thunder Bluff's elevators (links on the graph; its enclosure counts only without one)
   are done, see the sections below; entrance markers are still to do.
6. **Eastern Kingdoms,** then the web dataset (size check). ⏳ The graph is built (see step
   3), and Zephras Isle's. With all three the web dataset is 82.3 MB, a lot for a page, so
   `wgm web-data` leaves the graphs out unless `--navigation` is given. Next would be loading
   each continent's graph only when a plan goes there.
7. **Movement logging** in the addon, and the comparison report.
8. **Touch-ups** where logs or play show problems.

Tests use small hand-made grids (fixture), never client data. Real-data checks run locally,
like the QuestieDB ones: ignored tests, run with `WGM_CLIENT` set and `-- --ignored`.

## Open ground and walls (survey, 2026-11-28)

`wgm terrain survey --client ... --tiles X0_Y0 X1_Y1 [--map Azeroth] [--detail]` sorts the
graph's clusters by their walk grid: a cell is open when its lowest surface is walked to and
from all eight neighbours, water when swum, else blocked. Blocked patches up to `--speck` cells
(300, about 17 × 17 yards: a tree, a rock, a clump of trees) are run past without noticing.
A cluster is open with no bigger patch, mostly open with bigger ones under 5% of it, a wall when
half of it blocks. Running straight over open ground's hills is only 1.3-2% longer than flat
(median; 3-4% at the 90th percentile), less than the 3.5% the graph's 8-direction searches add.

| Area (tiles) | open | mostly open | rough | wall | water |
|---|---|---|---|---|---|
| Mulgore (32_33-35_37) | 28% | 12% | 59% | 0% | 1% |
| The Barrens (36_31-40_37) | 3% | 23% | 56% | 1% | 18% |
| Stonetalon (28_28-31_31) | 2% | 2% | 66% | 31% | 0% |
| Elwynn Forest (30_47-34_50) | 11% | 30% | 42% | 16% | 0% |

The rough clusters are mostly steep ground (Mulgore's eastern and southern mountains, the
Barrens' ridges). From the graphs themselves, the portals the main walkable network can't reach
or can't get back from (ledges only dropped from, mountains nobody gets onto): 38% of
Kalimdor's, 27% of the Eastern Kingdoms', with 23% and 17% of the edges.

**Pruning** (`NavGraph::prune`; `wgm terrain graph` prunes by default, `--keep-cut-off` not,
and `terrain recode --prune` prunes an existing graph; run `terrain docks` again after it).
Only the nodes cut off both ways go: no main part reaches them and they lead into none
(mountain tops nobody gets onto, small places of their own). No way from a spot a main part
reaches, or to one that leads into one, passes through them. A spot that loses every portal
it reached, or every one reaching it, is marked cut off (format `WGMNAV5`: per cluster, which
spots), and `end()` counted it as joined, as before, so spots were chosen as they were. Since
the floors under the terrain (below), a cut-off spot gives way to the nearest joined one
instead: points without a height landed in pits and pockets under floors that lead nowhere.
Kalimdor 16,993 nodes and 45,831 edges (25.8 → 24.9 MB), the Eastern Kingdoms 7,568 and
23,410 (19.3 → 18.9 MB), Zephras Isle 2,069 and 4,454 (0.7 → 0.6 MB). Four of five 1-10 and
1-20 plans came out byte for byte the same; Tauren Hunter 1-20 changed by 21 s, on a trip
inside Undercity from a ledge only dropped from into a pit only dropped into (Undercity's
inside lands on the ruins above until the graph has its floors), whose way ran through a
pruned part. The nodes cut off one way, most of the walls' edges, stay: slopes only slid
down, which a route starting on a ledge or ending in a pit still uses; pruning them too
(25.8 → 20.2 MB on Kalimdor) moved the Undead 1-20 plan into flying to Undercity.

**Open ground** (`NavCluster::open`, format `WGMNAV6`). The builder calls a cluster open when
it is all land or all water (open sea, swum at its own speed), every cell with one surface
only (no floor over another: a dock tower isn't open), not steep but under water, walked to
and from its neighbours east and south, and nothing blocks but specks: patches fitting in a
32-cell square (a tree, a rock; a fence or a cliff is longer) and at most 8% of the cells. An
open cluster needs no search: its ways between portals are the straight line times its
measured length factor (the hills, about 1.01-1.03 on land, 1.48 swum) and cost factor (the
hills and the preference for going round them), its spots' costs the same, with no shapes
(`NavGraph::fill_open`, which the builder runs after building and reading runs after loading,
so neither stores them). `wgm terrain graph --no-open-ground` searches every cluster, to
compare; `terrain survey --builder` maps which clusters are open and why the others aren't
(water and land mixed, crowded, a long patch).
- Kalimdor: 1,649 of 3,952 clusters open, most of them open sea; Mulgore 16 of 80 (the plains
  around Bloodhoof; its mountains are steep and its streams mix land and water), Elwynn none
  (streams, ponds, and trees with surfaces over the ground). The Eastern Kingdoms: 1,238 of
  2,944; Zephras Isle 1 of 112.
- Routing: the THROUGH_PORTALS scaling no longer applies inside open clusters (their ways are
  true already), and a way is pulled straight across open ground: from each turn on to the
  farthest later one the straight line to which stays on open ground (checked every 8 yards),
  its length that line times the hills' factor along it. Bloodhoof to the plains north-west:
  949 → 863 yards (straight 821). Ways that don't touch open ground don't change.
- Against the walk grid over NPC pairs: Kalimdor a median 0.99 (quartiles 0.95 and 1.03),
  the Eastern Kingdoms 1.00 (0.97 and 1.13), so THROUGH_PORTALS stays.
- Size, pruned and with docks: Kalimdor 22.4 MB (from 24.9), the Eastern Kingdoms 16.9
  (18.9), Zephras 0.6; the web dataset 52.9 → 47.0 MB (25.2 → 24.0 MB gzipped).
- Build time: 30 tiles of sea off Durotar (67 of 120 clusters open) in 26 s against 34-41 s
  searched; a coastal Barrens window (14 of 112 open) within the noise. The three continents
  built at once as three processes took 28 minutes in all.
- Plans: Tauren Hunter 1-10 3:02:05 → 2:58:58; Night Elf Priest and Human Warrior 1-10 the
  same to the second (their routes cross no open ground).

## Floors under the terrain and elevators (2026-11-28)

A playtest showed Undercity with no pathfinding: the ways into it and out of it were drawn as
straight lines. Three things were missing, and the graph format is now `WGMNAV7`.

**The terrain is a sheet** (`grid::TERRAIN_SHEET`, a yard thick), as in the game, not solid
all the way down. Undercity lies under the Ruins of Lordaeron, and solid terrain buried it:
Bethor Iceshard's spot was on the ruins above, in a pocket of 50 nodes. Now its floors are
there (-46 to -66 under the ruins' 62), and so are caves' far ends and cellars, reached only
through the terrain's holes. The terrain's water (a lake, a river) stays above its sheet:
floors under the terrain (`Surface::under`) are dry, or the Apothecarium's, under a pond in
Tirisfal, would all be swum. A point with no height still stands on the lowest floor that can
be stood on: in Undercity the level under the Magic Quarter, in a cave the cave's floor, so a
quest giver standing over a cave is put in it **(verify)**.

**A border is crossed on each floor.** `openings` kept one crossing per cell along a cluster's
border, the first pair of surfaces that goes both ways. Where floors lie over each other only
the lowest got portals: Undercity's ramp from the elevators down to the city dips over a
cluster border for a few yards at -52 over a floor at -62 that won the crossing, so the hall
under the elevators wasn't joined to the city at all, and the way in went round by a back
entrance from the west. Now each pair of parts the border joins (this side's and across) has
its own run of crossings, with portals as before; where there's one floor nothing changes.
Small parts (`MIN_PART`) that cross into two parts or more across the border keep their
crossings too: they're a way between them, not a rock top. A run no longer ends where the
layer numbers change, only where its crossings stop: all its crossings are in the same parts
on both sides already, and in caves the layer numbers change from cell to cell (a pocket under
the floor here, not there). With the old rule each short run got a portal: Timbermaw Hold's
clusters went from 21 portals to 2,418, Kalimdor's graph to 80.6 MB and the Eastern Kingdoms'
to 44.5. Four tiles around Timbermaw Hold: 13,664 nodes and 836,810 edges with the old rule,
2,174 and 6,093 without it.

**Elevators are links** (`data/forever/elevators.ron`, `model::navigation::NavLink`): their
cars move, so the walk grid has only the shafts. `wgm terrain graph` puts each one's top and
bottom floor on the graph as portals of their clusters (whose spots and ways are then searched
with them, never taken as open ground) and links them both ways: an edge with no length whose
cost is the seconds at running speed. Routing (`travel::nav::Walk`) adds up the seconds riding
apart from the yards walked, and `Network::run_way` counts them as waiting, as Thunder Bluff's
enclosure did, so a mount doesn't speed them up. Linked so far: Undercity's elevators (the top
where a guide addon says to take the lift, the bottom on the city's ramp) and Thunder Bluff's
two (the bottoms pinned in game, the tops beside each housing on the mesa), 20 s each way
**(verify)**. Freewind Post's and the Great Lift wait to be pinned in game. Routes into
Thunder Bluff now go by the graph's elevators; its enclosure only counts without a graph.
A route's run legs carry every turn of their ways, a ride's two ends among them (kept however
close together); `Network::ride(from, to)` gives a ride's seconds when one run leg's start
and end are a ride's, so a guide can say "take the elevator" there.

**Cut-off spots give way.** A point with no height stands on the lowest floor, and under
the terrain that's often a pit or a pocket under a floor (the Great Forge's pits, Undercity's
canals, the Thunderbrew Distillery's cellar) whose portals pruning dropped. `end()` counted
such a spot as joined, so the point had no way anywhere; now the nearest spot joined to the
rest stands in for it, as for a spot joined to no portal.

**Orgrimmar's floors.** Orgrimmar is a building (a WMO) over flat terrain: its streets are 17
to 48 yards over the terrain, and the grid walks the void between, which the streets can be
dropped into but not climbed back from. The quest givers of the Drag and the Valley of Honor
had no way to them, for two reasons:
- A border's crossings in one pair of parts kept one per cell, the first that goes both ways:
  the lowest. Parts join what's joined either way, so the Drag's street and the void under
  it are one part, and the street's crossings lost to the void's. Now each floor of a pair of
  parts is followed along the border on its own (a track: crossings within 4 yards of the
  last one's height, `FLOOR_APART`), with its own runs and portals. From one cell to the next
  a slope or a cave's floor stays on its track; a street and the void 17 yards under it don't.
- A block's spot is the lowest floor joined to its cluster's portals, chosen before the graph
  is whole: the void. Once it is, `respot` searches the clusters again where a spot isn't on
  the walkable network (the graph's largest part, reached and leading back:
  `NavGraph::largest_reach`), choosing floors on it first: reached in the cluster from one of
  its portals on the network and reaching one, by the cluster's own searches (a part
  wouldn't tell the street from the void).
Tried first and dropped: taking the terrain under a building's floor as covered (Orgrimmar's
givers were reached, but Stormwind's streets are the terrain itself under its buildings'
upper floors, and 30 of its givers were then stuck on those), and letting a one-way spot
fall back to the nearest one that isn't (Orgrimmar's void, a big part of its own, counted as
not one way).

**Every quest giver reachable** (`crates/travel/tests/real_reach.rs`, `travel::walk_reach`):
from each race's start, by boats, zeppelins and flight paths too, every NPC and object that
starts or ends a quest outside instances should be walked to and back from over the graphs.
Of 2,230: 207 not reachable on the graphs before this (Orgrimmar 55, Undercity 42, Alterac,
Feralas 12 each, Darnassus 11), 151 with the floors and the elevators, 20 once cut-off spots
give way. Left: 12 in Orgrimmar (the Drag, 55-60, 33-37, and the Valley of Honor, 80-81,
23-32: a gap to find), Archmage Xylem on his tower in Azshara (reached in game by a
teleport, a link the data didn't have then), two of Forever's NPCs in Ironforge (32-33, 44-48)
and Piznik in the Venture Co. mine in Stonetalon (reached, no way back: a pit), Laird in
Auberdine, two captains in the Riverglades (91, 40: maybe on a ship), and a mound of dirt off
every zone map. With each floor's crossings and the spots moved onto the network
(2026-11-29), 6: see "Building in parallel" below.

- Size (pruned, with docks): Kalimdor 16.7 MB (22.4 before), the Eastern Kingdoms 13.2 (16.9),
  Zephras Isle 0.5 (0.6); built in 36, 28 and 1 minutes as three processes at once. The docks
  now all reach their floors: Tirisfal's tower top at 98 and 101 yards (its spiral ramp
  crosses a cluster border again and again) and Alterac's airship platform at 110.
- In a window of 12 tiles around Undercity and Brill: Brill to Bethor Iceshard 1,130 yards and
  20 s riding by the elevators (it was 1,749 yards by the back way; walk grid from the hall
  under the elevators to Bethor 348), and 1,094 yards and 20 s back. Around Thunder Bluff:
  Bloodhoof's Kaga Wildhoof to Tal 1,595 yards and 20 s.
- The walk grid slides down the central mesa's south face (about Thunder Bluff 49, 69): 64
  yards at about 75°, in steps under `max_drop` (4 yards), so ways down from the mesas there
  skip the elevators. Whether that's survivable is to check in game.

## Building in parallel (2026-11-29)

A continent took half an hour to build, too slow to iterate on, and three built at once took
every core of a machine someone plays on. Now `terrain graph` shares each row of clusters
among `--threads` threads (by default half the logical processors less two: 6 of 16), and is
started at below-normal priority, one continent at a time (CLAUDE.md has the command):
- Per row, the tiles of the row and the next are read first, one at a time; then the
  clusters' parts, the borders' openings and the clusters' searches run on the threads, which
  share the loaded tiles read-only (`Grids::view`). Nodes and edges are numbered in the
  clusters' order after each step, so the graph is the same, byte for byte, whatever the count
  (`threads_build_the_same_graph`). `respot` works the same way, a row of tiles at a time.
- Kalimdor in 18 minutes (11 for the rows; 185 s in all reading tiles), the Eastern Kingdoms
  17, Zephras Isle 41 s: 36, 28 and 1 minutes before, as three processes at once. Respotting
  and pruning take the last 7 minutes of each, and reading tiles isn't shared yet: the next
  places to gain.

These are the first full graphs with each floor's crossings and the spots on the network
(the Orgrimmar fixes above):
- Quest givers: 6 of 2,230 not reached both ways (20 before). All of Orgrimmar's are, and
  Ironforge's two, Piznik, Laird and the Riverglades captains. Left: Archmage Xylem and the
  mound of dirt, as before, and the Slaughtered Lamb's four warlock trainers in Stormwind
  (39-40, 84-85), reached with no way back. Their only way before went through the void under
  the city, where no spot stands now, and the Lamb's own door is shut in the walk grid.
  `terrain cells --flood <z> --toward <x,y,z> --png <file>` showed why: the doorway is at an
  angle to the grid (Stormwind is turned 38°), so its open cells meet only at a corner,
  between two cells of wall, and a diagonal step there isn't allowed. Allowing it, the walk
  out of the Lamb is 304 yards. Fixed next ("Doorways at an angle" below).
- Against the walk grid: medians 0.99 and 0.99 (quartiles 0.95-1.02 and 0.94-1.06), with more
  pairs joined (44 and 42 of 60; 39 and 39 before).
- Size: Kalimdor 38.2 MB, the Eastern Kingdoms 33.2, Zephras 0.6 (16.7, 13.2 and 0.5 before):
  each floor's crossings are portals of their own, and a cluster's portals are all joined to
  each other. The web dataset with them is 78.8 MB (37.2).
- Plans: Tauren Hunter 1-10 2:59:06 → 2:58:04, Night Elf Priest 2:39:06 → 2:38:16, Human
  Warrior 2:12:13 → 2:13:37, Undead Mage 1-16 7:48:49 → 7:39:22.

## Stored grids and rebuilding an area (2026-11-29)

Most fixes are tried in one place (a city, a cave, a doorway), and a whole continent's build
to check one is 18 minutes. Two things cut that:
- **The grid cache.** Each tile's walk grid, once built, is kept on disk
  (`out/grid-cache/<map>-<key>/X_Y.grid`; `--grid-cache` elsewhere, `--no-grid-cache` to
  leave it) and read back instead of built from the client's files. `TileGrid::encode` stores
  it exactly, deflated, floats a byte plane at a time: about 1.6 MB a tile (Kalimdor's 988,
  1.6 GB). The key hashes the client's build, the walk rules, terrain-only or not, and the
  source of everything a grid comes from (`tile_loader.rs` and the terrain crate's readers,
  `grid.rs` and `voxel.rs`), so any change to that code, a comment even, starts a new set and
  removes the map's older ones. A graph built from stored grids is the same, byte for byte, as
  one built from the client. It saves the grids' share of a build: 3-5 s of a 30 s window,
  about 3 of Kalimdor's 18 minutes.
- **Rebuilding an area into a graph** (`terrain graph --tiles A B --into <graph> --out ..`,
  `navgraph::rebuild_area`): the area's clusters and the ring of clusters bordering it are
  searched again, every border of theirs crossed again; across the ring's outer borders the
  crossings join the nodes the graph has there, and where it has none (pruned) the ring keeps
  the portal until pruning, as a full build does. Everything else stays. Rides with both ends
  in rebuilt clusters are placed again from `elevators.ron`; docks there are anchored again.
  Where neither the grid nor the code changed, the result is the full build's, numbering
  aside: Orgrimmar's 9 tiles into Kalimdor's graph and Undercity's into the Eastern Kingdoms'
  (its elevator and three docks among them) both came out the same as the full builds by
  `terrain diff`, which compares graphs by nodes' places, edges, links and each cluster's
  spots, however they're numbered (`navgraph::fingerprint`). A 3 × 3-tile area takes 30-45 s.
  The test `rebuilding_an_area_gives_what_a_full_build_would` checks the same on two tiles,
  with the grid unchanged and with a gap opened in a wall.

So a fix goes: change the code, rebuild the area into the continent's graph, `terrain diff`
it against the graph before, attach and run the reach test or plans; build the continents
whole once it's right. Where the change reaches beyond the area (grid code does), the seam
at the area's edge joins the new to the old: fine for a check, not for keeping.

The terrain crate's tests build and search whole tiles, so the workspace builds it optimized
in dev and test profiles too (`[profile.dev.package.terrain]`): its tests take seconds, not a
minute.

## Doorways at an angle, and the client's face flags (2026-11-29)

The Slaughtered Lamb's door, in a city turned 38° to the grid, is a passage about 2.25 yards
wide at about 45°: its open cells meet only corner to corner, each step between two cells
of wall, and the walk grid refused every diagonal step past a blocked cell. Its four
warlock trainers had no way out but the void under Stormwind, gone since the spots moved
onto the network.
- **Corners.** The voxelizer records, for each corner of a cell, the bottom and top of the
  steep faces within `WalkRules::radius` (0.35 yards, a body's half-width, **(verify)**) of
  it; floors don't count (they're stood on), the terrain counts whole. A surface keeps that
  for the solid under it as two bytes a corner (`Surface::corner_drops`, `corner_depths`:
  quarter yards, rounded so the range only grows). A diagonal step from one floor to
  another needs each cell beside it to be walkable from the first, or clear near the shared
  corner from half a yard over the floor to a body's height (`Grids::diagonal_open`, which
  the path search, its straightening and the graph's cluster searches all use). Two cells
  touching only at a corner can only be parted by solid through that very point, so a wall
  never leaks: it's at distance 0. A doorway's lintel is over the band, its jambs a yard and
  more off, and the step passes. `terrain cells --corners` lists each surface's corner
  ranges; the test `walks_through_a_doorway_at_an_angle_and_not_through_a_wall` builds a wall
  at 45° from triangles: a 2-yard doorway passes, a wall without one or a 0.5-yard gap don't.
- **`MPY2`.** This client's WMO groups store their triangle flags in `MPY2` (a `u16` of
  flags and a `u16` of material each) rather than `MOPY`, which the reader looked for, so
  every face collided: the detail faces too (door frames' trim, decoration), which the game
  walks through. `wmo_group_collision` reads both, and `MOVX` (`u32` indices) as well as
  `MOVI`.
- With both, the Lamb's floor reaches the Mage Quarter's streets by its door (`terrain
  path` from Gakin: 293 yards, up the stairs and out at 122).
- The continents built again with both: Kalimdor 40.4 MB in 19 minutes, the Eastern Kingdoms
  34.4 in 14, Zephras 0.8 (the grids built from the client again, 196 s of Kalimdor's); the
  web dataset 82.3 MB. Quest givers not reached both ways: 2 of 2,230 (6 before), Archmage
  Xylem (a teleport, in the data since 2026-12-03: see step 3) and the mound of dirt off
  every zone map. Against the walk grid: medians
  0.99 and 0.98, and the walk grid against the straight line unchanged (medians 1.16 and
  1.21): no shortcuts through walls. Plans: Night Elf Priest, Human Warrior 1-10 and Undead
  Mage 1-16 within 1.5 minutes; Tauren Hunter 1-10 2:58:04 → 2:51:12, the same as before for
  its first 11 steps and then another order of quests.

## Timbermaw Hold's tunnels and closed borders (2026-12-07)

The player: "A non-druid should not be told to run into moonglade before getting some
Timermaw rep so they are no longer hostile with mobs in the tunnels". The furbolgs in the
tunnels between Felwood, Moonglade and Winterspring attack anyone below Unfriendly with
Timbermaw Hold. The player picked the whole tunnel, not only the Moonglade branch: Moonglade
and Winterspring by land both wait for the standing.

- **Walls at the three mouths**, on the locked doors' mechanism (`data/forever/doors.ron`):
  across the Felwood mouth (x 6955, floor 611.5), the Moonglade branch (x 7350, floor 535.6)
  and the Winterspring branch (a diagonal through 6985, -2222, floor 584), each with a ride
  taken only by those standing Unfriendly or better (`standing`, `Pass::Standing`). The
  whole group needs the standing, unlike a key (docs/simulation.md,
  "Standings"). `terrain way --standing 576=Unfriendly` goes through.
- **The hills round them.** With the mouths walled, the graph still went round: up a 35°
  ramp west of the Felwood mouth, over hills of about 26° at 580 to 680 yards, and down into
  Moonglade (Nafien to Keeper Remulos, 1,377 yards; then 1,559 by another climb further west
  once the ramp was walled) and into Winterspring past its mouth (Nafien to Salfa, 796). The
  game's guides know only the tunnels, and the player picked shutting the hills ("Shut them").
  Walling each climb wouldn't do: the hills are wide and gentle.
- **Closed borders** (`terrain::borders::Borders`, `data/forever/borders.ron`,
  docs/data-sources.md#closed-borders): pairs of zones no one walks between, here Felwood,
  Moonglade and Winterspring with each other. Each cell's zone is its terrain chunk's, as the
  import keeps it from the client's areas (`ZoneChunks`), so `terrain graph` needs `--dataset`
  where a border is shut. Every cell with a neighbour (diagonals too) in the other zone of a
  closed pair is shut on the ground and over it (`TileGrid::shut` from its lowest surface not
  under the terrain), so no step crosses; floors under the terrain, the tunnels', stay open.
  Like the doors, only the graph's build shuts them (`Loader::bordered`); the grid cache keeps
  the client's own grids.

Over the graph rebuilt for 33_15 to 38_20 (59 s): from Nafien, with no limit on the search,
no way to Keeper Remulos, Salfa or Everlook without the standing; with it, 1,240 yards and 6
seconds riding to Remulos, 516 to Salfa and 2,783 to Everlook, as before the borders. The
reach check opens the standings (anyone can earn one): Moonglade and Winterspring are
reached through the tunnels. Whether a fresh character starts Hostile 2500/3000 and whether
Unfriendly is enough in Forever **(verify in game)**.

## Locked doors (2026-12-06)

A tester: "Step 125 takes you through a locked door. You need a key to unlock it". The walk
from Thelsamar into Searing Gorge went through the gate between Loch Modan and Searing Gorge,
which opens only with the Key to Searing Gorge. Doors are the server's objects, not part of
the client's models, so the walk grid sees every doorway open: the gate's tunnel (11 yards
wide, its floor rising from 287 to 300 under a roof at 300-306) is a corridor like any other.
No rule on the map data can tell a locked door, so the doors are data,
`data/forever/doors.ron` (docs/data-sources.md#locked-doors):
- **A wall across the doorway** (`terrain::doors::Wall`): a line from one side to the other,
  past the jambs, and the floor's height there. `Wall::shut` shuts the surfaces of the cells
  within 1.5 yards of the line (three cells thick, so no diagonal step slips between them) and
  within 5 yards of the height (`TileGrid::shut`: the ceiling down on the floor, the corners
  solid), so a floor over or under the doorway (the gatehouse's top, a cellar) is left alone.
- **Only the graph's build** walls them (`Loader::walled`, in `terrain graph` and its
  `--into` rebuilds, `--doors` for another file): the grid cache keeps the client's own grids,
  so `terrain cells` still shows a door's floor to read its height from. The build prints
  each door in the tiles it builds, "walled off at x, y", or "no floor within 5 yards ... check
  its height" when its middle cell has no floor shut.
- **A way through with the key.** A door that names its key (`key`) gets a ride across its
  wall (`Wall::ride`): from 4 yards out on one side of its middle to 4 yards out on the
  other, 3 seconds to unlock it and go through, a link each way like an elevator's
  (`NavLink::pass`, `Pass::Key`, graph format `WGMNAV9`). Searches take it only with the key
  (`NavGraph::opened`: a bit per pass, which the ways cache is keyed by too); the landmarks,
  worked out with every link, still never bound a way above its cost, as fewer edges only
  make ways cost more. Without the key the door stays shut, and the reach checks
  (`walk_reach`, given only the standings) never count on one. Whether the gate opens from the Searing Gorge side
  without the key isn't known **(verify)**: it's shut both ways.
- **Who holds it** (docs/simulation.md, "Door keys"): a character with it in the bags or
  keyring (the snapshot), or from handing in At Last!, whose reward the import records; the
  whole group goes through when anyone holds it. Guides say "Open the door with the Key to
  Searing Gorge" at the gate.

The gate's three tiles by three rebuilt into the Eastern Kingdoms' graph (55 s): 2 edges
fewer, through cluster 11080 (tile 36_43). Margol the Rager's place to Mountaineer
Pebblebitty: 1,707 yards through the tunnel before, 2,923 round by the Badlands after: out
of Searing Gorge's east side by Kargath (Badlands 4, 62), then north up the Badlands' west
(about 37, 42 to 24, 11) to the gate's Loch Modan side. Both are the grid's ways, not roads:
**verify in game**. Quest givers not reached both ways: 1 of 2,228, the mound of dirt off
every zone map, as before. The tester's report replayed: the group comes into Searing Gorge
from the Burning Steppes, takes the Thorium Point flight path and flies out of it, and never
goes by Loch Modan; 384 quests to 60 in 63:18:32.

**With the key** (`terrain graph --tiles 35_42 37_44 --into`, 28 s): 2 nodes and their 2
links more, in cluster 11080; the ride's ends at -6108.9, -2392.2 (291.0) and -6115.1,
-2387.0 (288.6). Mountaineer Pebblebitty to Thorium Point: 2,719 yards round by the Badlands
without it, 1,829 and 3 seconds through the gate with it (`terrain way --key 5396`), about
two minutes saved on foot each time.

**Is the key worth getting?** Not for the gate. Its chain begins with The Horn of the Beast,
from Margol's Horn, which Margol the Rager drops: a level 48 elite, so solo plans never take
it (elite work is for groups by default), then goes to Ironforge and back (Proof of Deed, At
Last!). The three Alliance 1-60s planned with the gate shut, and with it open from level 1
(the graph before the wall: an upper bound on what the key is worth, as if held all along):

| Plan | Shut | Open from level 1 | Saved |
|---|---|---|---|
| Dwarf Paladin 1-60 | 121:04:16, 851 quests | 120:53:43, 851 | 0:10:33 |
| Human Warrior 1-60 | 125:46:37, 899 quests | 124:38:44, 896 | 1:07:53 |
| Night Elf Hunter 1-60 | 124:10:58, 907 quests | 124:05:42, 907 | 0:05:16 |

The open plans go through the gate once or twice each way, a couple of minutes each; the
rest of the Human Warrior's hour is its plan going otherwise (its quest order parts at step
787, 30 hours in, in Desolace; the Dwarf Paladin's at step 192, 6 hours in), long before
Searing Gorge, where no way goes by the gate (why a graph that differs only there moves
them isn't known: other landmarks, picking otherwise between ways as cheap as each other,
would do it). A few minutes against an elite kill and a trip to Ironforge: the
planner goes on choosing the chain's quests for their XP alone, and doesn't go out of its
way for the key. Holding it (a group did the chain, or the snapshot has it), routes use it.
The plans with the key to be had (`dataset-keyed`) came out as the shut ones, as no solo plan
takes the chain. Every one of them also crosses straight between Dun Morogh and Searing
Gorge north of Thorium Point (about -6160, -830 to -6100, -1075), over the mountains, gate
or not: **verify in game** whether that walk is there.

## Mobs with no way round (2026-12-15)

The player: "I avoid most mobs, unless they are part of a quest". A run passes mobs that
attack on sight without fighting them where there is room to go round, and fights them where
there is none (docs/simulation.md, "Fights on the way"). Which spawns leave no room is the
terrain's to say, so `wgm terrain docks` marks them on each continent's graph
(`NavGraph::blocking`, the spawns' x and y in order, format `WGMNAV10`; `NavGraph::blocks`
matches a place within a yard). A rebuilt area keeps the base graph's marks; run `docks`
again after.

- **The test** (`terrain::blocking::no_way_round`): for each spawn, the walk grid's ground
  that can be walked to from its floor within 45 yards (`ROOM_YARDS`, 30, past its 15-yard
  reach), by the search's own steps. Take away the ground within reach of it and of every
  spawn within 30 yards of it (two mobs across a valley shut it together), and what is left
  falls into parts. A part touching the square's edge leads away; one that doesn't is a
  pocket shut in by the mobs. Walking out from the spawn through the ground within reach
  and the pockets, it has no way round when that touches two or more parts leading away: a
  way from one to the other crosses its reach.
- **What it finds:** a canyon or a bridge narrower than twice the reach, a doorway, a mob
  standing in a pass. Not open ground, nor a mob at a dead end or in a house: a run there
  ends by it, and the run's ends are fought anyway. The tests (`blocking.rs`) check a
  canyon 21 yards wide (no way round) and 104 (room), two mobs 29 yards apart across a
  valley 58 wide (no way round together, room for each alone), and a dead end.
- **Which spawns:** `sim::World::hostile_places`, the spawns of the mobs the simulator
  would fight on the way, whatever their level (the level is the run's to judge). Spawns
  have no height, so each stands on the floor `locate` finds there.
- **Results (2026-12-15):** Kalimdor 1,619 of its 21,596 such spawns, the Eastern Kingdoms
  2,735 of 23,935, Zephras 95 of 688. On Thunder Ridge 7 of the 11 Thunder Lizards (the
  canyon's), in Skull Rock 17 of the 23 Burning Blade Fanatics, in Durotar's open ground 1
  of 36 Bloodtalon Scythemaws. In Elwynn Forest the kobold mines: 32 of 51 Kobold Miners,
  24 of 36 Tunnelers and 18 of 25 Laborers, against 1 of 72 Defias Thugs in the open. A
  continent takes 9 minutes where its walk grids aren't stored (after a client patch), and
  seconds to a few minutes where they are (Zephras: 18 s).

## Open questions

- ~~A Rust CASC reader for this client, or our own?~~ **Our own** (`terrain::casc`, about
  1,200 lines with its tests). Existing crates (`casc-lib`, cascette's `casc-storage`,
  `rustydemon-lib`) are young, and `casc-lib` always pulls in `reqwest` with tokio and a TLS
  stack, plus rayon, csv and glob, for a listfile download we don't want. We only read local,
  unencrypted files by FileDataID, a well-documented format, with `flate2` (already in the
  workspace) as the only new dependency. Encrypted (`E`) blocks are refused; map files
  aren't encrypted.
- Liquid types and formats: read `LiquidType` and `LiquidObject` from the client's
  database tables (DB2) to name each liquid (water, magma, slime) and know its vertex format
  instead of guessing, or keep a small hand-made table of Forever's ids. Needed before magma
  and slime cost anything.
- Grid resolution and the height step and slope limits that match the game's movement (verify
  against logs), and the body's half-width a corner needs clear (`WalkRules::radius`, 0.35).
- How much the web dataset grows, and whether the browser needs the whole graph or only the
  continent being planned.
