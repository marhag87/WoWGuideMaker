# Data sources

No single source has everything. The importer (`crates/importer`) merges several. Every value
records where it came from (`model::Source`), and guesses are marked `Heuristic`.

## Overview

| Source | Provides | Status |
|---|---|---|
| **QuestieDB (Forever)** | Quests, NPCs, objects, items, spawns (zone %), prerequisites, race/class masks | ✅ Imported |
| **QuestieDB support files** | Quest XP (Classic table plus in-game QuestieTrace measurements), drop rates (Wowhead, cmangos, manual), zone ids, dungeon entrances | ✅ Imported |
| **WoWGuideMakerDump (our addon)** | Where every UiMap sits in the world, flight node positions, direct flight hops | ✅ Imported |
| **OpenMap (MIT)** | Full flight network with real path lengths, boats and zeppelins, flight times measured in game | ✅ Imported (optional) |
| **Wowhead (`/forever`)** | Objective counts, better drop rates with sample counts, rewards | Not yet; see below |
| **WarcraftDB (Lexicon)** | Second opinion on spawns and drops | Investigate later |
| **warcraft.wiki.gg** | Game rules: mob XP, quest XP falloff, group bonus, rested XP | Manual reference |
| **Our logging addon** | Real kill times, travel and flight times, drop counts | Milestone 6 |

The Blizzard Web API has little Classic data and no quest-giver locations. A client DB2 export
is no longer needed: the dump addon asks the client directly, and that also covers Forever's
new and changed zones.

## QuestieDB (Forever)

The addon folder is `Interface/AddOns/QuestieDB`. Its data is **baked into the TOC file**
(`QuestieDB_Forever.toc`, about 19 MB) as `## X-<key>: <value>` metadata lines, read by
`questie::toc`:

| Key | Value |
|---|---|
| `X-<Entity>-IDS` | base64 → zlib → CBOR list of all ids |
| `X-<Entity>-<id>-S` | base64 → CBOR map of scalar fields by field index, plus `p`, a bitmask of which table fields are present (bit `field − 1`) |
| `X-<Entity>-<id>-<field>` | base64 → CBOR value of one table field |
| any value `~N~` | the real value is split over `<key>-1` … `<key>-N` |

- **Entities:** `Quest` (36 fields), `Npc` (15), `Object` (7) and `Item` (16).
- **Field meanings:** from QuestieDB's `src/meta/<entity>Meta.lua`, mapped in
  `questie::records`.
- **Strings:** CBOR byte strings (Lua strings are bytes).
- **Size:** the current build decodes to about 6,100 quests, 15,600 NPCs, 7,500 objects and
  24,000 items in under a second.
- **Corrections:** static ones are already folded into the baked rows. Only character-dependent
  "dynamic" corrections stay in Lua. These are not applied yet (open question).

### What Questie lacks, and how we fill it

