# Pathfinding

Status: **planned, top priority** (decided 2026-11-26). Nothing below is built yet except the
hand-made enclosures that exist today.

## Why

Travel today is a hub network (flights, boats, zeppelins) with straight-line running between
places, stretched by a winding factor, plus hand-made enclosures (Red Cloud Mesa, Thunder
Bluff's elevators). It knows nothing about water, cliffs, mountains, caves or floors, so routes
and times are wrong wherever the straight line is:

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
- **M2 doodads:** trees, rocks and fences with collision. Most are small; later, if logs show
  they matter.

Forever's own changes (new Skyborne areas, changed terrain) come with the client, which is
the point of reading it rather than another version's data.

## Pipeline

```
client (CASC) ──terrain crate──▶ walk grid per continent ──▶ travel graph ──▶ dataset
                                     ▲          ▲
                    touch-ups (RON) ─┘          └─ logged movement (checks, calibration)
```

1. **Read the client** (new I/O crate `terrain`; `wgm terrain` in the CLI). Open the local
   CASC storage, find each continent's WDT and tiles, decode heights, holes, liquids and WMO
   placements. First pick: an existing Rust CASC reader if one handles this client; otherwise
   our own (the format is well documented and we only need reading local files).
2. **Walk grid** (fine, ~2 yards per cell, built offline). Per cell: ground height, water
   depth, and whether it can be walked. A cell is blocked when the ground is too steep, or
   sits under or inside WMO collision outdoors. Neighbouring cells connect when the height step
   between them can be walked (up and down differ: you can drop off a ledge you can't climb).
   Deep water connects at swim speed. Indoor WMO floors are a second layer at their height,
   joined to the ground at entrances: enough for caves and multi-floor buildings.
3. **Travel graph** (what ships). The fine grid is too big for the browser and too slow to
   search for every leg the planner tries. It is coarsened into regions with portal points
   between them, hierarchical path search in the style of HPA*. Shortest paths over it give
   times and waypoints. Legs whose straight line crosses only open land keep the fast
   straight-line estimate. Target: a few MB per continent, compressed.
4. **Touch-ups** (`data/forever/`, hand-made, committed): blocked polygons, forced waypoints,
   entrances, elevators and other connections the geometry can't show. Today's enclosures
   become one kind of touch-up.
5. **Travel crate** (pure, WASM): route over the graph with run, swim and ramp speeds, flights
   and transports as today. Results are cached per pair of regions, since the planner asks
   the same legs again and again.

## In the guide

- **Detours get markers.** When the path leaves the straight line by a lot (the entrance to a
  zone forces you far south and back north), the step gets an extra `.goto` at each turning
  point. Small wiggles don't.
- **Cave and building entrances get markers:** "Enter the cave" at the entrance, then the
  target inside. Leaving goes back the same way.
- **Swims say so:** "Swim across the river here" on a short crossing that beats the long way
  round.
- Markdown and the web page show the same waypoints under the step.

## Logged movement (backup)

The addon records the position every couple of seconds while playing, with flags: swimming,
indoors, mounted, on a flight. It is cheap and useful from day one:

- compare walked paths and times with what the navigation data predicts, and flag big gaps;
- find blocked spots and shortcuts the extraction missed, as candidate touch-ups;
- calibrate run, swim and Plainsrunning speeds, and remove the winding factor where real
  paths are known.

It goes into the character string and the SavedVariables like the event log, trimmed to recent
play.

## Steps

1. **Read the client.** Open CASC for `wowf`, list Kalimdor's tiles, decode one tile's heights
   and water. Done when the Ratchet tile's water and shore come out right.
2. **Walk grid for Kalimdor,** terrain and water only. Done when Ratchet to Sen'jin goes round
   by land or crosses the river where it's narrow, and Red Cloud Mesa needs no enclosure.
3. **Travel graph and routing** in `travel`, used by the simulator. Real routes replace
   straight lines; check plan times and planning speed against today.
4. **Guide markers** for detours and swims.
5. **WMOs:** buildings block, caves and floors as a second layer, entrance markers. Done when
   Ceasing Operations and the Venture Co. mine route through their entrances, and Thunder
   Bluff works without its hand-made enclosure.
6. **Eastern Kingdoms,** then the web dataset (size check).
7. **Movement logging** in the addon, and the comparison report.
8. **Touch-ups** where logs or play show problems.

Tests use small hand-made grids (fixture), never client data. Real-data checks run locally,
like the QuestieDB ones, when the client path is set.

## Open questions

- A Rust CASC reader for this client, or our own?
- Grid resolution and the height step and slope limits that match the game's movement (verify
  against logs).
- How much the web dataset grows, and whether the browser needs the whole graph or only the
  continent being planned.
- Doodads (trees, fences): ignore at first; add if logs show they matter.