- **Objective counts.** Questie stores which NPC or item an objective needs, not how many.
  `questie::counts` reads the number from the objective text ("Kill 10 Kobold Vermin",
  "Bring 8 pieces of Tough Wolf Meat"):
  - It matches the target name, or its ending, allowing plurals ("Tidehunters" for "Murloc
    Tidehunter").
  - A name found without a number means 1.
  - On the current build this covers about 4,500 of 5,900 targets by name. Most of the rest
    have no numbers in their text at all (single items). About 20 remain uncertain.
  - All counts are `Source::Heuristic`.
- **Rewards.** Not in Questie. Empty for now.
- **Elite and dungeon tags.** Not stored as such:
  - Elite: a kill target has elite rank. Such quests get `suggested_group: 2`.
  - Dungeon: the quest's zone is a dungeon area.

### Timed quests

QuestieDB has no time-limit field. The importer reads the limit from the objective text: a
number followed by "minute(s)", after a word like "in", "within", "before" or "only" ("burns
to ash in ten minutes"). These are `Source::Heuristic`, and the import report lists every
match. The current build finds 6, among them Grace of An'she and Mu'sha (10 min) and Scalding
Mornbrew Delivery (5 min). Quests whose text doesn't mention the limit are missed. The quest
log's timer (in game) or Wowhead's "Time limit" could fill those later.

### Elite quests

QuestieDB doesn't mark every elite quest. The importer also marks a quest elite (for groups of
2) when its objectives can only be done by killing elites: every kill target elite, or every
dropper of a needed item elite. Ceasing Operations is one: its key drops from an elite deep in
the Venture Co. mine. The current build marks 497 quests this way, 403 of them outside
dungeons.

### Race and class bits

- **Races:** Classic bits, plus Forever's **Skyborne** at bit 32 (Alliance) and bit 33
  (Horde).
- **Classes:** Classic `classKeys` bits.
- **Unplayable quests:** quests whose masks match no playable race or class (e.g. TBC-only
  races) are skipped.

## QuestieDB support files

Generated Lua under `support/Forever/`, read with a small literal evaluator (`lua_literal`,
built on `full_moon`). It never runs code.

| File | Gives |
|---|---|
| `QuestXP/xpDB-classic.lua` | Quest level and XP (Classic values) |
| `QuestXP/xpDB-traces.lua` | The same, measured in game by QuestieTrace users. Preferred, `Source::QuestieTrace` |
| `DropTables/classicItemDrops.lua` | Drop % per item and NPC, from Wowhead and cmangos |
| `DropTables/itemDropCorrections.lua` | Manual drop % corrections |
| `Zones/areaIdToUiMapId.lua` | Questie zone (AreaTable id) → UiMap id |
| `Zones/dungeons.lua` | Dungeon areas and entrance locations |

- **Drop priority:** manual correction, then Wowhead, then cmangos.
- **Drops without a rate:** Questie lists the NPC as a dropper but has no rate.
  - When other NPCs have known rates for the same item, the item's lowest known rate is used.
    The unlisted droppers are usually the rare ones.
  - Otherwise 25% is used.
  - Both are `Source::Heuristic`.
- **Unknown droppers:** drops naming NPCs or objects QuestieDB doesn't have are skipped.
- **Objects:** an object that yields an item counts as a certain drop (`Heuristic`).
- **Vendors:** Questie's item vendor lists become `ItemSource::Vendor`.

## WoWGuideMakerDump (in-game)

The addon is in `addon/WoWGuideMakerDump`; see its README. It records three things.

- **Map placement.** For every UiMap, the world positions of map points (0,0), (1,0) and
  (0,1). These convert Questie's zone percentages to world yards, without assuming axis
  directions.
- **Flight nodes.** Every node's position, from `C_TaxiMap.GetTaxiNodesForMap`.
- **Flight hops.** Opening a flight map at a flight master records which nodes connect
  directly. Hops accumulate as you visit flight masters.
  - Only the character's known flight points show up, so different characters fill in
    different parts of the network.
  - The client reports hops in the direction flown from the current flight master. Classic
    routes run both ways, so the importer adds each missing reverse hop.
  - Path lengths are straight-line distances (`Heuristic`) until flight times are measured.

Spawns inside dungeons (Questie's `{-1, -1}`) are placed at the dungeon's entrance. That is
what travel time depends on.

Deprecated client nodes (named `zzOLD…`) are dropped.

## OpenMap (optional, MIT)

The OpenMap addon (`Interface/AddOns/OpenMap`, <https://github.com/openmap-world/openmap>)
ships tables generated from Forever's client data. When `wgm import --openmap` is given, they
replace the dump's partial flight network.

| File | Gives |
|---|---|
| `Data/Forever/FlightData.lua` | Every flight node and every direct path, with its length along the actual flight curve (`Source::OpenMap`) |
| `Data/Forever/Places.lua` | Boats, zeppelins and airships, dock to dock, with a faction when one-sided. Also dungeon entrances with level ranges (not imported yet) |
| `SavedVariables/OpenMap.lua` (`--openmap-saved`) | Flight times OpenMap measured for direct legs you flew, keyed by node names |

- **Cross-check:** the dump's recorded hops must all appear in OpenMap's network. The report
  counts any that don't; a non-zero count means OpenMap's data is stale.
- **Missing nodes:** nodes only the dump knows are kept, with the dump's positions.
- **Flight speed:** 49 measured legs give a median of **29.7 yards per second**. That matches
  OpenMap's own 30 yd/s estimate, so the time model can use `length / 29.7` for legs without a
  measured time.

## Enclosures

`data/forever/enclosures.ron` (ours, committed) lists areas that can only be entered or left
through their exits: mesas, walled camps, cities on cliffs. `wgm import` reads it into the
dataset (`--enclosures` for another file). Outlines and exits are zone percentages, as read in
game, so they're easy to measure and correct.

- **Red Cloud Mesa (Camp Narache):** the exit is the bottom of the ramp, where Antur Fallow
  stands (Mulgore 39.2, 81.2). The outline is a rough guess **(verify)**. A measured run from
  Camp Narache to Bloodhoof matches the model within 5%.
- **Thunder Bluff:** no outline; the enclosure is the whole zone, as the zone lookup decides it
  (QuestieDB labels every spawn on the mesas Thunder Bluff). Exits are the bottoms of the two
  elevators, pinned in game, with 20 s for the elevator **(verify)**. Travel precomputes a
  25-yard grid of the city for fast lookups.
- **To add:** other mesas and walled areas as they come up.

## Quest corrections

QuestieDB lacks some quest data the planner needs. `data/forever/quest_corrections.ron` (ours,
committed) adds it, read by `wgm import` (`--corrections` for another file):

- **Profession books:** each starting zone has an early quest with a choice of books that
  teach a gathering profession. In Mulgore it's A Humble Task (752): Mining for Dummies, Wild
  Harvest or Pelt Collecting for Beginners. The other starting zones are still to add.
- **Skill objectives:** Camping 101 quests need the profession raised before they can be
  turned in ("Raise your Fishing to 20"); QuestieDB doesn't record it, and the game's quest log
  shows no objective for it. Fishing 20 is confirmed in game; First Aid 20 is assumed
  **(verify)**. First Aid also gets 19 Linen Cloth as materials, collected before the
  skill-up: Linen Cloth has about 200 droppers in the drop tables, so kills along the way count.
  Cooking's Camping 101 needs no skill-up.

## Observed objective counts

`data/forever/objective_counts.ron` (ours, committed) holds objective counts the game
reported in character snapshots, written by `wgm replan --save-counts`. `wgm import` applies
them over the counts guessed from quest text, as `Source::Log`.

## Profession trainers

The importer finds them by subtitle, with the trainer flag set: "Mining Trainer", Forever's
"Junior Mining Trainer", or Classic titles ("Fisherman", "Cook", "Journeyman Engineer"). Rank
prefixes are ignored: any trainer is assumed to teach the apprentice rank **(verify)**. The
current build finds 277.

## Wowhead (not yet)

Wowhead could fill:

- objective counts;
- drop rates with sample counts;
- rewards.

Automated crawling is not an option. Use these two methods, in this order:

1. **Tooltip check.** Wowhead's tooltip endpoint (the JSON its tooltip script loads) is
   lightweight. **(verify)** which fields it has for Forever quests: objectives, rewards. If
   it covers what we need, query it gently, with a cache and a rate limit.
2. **Saved-page workflow**, as in `gathermate2_data_wowhead`:
   1. The importer writes the list of pages it needs.
   2. `watch` mode opens each URL in the browser and waits.
   3. The user saves each page into the cache folder. The watcher renames new files to
      `<line>.html`; Enter skips a page.
   4. `load` identifies pages by their `<link rel="canonical" href="…/forever/quest=ID">`.
   5. The parser reads the embedded JavaScript data out of the HTML.

   Detect error and backoff pages (CloudFront "request could not be satisfied") and mark them
   for retry.

The cache lives in `/cache` and is never committed.

## Merge rules

Priority, highest first:

1. Our logs, for values measured often enough.
2. QuestieTrace measurements.
3. Wowhead, when the sample is large.
4. QuestieDB / cmangos.
5. Formula.
6. Heuristic.

Keep the sample size for every drop rate, so the time model can use a Bayesian estimate (a
Beta posterior) and not weight a 12-kill sample like a 40,000-kill one. Questie's Wowhead
rates have no sample sizes.

## Reports

`wgm import` prints two reports.

- **Import report:**
  - quests skipped (repeatable or unplayable), and quests without XP;
  - how each objective count was found;
  - spawns placed, placed at dungeon entrances, or unplaced, with the zones that couldn't be
    placed;
  - zone hints, and how often `Dataset::zone_at` finds QuestieDB's zone for held-out spawns
    (see [data-model.md](data-model.md#which-zone-a-position-is-in));
  - guessed drop rates;
  - flight masters matched to flight nodes.
- **Validation report:** `Dataset::validate()` issues, grouped by kind with examples. It must be
  empty, or explained, before a dataset is released.

### First real run (QuestieDB 1.1.6, client 1.60.1.71139)

- **Imported:** 5,178 quests, 7,826 NPCs, 1,152 objects, 3,237 items and 74 flight nodes.
  906 repeatable quests were skipped.
- **Spawns:** all 123,724 placed, plus 2,963 at dungeon entrances. Spot checks match the real
  world coordinates exactly (Marshal McBride, Innkeeper Farley).
- **Flight masters:** all 63 matched to a flight node.
- **Remaining validation issues (746):** all are QuestieDB data gaps.
  - 128 quests with no start and 101 with no end.
  - 407 quest items with no source: crafted, container, or simply missing.
  - 110 needed NPCs or objects with no spawns.
- **Quests without XP:** 658, of which 214 are Forever's new quests (ids ≥ 90000). They import
  with 0 XP (`Heuristic`). A formula fallback from the quest level belongs in the simulator
  milestone.
- **Guessed drop rates:** 2,178 use the item's lowest known rate. 2,429 have no rate for any
  dropper and default to 25%. Wowhead data should replace these.
- **Flights:**
  - The dump alone: two flight master visits (Thorium Point, Orgrimmar) recorded hops, giving
    68 paths with reverse hops added.
  - With OpenMap: 290 paths and 73 nodes, all 49 measured times attached, every dump hop
    confirmed, and 25 transports.
- **16 quests** had a quest level below their minimum level. The importer raises them to the
  minimum level.

## Licensing

This project is **GPL-3.0**, so we can distribute a dataset derived from QuestieDB.

QuestieDB's licensing is not fully clean. Per its `LICENSE.md`:

- Content imported from Questie falls under Questie's licensing.
- Not every historic contributor has agreed to GPLv3. When in doubt, the rest counts as "all
  rights reserved".
- The Questie team is fine with forks and copies under GPLv3 terms, but can't promise that for
  every contributor.
- The Questie name and logo are **not** covered. Don't use them in our branding.

Credit QuestieDB in the README and in the dataset metadata. The importer can rebuild the
dataset from a user's local QuestieDB copy, in case we ever need to stop shipping it.

OpenMap's code and data tables are **MIT**, which is compatible with GPL-3.0. A distributed
dataset that includes its flight data must carry OpenMap's copyright notice and MIT licence
text; the README credits it. Its map textures are Blizzard's, but we don't use them.

Wowhead content: ship only derived numbers (XP, drop rates), never page content.
**(verify)** that this is acceptable to Wowhead before the first public release.
