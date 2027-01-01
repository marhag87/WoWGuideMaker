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
| **The client's map data** | Terrain for walking (docs/pathfinding.md), with our hand-made elevators, floors and locked doors; each terrain chunk's area, for zone borders (`wgm import --client`) | ✅ Read locally, never committed |
| **Wowhead (`/forever`)** | Quest XP QuestieDB lacks, objective counts, better drop rates with sample counts, rewards | By hand so far: XP from saved NPC pages, one tooltip count; see below |
| **WarcraftDB (Lexicon)** | Second opinion on spawns and drops | Investigate later |
| **forever-db (Polestar, GPL-3.0)** | Objective counts, map frames in world yards, spawns with heights; players' recorded escort times | Not yet; see [polestar.md](polestar.md) |
| **warcraft.wiki.gg** | Game rules: mob XP, quest XP falloff, group bonus, rested XP | Manual reference |
| **Our logging addon** | Real kill times, travel and flight times, drop counts | In progress (milestone 6): objective counts from snapshots applied, a player's pace |

The Blizzard Web API has little Classic data and no quest-giver locations. A client DB2 export
is no longer needed: the dump addon asks the client directly, and that also covers Forever's
new and changed zones.

## QuestieDB (Forever)

We read it from Questie's release bundle, the zip a release at
<https://github.com/Questie/Questie/releases> carries (Questie, QuestieDB and QuestieTrace),
unpacked in the ignored `cache/questie/` (since 2026-12-16: the player doesn't run Questie,
only QuestieDB, and the import needs Questie's blacklist; release `bundle/v12.23.1+v1.1.20`
since 2027-01-01, 1.1.15 before). An installed addon folder,
`Interface/AddOns/QuestieDB`, works too (`--questie`). Its data is **baked into the TOC file**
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
  - The number must be in the same clause: it doesn't carry across a comma, "and", "or" or
    "then" ("2 Priests and Captain Ironhill" gives Ironhill 1, not 2).
  - A mention inside a longer target's name doesn't count ("Night Web Spiders" inside "Young
    Night Web Spiders").
  - An ending shared by several targets carries their total, split evenly ("the 3 Scytheclaw
    nests" is 1 per nest).
  - A name found without a number means 1.
  - On the current build this covers about 3,500 of 4,000 targets by name. Most of the rest
    have no numbers in their text at all (single items).
  - All counts are `Source::Heuristic`.
- **Friendly targets.** Questie stores "speak with" objectives as creature targets, and marks
  some hostile mobs friendly too (Mottled Boar in Cutting Teeth, Young Night Web Spider). A
  target friendly to the quest's faction is:
  - a kill when the text asks to kill it: a kill word (kill, slay, hunt, defeat, ...) earlier
    in the same sentence, not cut off by "then" or "return" (51 in the current build);
  - something to use or interact with, without killing, when the text wants several of it but
    doesn't ask to kill ("Heal 5 Injured Deathguard", "Free 15 Darrowshire Spirits": `UseOn`,
    7);
  - otherwise someone to talk to (`Talk`, 297).
- **Event markers.** A creature target with Questie's event icon (`ICON_TYPE_EVENT`, 3) is
  where something happens, often an invisible marker: Valuable Vantages' three "Credit"s,
  one on each peak where the quest's Apothecary Vials go, or Andorhal's four watchtowers
  where its torch is lit. One that is hostile, or whose quest gives an item, becomes a place
  to go (`Explore` at its spawn, with `item` set to the quest's item to use there). The
  "Credit"s used to be kills ("Kill Credit") and the towers people to talk to. A friendly
  target with an event and no item (Piznik, Gol'dir) stays someone to talk to, and several of
  something (free 6 scouts) stays a use or a kill. Guides give each spot a step with its own
  arrow, nearest first (`sim::visit_order`), and a `.use` button for the item.
- **Neutral beasts.** QuestieDB has everyone not hostile friendly to both factions (`AH`):
  townsfolk, but also neutral beasts, which don't attack first and are fought all the same
  (the Mottled Boar, the Young Nightsaber, the Barrens' Kodos), and Forever's own NPCs, which
  have no faction template there (`factionID`, slot 12). An NPC friendly to both that a quest
  sends players to kill or loot (a kill objective's target, or a dropper of an item the
  dataset keeps), offering nothing (no NPC flags) and giving or taking no quests, is
  `Npc::neutral`: grinding may use it, and it isn't fought on the way. Critters are left out
  by their faction template, as they give no experience: 31 (the Rabbit, the Deer, the
  Sheep), 188 (the Toad, the Gazelle) and 190 (the Cow, the Ram), `CRITTER_FACTIONS`. 353 in
  the current build, 10 critters left out. Forever's own mobs come in this way too (the
  Al'Aketh cultists): with no faction known, whether they attack first isn't known either.
- **Spell objectives** (slot 6 of the objectives): a spell to cast, by id only. They become
  `Cast`, named by the quest's objective text. Two in the current build: The Goddess Provides
  (Night Elf: Elune's Light and Shadowmeld) and Falling With Style (Skyborne: Walk on Air from
  a watchtower). Before, they were skipped, and The Goddess Provides looked like a quest to
  accept and hand straight back.
- **Standings** a quest asks for: its reputation objective (slot 4 of the objectives, one
  `{faction, value}` pair: Magram Alliance's `{93, 3000}`, "Gain a Friendly reputation with
  the Magram, then speak with Warug"), and the standing needed to take it (`requiredMinRep`,
  slot 19: Broken Tears's Friendly with the Magram; `requiredMaxRep`, slot 20). They become
  `Requirements::reach_standing`, `min_standing` and `max_standing`, in the game's points;
  the import report counts the quests with any (since 2026-12-07). Before, the objective was
  read as a list of pairs, so it was dropped, and Magram Alliance looked like a walk to Warug:
  the player, "This plan wants me to do Magram Alliance, but it requires rep".
- **Items a quest needs first** (`requiredSourceItems`, slot 21): items the work needs that
  the quest neither gives (`sourceItemId`) nor asks for. They become `Quest::needs` where the
  data has a source for the item (a drop, an object or a vendor): The Sacred Flame needs an
  Etched Phial, which the dryads at Raynewood Retreat carry, before the Ashenvale Moonwell
  fills it (the player: "This one requires a drop before you can fill it"); Kyle's Gone
  Missing! needs Tender Strider Meat, Ishamuhale a Fresh Zhevra Carcass, The Rescue its two
  keys. Before, they were read but not used, and the guide sent the player straight to the
  moonwell. Those with no source (handed over by someone, or opened from a container) are left
  out, and so are those only dropped at under 1% (Wowhead's stray loot: Tazan's Key, 0.02% from
  Gamon, comes from somewhere the data doesn't say); the import report counts both.
- **Repeatable quests** are left out, except steps of another quest. QuestieDB's `parentQuest`
  marks a quest offered only while another is in the log, whose work waits for it: Witch
  Doctor Unbagwa's Stranglethorn Fever takes 10 Gorilla Fangs to summon Mokk the Savage, whose
  heart Fin Fizracket's Stranglethorn Fever asks for (the player: "Heart of Mokk needs fangs to
  summon"); Bride of the Embalmer's grave, Proving Allegiance's candles and The Demon Seed's
  power stone are others. Those repeatable ones are kept, as `Quest::parent`, and done once
  with their quest; a step of a quest left out goes with it (Hallow's End's tricks). QuestieDB's
  XP table has few of them, and none is guessed. Its other children, not repeatable (The Green
  Hills of Stranglethorn's chapters), stay quests of their own. 24 steps in the current build.
- **Event quests** are left out. Holidays are only there while their event runs. QuestieDB
  files them by quest category (`zoneOrSort`, its `constants.sortKeys`): Winter Veil, Harvest
  Festival, Children's Week, Love is in the Air, Pilgrim's Bounty, Noblegarden, Brewfest,
  Midsummer, Lunar Festival, Darkmoon Faire, Day of the Dead, Seasonal and Hallow's End.
  Classic files Children's Week under Special with library quests, so there the orphan
  matrons' "Children's Week" quests mark it. Quests that need a skipped one first go too, down
  the chain, so no follow-up looks free once its prerequisite is gone. The Ahn'Qiraj war
  effort and the Scourge Invasion are one-off world events that aren't running on Forever:
  left out too, by category (one of them, Message from the Supreme Magister, is a Forever
  quest). 210 quests in the current build (327 with the repeatable ones).
- **Quests not in Forever** are left out too. QuestieDB's Forever data still has quests from
  Season of Discovery (the Nightmare Incursion missions, "Duskwood Mission I: Defeat Worgen",
  and its own profession quests), duplicates, quests never finished ("<NYI>") and ones Forever
  replaced (the Khan quests in Desolace). The Questie addon, not QuestieDB, keeps the list of
  quests it hides: `Database/Corrections/QuestieQuestBlacklist.lua`, read from the `Questie`
  folder next to QuestieDB's (or `--questie-addon`). Each entry is a condition on the client
  (`[81730] = not Questie.IsSoD`); `questie::blacklist` evaluates them as Questie does on
  Forever (its own project with Era's content: not Classic, not any season), without running
  anything. `true` hides the quest; `HIDE_ON_MAP` only keeps its start off the map, so those
  quests stay. Quests that need a hidden one first go too, and any entry it can't evaluate is
  kept and named in the import report. On Forever the list also hides the quests of content
  phases Forever hasn't reached: a branch `elseif Questie.IsForever then` calls
  `ContentPhases.BlacklistForeverQuestsByPhase` with Forever's active phase, which hides every
  quest listed for a later phase. Both come from Questie's phase files next to the list,
  `Database/Corrections/ContentPhases/ContentPhases.lua` (`activePhases.Forever`) and
  `Forever.lua` (`questsToBlacklistByPhase`), read the same way; a branch doing anything
  else, or without those files (older Questie versions), is named in the report and its
  quests kept. Without a Questie folder that has `Forever.lua`, the import stops (since
  2026-12-16, when the addon was no longer installed and an import took in about 460 quests
  more: 5170 against 4710, nearly all at level 60, which left the short plans as they were;
  the other game versions' copies are older and have no Forever phases);
  `--without-questie-addon` goes on without it. The release bundle in `cache/questie/` has
  it. Since the Questie of 2026-12-12, Forever is in phase 2, Forever's first
  content phase (The Barrow Deeps, Hyjal Summit, Onyxia's Lair; phase 1 was launch), and
  phase 3, "Phase unknown", holds Molten Core's quests, then Blackwing Lair's, Zul'Gurub's,
  Ahn'Qiraj's and Naxxramas's (1 until then, Molten Core's in phase 2). 475 quests of later
  phases in Questie 12.23.1 (483 in 12.21.0, 451 in that of 2026-12-12), nearly all at level
  60: the leveling ones are Duke Hydraxis's Poisoned Water and Stormers and Rumblers in
  Azshara (55-57). Then a branch `if (not
  ContentPhases.IsInvasionActiveForCurrentFlavor()) then` hides the Scourge Invasion's
  quests, the two lists it loops over (`QuestieQuestBlacklist.InvasionQuests` and
  `WotlkInvasionQuests`), while the event is off for the client: `IsInvasionActive.Forever`
  in `ContentPhases.lua`, `false` in December 2026. Its 40 quests are left out as event
  quests anyway. 787 quests in QuestieDB 1.1.20 (793 in 1.1.15, 761 in 1.1.13), counting
  repeatable ones.
  Without the files the import stops, as above.
  Quests Forever has but that can't be done as QuestieDB describes them are kept out by hand
  the same way, from `data/forever/hidden_quests.ron` (`--hidden-quests`), each with why:
  Friend of the Library and the two Greater Friend of the Library quests (the level-58 one
  too), Season of Discovery's, for which books are handed in that QuestieDB doesn't list (the
  player: "Those quests require books to be handed in, so they're not available"); planned,
  they looked like a free accept and turn-in (the level-58 one, with no objectives in
  QuestieDB, like a free hand-in at Jennea Cannon). And "Praise from the Emerald Circle <NYI>
  <TXT>" (7741), which Questie shows for Forever since 12.23.1: named as not yet implemented,
  with no XP or reward known, so a guide loses nothing without it and could be held up by it.
- **Work QuestieDB doesn't list.** Some of Forever's own quests (ids from 90000) have no
  objectives in QuestieDB, though they ask for work: "Collect 10 Dried Hanging Herbs", "Slay
  10 Lost Ones". Planned, they looked like a free accept and turn-in, and a tester was told
  to hand in Upstream Contamination while the game asked "0/1 Contaminant eliminated" (the
  player: "my tester didn't see it as a task to do"). A quest that is handed in where it is
  taken can't be a delivery, so Forever's quests of that shape with no objectives are tagged
  `QuestTag::UnknownWork`: never planned, and one already in a character's log counts as done
  only when the game says so (the addon's snapshot). They stay in the dataset, so a pasted
  character who did one still gets its follow-ups. The import report lists them. QuestieDB
  1.1.9 gave 32 of the 75 such quests their objectives or end trigger (Upstream Contamination
  among them: "Contaminant eliminated" at its spot); 45 are left.
- **Books handed in.** Season of Discovery's librarians' books (The Lessons of Ta'zo, from the
  Mural of Ta'zo in Orgrimmar, to Owen Thadd or Garion Wendell) are picked up and handed in,
  nothing accepted (the player: "This is a book you only pick up and hand in, you don't
  accept anything"). QuestieDB lists the book's object and the librarians as starters and the
  book as the one objective, so guides said "Accept" at the object. A quest whose one
  objective is one of an item only objects among its starters give, and whose NPC starters
  are its enders, is tagged `QuestTag::HandIn`: it starts only at the object, the book is its
  provided item instead of an objective, and guides say "Pick up **The Lessons of Ta'zo**
  (from Mural of Ta'zo) to hand in" (`.collect`, no `.accept`) and then hand it in. The
  import report counts them (39 in QuestieDB 1.1.9). QuestieDB has no XP for them, and the
  simulator would guess it from the quest's level (20, 35, 45 or 60), which made them look
  worth a detour; 38 have Wowhead's XP in `data/forever/quest_xp.ron` (see
  [Quest XP from elsewhere](#quest-xp-from-elsewhere)).
- **Rewards.** Not in Questie, apart from reputation (read only to tell a quest's faction, see
  below). Empty for now.
- **Elite and dungeon tags.** Not stored as such:
  - Elite: a kill target has elite rank. Such quests get `suggested_group: 2`.
  - Dungeon: the quest's zone is a dungeon area. The dungeon lists it in its `quests`.

### Timed quests

QuestieDB has no time-limit field. The importer reads the limit from the objective text: a
number followed by "minute(s)", after a word like "in", "within", "before" or "only" ("burns
to ash in ten minutes"). These are `Source::Heuristic`, and the import report lists every
match. The current build finds 6, among them Grace of An'she and Mu'sha (10 min) and Scalding
Mornbrew Delivery (5 min). Quests whose text doesn't mention the limit are missed. The quest
log's timer (in game) or Wowhead's "Time limit" could fill those later. A delivery whose item
spoils gets that time as its limit ([below](#items-that-spoil)).

### Elite quests

QuestieDB doesn't mark every elite quest. The importer also marks a quest elite (for groups of
2) when one of its objectives can only be done by killing elites: an elite to kill, every NPC of
a kill-any elite, or every dropper of a needed item elite. Ceasing Operations is one: its key
drops from an elite deep in the Venture Co. mine. The current build marks 497 quests this way,
403 of them outside dungeons.

### Race and class bits

- **Races:** Classic bits, plus Forever's **Skyborne** at bit 32 (Alliance) and bit 33
  (Horde).
- **Classes:** Classic `classKeys` bits.
- **Unplayable quests:** quests whose masks match no playable race or class (e.g. TBC-only
  races) are skipped.
- **No race mask, one side's reputation:** QuestieDB gives some of one faction's quests no race
  mask. In Search of Thaelrid, from an Argent Dawn NPC in Darnassus who is friendly to both,
  sent a Horde group there. A quest without a mask that gives reputation only one side can earn
  (Stormwind, Ironforge, Darnassus, Gnomeregan Exiles, Wildhammer Clan and the Alliance's
  battleground sides; Orgrimmar, Thunder Bluff, Undercity, Darkspear Trolls and the Horde's;
  `reputationReward`, key 26) is that side's races. The import report counts them: 11 in the
  current build (Winds in the Desert and Securing the Lines among them, for the Horde).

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
| `Zones/subZoneToParentZone.lua` | Sub-area → parent area: dungeon parts folded into their dungeon, wing ids, the zone of a terrain chunk's sub-area |
| `Zones/instanceIdToAreaId.lua` | Instance map id → area id (zone names from `src/corrections/enum/zones.lua`), to match OpenMap's dungeon entrances |

- **Drop priority:** manual correction, then Wowhead, then cmangos.
- **Drops without a rate:** Questie lists the NPC as a dropper but has no rate.
  - When other NPCs have known rates for the same item, the item's lowest known rate is used.
    The unlisted droppers are usually the rare ones.
  - Otherwise, an item a quest starts with or collects that one named mob alone drops is a
    sure drop: such an item (Tideress's Befouled Water Globe, Owatanka's Tailspike, the
    Ashenvale hunt's paw, head and claw, Ghostmaw's Fang) is made to drop every time. At 25%
    the planner expected four kills with respawns between and left those quests out, or sent
    the player for four Ghostmaws on the way (2026-12-17). Named means at most four spawn
    points (the Barrens' hunted beasts roam between four), or an item or quest named after it
    (`model::named_after`: "WANTED: Ghostmaw", "Ghostmaw's Fang", "Heart of Vek'zol", "Lord
    Sarthiss' Head"), however many places QuestieDB has it at (Ghostmaw 169, along the
    Riverglades' river). A dropper with more and no such name is a kind of mob (Lost Watchers
    have 79), and its item keeps the 25%; so does an item named for a kind ("Arbor Tarantula
    Specimen"). On QuestieDB 1.1.15 the names make 34 mobs with more than four spawn points
    named.
  - Otherwise 25% is used.
  - All of these are `Source::Heuristic`.
- **Unknown droppers:** drops naming NPCs or objects QuestieDB doesn't have are skipped.
- **Objects:** an object that yields an item counts as a certain drop (`Heuristic`).
- **Vendors:** Questie's item vendor lists become `ItemSource::Vendor`.
- **Auctioneers:** NPCs with QuestieDB's auctioneer flag (4096) that serve one faction only
  become `Service::Auctioneer`: 23 of them, in the capitals. The goblin towns' (Gadgetzan,
  Everlook, Booty Bay) are a market of their own, and Forever marks two more as serving both
  factions (Quickcoin, Zelena Favorbreeze): left out until seen in game (verify).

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
what travel time depends on. The dungeon lists those NPCs and objects as found inside: the
simulator kills, loots and uses them only on a run (see simulation.md), never at the entrance.
Spawns listed twice at exactly the same spot are kept once (421 in the current build, mostly
herbs and ores).

### Dungeons

A dungeon per entry of QuestieDB's `Zones/dungeons.lua` (by area id, with its wings' areas),
and one per dungeon the group finder lists that it lacks:

- **Parts folded in:** `dungeons.lua` lists some areas of a dungeon as dungeons of their own:
  Dire Maul's six (each a "Dire Maul") and Stratholme's Gauntlet. An entry whose area
  `Zones/subZoneToParentZone.lua` makes part of another dungeon is folded into it, as more of
  its areas, so its quests and what is found inside go with the dungeon. The import report
  counts them (7 in the current build).
- **Forever's own dungeons** (The Drowned City, Krol'dok Stronghold, Alcaz Prison, Blackmaw
  Hold, The Shaper's Terrace) are in OpenMap's instances (the group finder's) and, since
  QuestieDB 1.1.9, in `dungeons.lua`, but not in `instanceIdToAreaId.lua`. Their area is the
  one QuestieDB's zone names (`src/corrections/enum/zones.lua`) give the same name, ignoring
  case, punctuation and a leading "The" ("Shaper's Terrace" is `THE_SHAPERS_TERRACE`;
  "Krol'dok Stronghold" is `KROLDOK_STRONGHOLD`, not the outdoor `KROL_DOK_STRONGHOLD`), when
  exactly one does; QuestieDB files their quests under it. That matches OpenMap's entrance and
  levels to the dungeon; one `dungeons.lua` lacks would be added, with the group finder's name
  (none since 1.1.9). The import report lists the dungeons added and the instances whose area
  wasn't found (none in the current build). The Shaper's Terrace has no quests: QuestieDB
  files its one (Crystalline Elements) under the zone outside.
- Entries the group finder doesn't list (the Deeprun Tram, the PvP halls, later expansions'
  dungeons) stay, without levels or a run: they are never offered or planned.

- **Entrance:** OpenMap's instance entrance (`Places.lua`, from the client's tables: the spot
  by the portal a ghost returns to), matched by instance map id through QuestieDB's
  `Zones/instanceIdToAreaId.lua` (its zone names from `src/corrections/enum/zones.lua`).
  Without OpenMap, QuestieDB's entrances, which are often the way in from the zone (Wailing
  Caverns' cave mouth on the mound).
- **Levels and raids:** from OpenMap's wings (the group finder's levels; several wings share
  one dungeon's area, like Scarlet Monastery's four).
- **Quests:** QuestieDB's quests sorted under the dungeon's areas, and those sorted under an
  area that only shares the dungeon's name where some of them are done inside it. In
  QuestieDB 1.1.15, Ruins of Lordaeron's 13 quests were filed under Tirisfal Glades' Ruins of
  Lordaeron (area 153), the ruins above Undercity, not under the dungeon (16611), which left it
  with none (the player: "Why are there no quests for this dungeon anymore?"); 1.1.20 files
  them under the dungeon again. The names come
  from Questie's `Localization/lookups/lookupZones.lua` (`l10n.zoneLookup`, in the same
  release bundle; `questie::area_names`). Done inside: an end trigger in the dungeon's areas,
  or a creature, object or item dropper wanted with spawns there. Timbermaw's area, which
  Forever names Blackmaw Hold (1216), shares that dungeon's name, but its quests (Deadwood of
  the North, Winterfall Activity) are done outside: left out, as is Zul'Gurub's area in
  Stranglethorn (19). The import report lists both kinds. Only the quests go with the dungeon:
  what spawns in such an area stays outside.
- **Inside:** NPCs and objects with spawns in its areas, and its quests' targets that have no
  spawns anywhere (Lady Anacondra; the import report counts them).
- **Run:** hand-made in `data/forever/dungeons.ron`: how many mobs a full clear by a group of
  five kills, and their levels. All rough guesses (`Heuristic`) for now. How long a run takes
  isn't data: it's the player's setting, an hour unless set (the player: "assume all dungeons
  take 1 hour by default, make it an input field"). The name there must match QuestieDB's; the
  import report lists runs that match no dungeon (QuestieDB 1.1.9 renamed Shaper's Terrace
  The Shaper's Terrace, which left it without a run until the file followed).
- **Summoned bosses:** also in `dungeons.ron` (`summons`), by hand: a boss called up with an
  item, and how that is made. Gahz'rilla, with the Mallet of Zul'Farrak, made at the Altar of
  Zul in Jintha'Alor from the Sacred Mallet Qiaga the Keeper drops. No quest gives it (Wowhead's
  tooltips for both items, checked 2026-12-05, which also give the Sacred Mallet's 92.64% drop;
  QuestieDB has the dropper but no rate). The import brings in both items and puts the rate on
  the drop; a summon whose boss isn't inside is reported with the unmatched runs.
- **Wings run on their own** (Scarlet Monastery, Dire Maul, Blackrock Spire, Stratholme):
  QuestieDB has one dungeon, with everything inside in its areas (Scarlet Monastery's bosses'
  spawns are all `[796] = {{-1, -1}}`), but the wings are run on their own, and Scarlet
  Monastery's are far apart in level. `dungeons.ron` has an entry per wing, `wing_of` the
  dungeon, listing what is in that wing only, by hand: the bosses and quest givers inside,
  Vorrel Sengutz and the Library's books. The import makes each wing a dungeon: one keeps the
  dungeon's id (the Graveyard 796, Lower Blackrock Spire 1583, Stratholme's Living side 2017),
  the others take ids QuestieDB gives areas of the dungeon in `subZoneToParentZone.lua` (the
  Library, Armory and Cathedral 10008-10010; Dire Maul's North, West and East 10022, 10023 and
  10026; Upper Blackrock Spire 10007; Stratholme's Undead side 10001, The Gauntlet); the names
  are OpenMap's, for each wing's levels (Stratholme's sides, which the group finder lists as
  one, have the dungeon's); the entrance is the dungeon's; the
  NPCs and objects inside listed for no wing (Scarlet trash) are in every wing; and the
  dungeon's quests go with each wing whose listed NPCs and objects they are done on, given by or
  handed in to, or with every wing when none are listed (Hearts of Zeal drops from every
  wing's bosses and trash; Dire Maul's class books, and Blackrock Spire's quests started by an
  item or done on objects, for now). The import report counts the wings: 11 in the current
  build, and 35 dungeons with a run, every one the group finder lists but the raids.

Deprecated client nodes (named `zzOLD…`) are dropped.

## OpenMap (optional, MIT)

The OpenMap addon (`Interface/AddOns/OpenMap`, <https://github.com/openmap-world/openmap>)
ships tables generated from Forever's client data. When `wgm import --openmap` is given, they
replace the dump's partial flight network.

| File | Gives |
|---|---|
| `Data/Forever/FlightData.lua` | Every flight node and every direct path, with its length along the actual flight curve (`Source::OpenMap`) |
| `Data/Forever/Places.lua` | Boats, zeppelins and airships, dock to dock (a `faction` field OpenMap leaves unset: factions come from `data/forever/transport_factions.ron`, see below), and each ride's way as drawn on the maps (`sailings`), in pieces where the ship goes out of sight: a ride drawn in more than one is through a loading screen (`Transport::loading_screen`), every one between maps and Grom'gol's zeppelin to Undercity, whose ends are both on the Eastern Kingdoms. Docks have no height: where a zeppelin or airship is boarded comes from the client's geometry (`wgm terrain docks`, see pathfinding.md). Also dungeon entrances with their wings and level ranges (see [Dungeons](#dungeons)) |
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
  (the terrain's area: the mesas and the ground at their feet, the elevators' bottoms too; the
  hint cells from QuestieDB's spawns on the mesas reached them as well). Exits are the bottoms of the two
  elevators, pinned in game, with 20 s for the elevator **(verify)**. Travel precomputes a
  25-yard grid of the city for fast lookups.
- **To add:** other mesas and walled areas as they come up.

With a navigation graph for the map, routes take the graph's elevators (below) instead, and
Thunder Bluff's enclosure only counts without one.

## Elevators

`data/forever/elevators.ron` (ours, committed) lists elevators: their cars move, so the
client's map data shows only the shafts. `wgm terrain graph` reads it (`--elevators` for
another file) and links each one's two floors in the navigation graph, with the seconds for
waiting and riding (docs/pathfinding.md, "Floors under the terrain and elevators"). Each end
is a world point with the floor's height, read off the walk grid (`wgm terrain cells`).

- **Undercity:** the top where a guide addon says to take the lift (Undercity 65.5, 43.6),
  the bottom on the city's ramp below it; both checked against the walk grid. 20 s
  **(verify)**. A second lift (Undercity 60.1, 47.7) isn't linked.
- **Thunder Bluff:** the bottoms pinned in game (as the enclosure's exits), the tops on the
  mesas beside each elevator's housing; 20 s, as the enclosure counts it **(verify)**.
- **To add:** Freewind Post's elevators and the Great Lift, once pinned in game.

## Locked doors

`data/forever/doors.ron` (ours, committed) lists doors that are locked: a door is the server's
object, not part of the client's models, so the walk grid sees its doorway open. `wgm terrain
graph` reads it (`--doors` for another file) and walls each one off in the walk grid it builds
the graph from (docs/pathfinding.md, "Locked doors"). Each door is a line across its doorway
(world points, past the jambs on either side) and the floor's height there, read off the walk
grid (`wgm terrain cells --at x,y`); the build prints whether each door's middle was shut, and
says when no floor is near the height given. Where a key opens the door (`key`, the item's
id), the build also links the wall's two sides, 4 yards out from its middle, with a ride of 3
seconds only those holding the key take (`NavLink::key`; the build prints where its ends
landed, as for elevators). `wgm import` reads the file too (`--doors`): it keeps each key
item, and records it as the reward of the quests QuestieDB gives it from (the item's
`questRewards`) in `Rewards::items`, the only reward items imported, so the simulator knows
when a character gets it. `model::LockedDoor` is the file's format.

A door may name a standing instead (`standing: Some((faction: 576, at_least: Unfriendly))`):
its ride is taken only when everyone in the group stands that high with the faction
(`Pass::Standing`); the faction is followed (see Reputation below).

- **Searing Gorge gate** (the tunnel between Loch Modan and Searing Gorge): opened by the Key
  to Searing Gorge (item 5396), from Mountaineer Pebblebitty's At Last! (3201), the end of
  The Horn of the Beast (from Margol's Horn, which Margol the Rager drops in Searing Gorge)
  and Proof of Deed (to Curator Thorius in Ironforge and back); Alliance only. Shut both ways
  without the key, as whether it opens from the Searing Gorge side without one isn't known
  **(verify)** (a tester, 2026-12-06: "Step 125 takes you through a locked door. You need a
  key to unlock it").
- **Timbermaw Hold's three mouths** (Felwood, Moonglade, Winterspring): through from
  Unfriendly with Timbermaw Hold (docs/pathfinding.md, "Timbermaw Hold's tunnels and closed
  borders"); the walls' spots and floors off the walk grid (2026-12-07).
- **To add:** others as they're found.

## Reputation

`data/forever/reputations.ron` (ours, committed) lists the factions whose standing the plan
follows, because it opens a way or quests (`model::Reputation`): where a new character stands (`start`, in the game's points: 0 is the
bottom of Neutral, -3000 of Unfriendly, -6000 of Hostile), what one kill of the NPCs in
`killed` gives (`kill`), and a note. `wgm import` reads it (`--reputations`) into
`Dataset::reputations`, and gives each quest QuestieDB's reputation reward with those
factions (`reputationReward`, into `Rewards::reputation`); other factions aren't kept. The
import prints how many quests give some.

Any other faction counts as Neutral, which is wrong for one that starts out Hostile. QuestieDB
has the client's own starting standings since 1.1.20
(`support/Forever/StartingReputation/startingReputationForever.lua`, from the client's Faction
table; `questie::starting_standings`), and the import compares them with ours: it names the
factions followed that start elsewhere (none), and the quests asking for a standing of a faction
not followed that isn't Neutral at the start, for those that may take them. Add such a faction
to the file, and to the addon's `FACTIONS`. Left on purpose: Dressing the Part (the Bloodsail
Buccaneers'), which gives no XP and is never planned.

- **Timbermaw Hold** (576): starts at -3500, Hostile 2500/3000, as the client has it (the same as
  Classic's); 5 a kill of Felwood's Deadwood Warriors, Gardeners and Pathfinders
  (south) and Den Watchers, Avengers and Shamans (north), the player's number ("5 per kill",
  2026-12-07; Classic's was 20). Forever's own Deadwood (Den Guardian, Fel-Tender, Totemic,
  Warden) are left out: whether they give any isn't known. The quests: Timbermaw Ally 150,
  Speak to Nafien 25, Deadwood of the North 150; with their 36 kills, 505 of the 500 the
  tunnels need. Since QuestieDB 1.1.20, 19 quests for it, most in Azshara (47 and up: Report to
  Rageroar, Toil and Trouble, Chieftain Bloodmaw), ask for Neutral, 3500 up; RestedXP's guide
  for Forever goes on to them at Neutral too.
- **Barkskin Burrow** (2747), the furbolgs of Mount Hyjal: starts at -3400, Hostile
  2600/3000. Since QuestieDB 1.1.20 its quests at 57 and up ask for Neutral (Herbs of the
  Hollow, Wicked Wisdom, Burrow Beetles) or Friendly. The quests that ask for nothing give
  about 2400 of the 3400; which kills give the rest isn't known **(verify in game)**, so a plan
  takes those quests only for a character pasted in with the standing.

## Closed borders

`data/forever/borders.ron` (ours, committed) lists land borders no one walks across
(`model::ClosedBorder`): the two zones either side, by their zone maps (UiMap ids), and a
note. `wgm terrain graph` reads it (`--borders`) and, with `--dataset` for the zones' chunks,
shuts the cells along each border on the ground and over it, but not the floors under the
terrain (docs/pathfinding.md, "Timbermaw Hold's tunnels and closed borders").

- **Felwood, Moonglade and Winterspring**, each with each: the hills round Timbermaw Hold's
  tunnels, which the walk grid climbs (about 26°) but the game's guides don't (warcrafttavern
  .com: Timbermaw Hold "guards the only tunnel"). The player: "Shut them" (2026-12-07).
- **To add:** others where the grid walks over what isn't a way.

## Floors

`data/forever/floors.ron` (ours, committed) lists NPC spawns that stand over several floors
(caves stacked, a building's storeys) and which floor they are on, seen in game, where it
isn't the lowest. QuestieDB's spawns have no height, and `terrain docks` puts every spawn on
the lowest floor of its cell that the graph walks to and from (docs/pathfinding.md, "Every
spawn on its own floor"). Each entry is the spawn as the dataset has it (within a yard),
the NPC's id (`wgm terrain docks` says when the dataset no longer has that spawn) and the
floor's height, read off the walk grid (`wgm terrain cells --at x,y` lists a cell's floors).
`terrain docks` anchors the place on the floor nearest that height (docs/pathfinding.md,
"Spawns over stacked floors"); `terrain graph --into` puts a rebuilt area's back.

- **Broodmother Valraxx** (The Broodmother): 198.6, level with her Gloomrise brood, over a
  cave at 102 that the graph took (the player, 2026-12-04: "Level with the spiders").
- **To add:** others as they're seen in game.

## Travel spells

`data/forever/travel_spells.ron` (ours, committed) lists class spells that go somewhere fixed:
the druid's Teleport: Moonglade (level 10), and a mage's city teleports (20, the third city at
30) and portals (40, the third at 50), per faction. `wgm import` reads it into the dataset
(`--travel-spells` for another file), and a test reads it with the other hand-made files.
Levels are Classic's **(verify for Forever)**. Landing spots are zone percentages; until
measured, each is the spot of a landmark next to it (the city's innkeeper, Moonglade's druid
trainer) **(verify in game)**.

## In-world portals

`data/forever/portals.ron` (ours, committed) lists portals in the world anyone can step into:
Rut'theran Village's up to Darnassus, and Darnassus' back down; Dalaran's to Stormwind; and NPCs
who teleport (below).
The client's map data doesn't have them (where a portal leads is the server's), and neither does
OpenMap, so without them the only way from Rut'theran's flight master up the tree was a straight
line over the trunk (9 straight runs in the Night Elf Hunter 1-60). `wgm import` reads it
(`--portals` for another file) and adds each direction as a transport of its own kind
(`TransportKind::Portal`), its two spots turned from zone percentages into world positions; a
portal whose zone map the dataset lacks is left out and reported. Stepping through costs
`TravelParams::world_portal_seconds`, 1 s of loading screen (timed in game), with no boat's
wait. Guides say "Take the portal to Darnassus" (in RestedXP, `.goto` the portal, then `.zone`),
and the map draws it as a jump. Spots pinned in game (2026-11-30): Rut'theran's portal at
Teldrassil 55.9, 89.5 leaves you at Darnassus 30.7, 41.4; Darnassus' at 30.0, 41.4 leaves you at
Teldrassil 55.9, 89.7.

With the portals, and real ways preferred over straight lines (pathfinding.md), the Night Elf
Hunter 1-60 has no straight run left (9 before), takes a portal 13 times, and finishes in
123:58 instead of 124:53. In the baseline, Night Elf Priest 1-10 goes from 2:37:42 to 2:28:57.
Human Warrior 1-10 goes from 2:21:55 to 2:37:52: at level 8, with nothing at its level left
nearby, it now takes two boats and the portal to Teldrassil's quests (17 minutes) instead of
widening the level window to eastern Elwynn. Teldrassil was further away before only because
of the straight line up the trunk; the choice is the planner's level-window rule (an in-level
quest anywhere before one level above next door).

The same file has NPCs who teleport whoever asks (`npc`, an `NpcId`; no portal to step into):
Sanath Lim-yo, at the foot of the cliffs under Archmage Xylem's tower in Azshara, teleports you
to the top, and Nyrill, where you arrive, back down (or jump: the graph has that). The player
pointed them out on 2026-12-03 and pinned the arrivals in game: up at Azshara 26.3, 46.2, down
at 28.1, 50.3, with Nyrill at 26.5, 46.3; Sanath's spot is QuestieDB's (28.1, 50.1). Without
them, the Orc Rogue 1-60 ran in a straight line up to Xylem twice. `wgm import` keeps the NPCs
portals name even when no quest needs them (Nyrill), for guides to name. Guides say "Talk to
Sanath Lim-yo to be teleported to the top of Archmage Xylem's tower"; RestedXP points at the
NPC, then completes the step on arriving (a `.goto` of the arrival with a radius, as its own
guides write a teleport ahead), with `.target` for the NPC.

The Skyborne Portal to Stormwind (QuestieDB object 631299) is in Dalaran, beside the dock of
the Alliance's airship from Zephras Isle, and clicking it puts you in Stormwind's wizard tower.
The player gave the spots on 2026-12-12: Dalaran 12.0, 56.2, which is the Alterac Mountains
map's (1 yard from QuestieDB's object), to Stormwind City 49.8, 86.7. Despite its name, any
Alliance race may use it (the player), so it is the Alliance's. No way back is known.

## Professions

Not imported: professions aren't planned (the player: "they add barely any exp and can be
completed as a side-thing that doesn't need a plan"). QuestieDB's skill requirement on a quest
stays, so quests that need a profession are never taken. Until 2026-11-30 the import also read
`data/forever/quest_corrections.ron` (A Humble Task's profession books, Camping 101's
skill-ups and their materials; Fishing 20 for Camping 101: Fishing was measured in game, 6
minutes from 1) and found profession trainers by subtitle; see the git history for both.

## Observed objective counts

`data/forever/objective_counts.ron` (ours, committed) holds objective counts read elsewhere:
the game's, reported in character snapshots and written by `wgm replan --save-counts`
(`Source::Log`, left out of the file), and Wowhead's quest tooltips (`source: Wowhead`: Witch
Doctor Unbagwa's 10 Gorilla Fangs, which QuestieDB has neither a count nor text for). `wgm
import` applies them over the counts guessed from quest text, with their source. Entries are
keyed by the objective's index in the dataset; the import report lists any that no longer
match an objective with a count, so a stale entry shows up instead of vanishing.

## Quest XP from elsewhere

`data/forever/quest_xp.ron` (ours, committed) holds the XP of quests QuestieDB has none for,
read elsewhere: `Wowhead` for wowhead.com/forever, `Log` for the game's own. `wgm import`
(`--quest-xp` for another file) applies each with its source; the import report lists any
naming no quest. The XP is the base before the game's rounding, as QuestieDB's is: Wowhead's
quest lists give it, its quest pages the rounded XP (The Lessons of Ta'zo's 155 shows as 160;
the player: "The Lessons of Ta'zo gives 160 xp according to wowhead").

So far the librarians' books, read from saved Wowhead pages of the NPCs who end them (each
page's "Ends" list, with each quest's XP): Owen Thadd (Horde) and Garion Wendell (Alliance) for
155 XP at quest level 20, 275 at 35 and 390 at 45; Jennea Cannon (Alliance) and Oran
Snakewrithe (Horde) for 660 at 60. Pages ending the same books agree: 38 books. From the same
pages, Forever's Crest of Lordaeron (2600). Every quest on those pages that QuestieDB has XP for
has the same XP there, so the pages and QuestieDB agree where both have it.

## Items that spoil

`data/forever/item_durations.ron` (ours, committed) lists how long quest items last that don't
last for good, in seconds. QuestieDB doesn't have it. The client's item table does (`ItemSparse`,
its duration field): every item there with a duration that a quest in the dataset collects or
only delivers was read from it on 2027-01-01 (`ClientDb`, client 1.60.1.71619), 14 of them. Two
can be checked elsewhere: Wowhead's tooltip for Forever gives the Undamaged Venom Sac 30
minutes, and the quest texts name the limits of the Mornbrew and the Incense.

`wgm import` (`--item-durations` for another file) sets an item a quest collects to spoil
(`Item::spoils`), and gives a quest that only delivers one that time as its limit
(`Quest::time_limit`), unless its text has one already. The import report lists those
deliveries, and entries no quest uses. Items a quest gives to work with are left out: the
work uses them up. The same goes for one that lasts 16 days.

## Loot chances set by hand

`data/forever/drop_rates.ron` (ours, committed) replaces an item's imported loot chance from
one NPC where it is known to be wrong, each with why. `Manual` is a guess or the player's
word, `Log` a count in game with the kills it was counted over (`samples`). `wgm import` (`--drop-rates` for another
file) applies each over the imported chance; the import report lists any naming no drop of
that item from that NPC.

Wowhead's rate is drops over all kills of the NPC. For an item only some players loot, while
everyone kills the NPC, that rate is diluted. The Vile Familiar Head drops only for warlocks
on their Vile Familiars (1485), but every Orc and Troll in the Valley of Trials kills the
familiars for the other Vile Familiars (792). At Wowhead's 4.8%, five Orc Warlocks were
planned 619 kills and 1 h 25 min for six heads each, and levels 3 to 6 went on it
(2026-12-08). It was set to 50%, the player's guess until checked in game, then to 100% on
the player's word (2026-12-12: "Set 100%", "Only one warlock can loot one head per kill"):
a head every kill, to one warlock who still needs one, as other quest drops in a group. The
same five's kill XP in RestedXP's level tracker agrees: about 31 familiars for their 30 heads.

## Rare drops from any mob, and the Auction House

A Jade drops from about 200 kinds of mob, once in a hundred kills or less, and lies in as many
kinds of chest. A guide sent an Undead Mage through Razorfen Downs for one (Items of Power),
as some of its mobs carry them (2026-12-30; the player: "Jade is not something you can count
on to drop").

- **Never farmed:** an item that at least 90 kinds of mob drop (`WORLD_DROP_KINDS`), half of
  them less than 2% of the time (`WORLD_DROP_CHANCE`), gets one `ItemSource::WorldDrop`
  (`Heuristic`) in place of its droppers, and of the chests not named after it. On QuestieDB
  1.1.15 that is 29 quest items: gems (Jade, Moss Agate, Citrine, Star Ruby), leathers, common
  potions, two herbs (Peacebloom and Earthroot, still picked from their own plants), Pristine
  Black Diamond and the pages of The Green Hills of Stranglethorn. The import report names
  them. Cloth stays farmed (as many kinds drop it, half of the time), and so does Tough Wolf
  Meat (83 kinds, but the wolves often).
- **Quest starters that drop all over a zone:** an item that starts a quest, from at least 30
  kinds of mob outdoors (`ZONE_DROP_KINDS`) and with no known rate from any, gets the same.
  QuestieDB has no rates for these, so each mob got the guessed 25% (see Drops without a rate
  above), and a Zul'Farrak run told a pair to use the OOX-17/TN Distress Beacon and take its
  quest: 22 of its 83 kinds of mob are in there, the other 61 in Tanaris (2027-01-01; the
  player: "The beacon drops all over the zone, it is not a dungeon thing"). On QuestieDB
  1.1.20 that is six: the three distress beacons (Tanaris, Feralas, the Hinterlands), A
  Mangled Journal (Un'Goro), An Old History Book (Duskwood) and the Pendant of Myzrael. The
  quest is planned only for a character holding the item. The next one down has 17 kinds
  (Brann Bronzebeard's Lost Letter, from Silithus's hives). Two drop from as many kinds inside
  a single dungeon, and stay that dungeon's: A Crumpled Up Note (Blackrock Depths) and the
  Unsullied Owl Statuette (The Barrow Deeps).
- **Sold at the Auction House** (`ItemSource::Auction`, `Heuristic`, 157 quest items): what
  players can trade, told by QuestieDB's item class and flags: rare drops, trade goods (cloth,
  bars, meat), looted reagents, potions, and consumables made by a profession. Not what a
  vendor sells, quest items, quest starters, or items each player loots for themselves. Whether
  one is on sale, and its price, isn't known.

## World drops set by hand

`data/forever/world_drops.ron` (ours, committed) lists items any mob in a level range may
drop, at a very low chance, each with why. They can't be farmed, so no guide counts on
getting one: `wgm import` (`--world-drops` for another file) replaces the mobs QuestieDB
lists for them with one `ItemSource::WorldDrop` (`Manual`), and the import report lists any
naming no item. The planner never farms one, a dungeon run never offers the quest it starts,
and that quest is planned only for a character already holding one (in its bags, from the
snapshot).

The Pendant of Myzrael, which starts Crystal in the Mountains: QuestieDB lists 287 mobs of
levels 28 to 43 without a rate, so each got the guessed 25% (see Drops without a rate above),
and a Scarlet Monastery Graveyard run told the player to use one (2026-12-09). The player:
"Pendant of Myzrael can drop from any mob in that level range with a very low drop chance. It
should not be used in any guide since there it can't be grinded". It is the only one listed.
The import finds it, and quest starters like it, by itself since 2027-01-01 (see above); the
entry stays for the player's word.

## Trainers that stop at a level

`data/forever/trainers.ron` (ours, committed) lists the class trainers that teach spells only
up to a level: those of the starting areas (Northshire, Coldridge Valley, Shadowglen, the
Valley of Trials, Red Cloud Mesa, Deathknell and Thendal Village on Zephras Isle), which stop at
6. A character learns its later ranks from a trainer in a town or a capital. QuestieDB knows a
trainer only by its subtitle, not what it teaches. The list is from Warcraft Tavern's guide to
Forever's class trainers (<https://www.warcrafttavern.com/forever/guides/class-trainers/>,
read 2026-12-16), whose tables mark these 42 with an asterisk, "will only teach abilities up to
level 6". The player saw it at Jen'shan, where a guide sent a level 16 hunter from the Barrens:
"The intro class trainers can't train high level skills". Deathknell's rogue trainer, David
Trias, isn't marked there, so he isn't listed **(verify in game)**.

`wgm import` (`--trainers` for another file) sets each one's `Npc::trains_up_to` (`Manual`);
an entry whose NPC isn't a class trainer of that name is reported unused. Training there
teaches the spells up to that level, and the planner goes there only for those (see
[planner.md](planner.md#class-training)).

## Wowhead

Read by hand so far: quest XP from saved NPC pages ([Quest XP from
elsewhere](#quest-xp-from-elsewhere)) and one objective count from the tooltip. Wowhead could
fill:

- objective counts;
- drop rates with sample counts;
- rewards.

Automated crawling is not an option. Use these two methods, in this order:

1. **Tooltip check.** Wowhead's tooltip endpoint (the JSON its tooltip script loads,
   `nether.wowhead.com/forever/tooltip/quest/<id>`) is lightweight. For Forever quests it has
   the requirements with their counts ("Gorilla Fang x 10"), but no XP or rewards (checked by
   hand on Stranglethorn Fever, 2026-12-03). If we automate it, query it gently, with a cache
   and a rate limit.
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
  - quests skipped (repeatable, unplayable, from events, or hidden by Questie's blacklist or
    `hidden_quests.ron`), steps of another quest kept, and quests without XP;
  - how each objective count was found;
  - spawns placed, placed at dungeon entrances, or unplaced, with the zones that couldn't be
    placed;
  - zone hints, and how often `Dataset::zone_at` finds QuestieDB's zone for held-out spawns,
    with the commonest disagreements; with `--client`, the terrain's zones: how often they
    agree with QuestieDB's, the areas no zone map owns, and the zones no chunk is (indoors)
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
  - **Transport factions:** OpenMap's transport table has a `faction` field but sets it for
    none. `data/forever/transport_factions.ron` sets each route's (both directions, by
    OpenMap's route name, source `Manual`) by OpenMap's own drawing rule in `Map/Routes.lua`:
    zeppelins are the Horde's, the goblin lines (Booty Bay - Ratchet, Steamwheedle Port -
    Powderfuse Port) both factions', every other boat the Alliance's. The import reports a
    route in the file that no transport has. Zephras Isle's airships, by the dock NPCs
    friendly to one faction only (QuestieDB): Alterac Mountains - Zephras Isle is the
    Alliance's and Mulgore - Zephras Isle the Horde's. A Horde character rode the Alliance's
    from the isle to Alterac Mountains without trouble, getting off by jumping into the lake
    below the dock, so that one direction is open to both (`arriving: Some(0)`: a rule can
    name one direction by the map it arrives on). An Alliance character on the Horde's: guards
    on the pier attack on sight and there's no safe way off, so it stays the Horde's (a
    safe-fall or a corpse run would do, by hand, not planned). With the factions, a Tauren 1-20 plan takes
    the Orgrimmar zeppelins where it took the Alliance's Menethil - Southshore - Auberdine boat.
- **16 quests** had a quest level below their minimum level. The importer raises them to the
  minimum level.

## Zone map art

The web app's guide map draws each zone's world map under the route. The images are
Blizzard's art: 1002 × 668 PNGs named `Zone_<area id>_<Zone_Name>_<InternalName>.png`, each
the zone map's frame from (0, 0) to (1, 1), kept in the ignored `zones/` folder (51 of the
dataset's 51 zone maps; battlegrounds and Darkspear Islands go unused).

- `wgm web-data --maps zones` matches them to the dataset's zone maps by name (letters and
  digits only, so "UnGoro_Crater" is Un'Goro Crater; Zephras Isle's two maps share one
  image), and writes them as JPEG (quality 82, about a tenth of the size, the art unchanged)
  to `crates/web/data/maps/<UiMap id>.jpg`, with `maps.json` listing them.
- The page fetches the list and the images with a hash of the list, so new art is never
  hidden by a cached old file; without a list the map draws without art.
- Each image is placed on the zone's map rectangle. Only zones the guide has steps in get
  their art (`MapZone::has_steps`); zones only run or flown through don't.

Blizzard's Legal FAQ allows fan sites to use its images "within certain limits": home,
non-commercial and personal use, with all copyright notices kept, the content not altered,
and a licence Blizzard may revoke at any time. So the art is credited ("Map art © Blizzard
Entertainment") wherever it is shown, and the site stays non-commercial. If Blizzard asks,
the art goes; the map works without it.

"Not altered" is about misusing the art, such as making offensive images from it; joining the
zone maps into one continent map for the guide, faded into each other and credited, is fine
(the player's reading, 2026-12-03). So the continent maps below may be hosted like the zone
maps.

The page's icon is the game's too: the spyglass (`Interface/Icons/INV_Misc_Spyglass_03`) on
the addon's minimap button (the player: "Can we make the addon icon also be the website
favicon?"). `wgm web-data --client <install>` cuts it from the client, its frame trimmed as
the button trims it, to `crates/web/data/favicon.png` (64 × 64, not committed), and the
page's footer credits it with the maps ("Icon and map art © Blizzard Entertainment").
Without `--client` an icon already there is kept, or a blank one written for the build.

### Continent maps

The aim is one map per continent behind the web map, rather than each zone's art on its own.
The hosted ones are composed by program ([below](#composed-by-program-wgm-compose-maps)); by
hand instead, `wgm stitch-maps --dataset out/dataset.ron` lays every zone's art out where the
zone lies: one layered Photoshop file per continent (`out/continents/kalimdor.psd`,
`eastern-kingdoms.psd`), to fade and merge by hand in Photopea and export as one image.
Zephras has a single zone and nothing to stitch.

- **Layers:** one per zone map, named after it, scaled to one common 0.3 pixels a yard
  (`--scale`) and placed on the zone's map rectangle.
  - Kalimdor comes to 4137 × 6692 pixels (162 MB), the Eastern Kingdoms to 3058 × 5779
    (91 MB).
  - Larger zones lie lower, so cities sit on top of the zones around them.
  - Each layer's position is locked (`--unlocked` to leave them free), so a stray drag with
    the move tool can't shift a zone; painting and masks still work.
  - The art is opaque out to its parchment edges: where zones overlap, the upper one covers
    the lower until its edges are faded.
- **Beside each file:**
  - `<continent>.jpg`, the layers merged as they lie;
  - `<continent>.ron`, the world rectangle the canvas covers (`origin`, `right` and `down`,
    as for a zone map). An image exported from the whole canvas lines up with the zones
    through it, resized or not, as long as it isn't cropped.
- **The file:** `crates/cli/src/psd.rs` writes a minimal PSD: RGB at 8 bits, a pixel layer
  per image with its transparency and position lock, PackBits-compressed rows, and the merged
  image for readers that don't read layers. Opened in Photopea 2026-12-02: every layer named
  and in place.
- **Hand work kept:** the command stops if a continent's PSD is already in the folder, as it
  may hold merging done by hand; `--overwrite` replaces it.
- **On the web map:** `wgm web-data --continent out/continents/kalimdor.psd` reads the
  merged image the PSD was saved with (Photopea saves one, with its transparency), or an image
  exported from the whole canvas, and places it by the `.ron` beside it.
  - It is written as `maps/continent-<map id>-<hash>.jpg` (quality 82; Kalimdor 5.9 MB),
    its transparent parts filled with the map's background under art (`#1b1a16`), and listed
    with its corners in `maps/continents.json`.
  - The guide map draws it under everything on its continent, instead of the zones' own art
    and outlines.
  - Without `--dataset`, web-data writes only the continent art and leaves the datasets as
    they are (the testers' carries the navigation graphs); `--maps` needs `--dataset`.
- **Hosting:** fine, credited as above: joining the maps isn't the altering the terms mean.

#### Composed by program (`wgm compose-maps`)

Our own continent maps, with none of OpenMap's assets: `wgm compose-maps --dataset
out/dataset.ron --client <install>` (QuestieDB from `cache/questie/`) composes the `zones/` art over
the client's terrain into one image per continent, with the `.ron` that places it
(`out/composed/kalimdor.png` and `eastern-kingdoms.png`), for `wgm web-data --continent`.
About 15 seconds for both. At 0.3 pixels a yard (`--scale`) with 1200 yards of sea round the
zones (`--margin`), Kalimdor is 4857 × 7412 pixels (5.6 MB as the web's JPEG) and the Eastern
Kingdoms 3778 × 6499 (4.3 MB). `--owners` also writes whose land each pixel is
(`<continent>-owners.png`). The code is `crates/cli/src/compose_maps.rs`.

- **Whose land:** every terrain chunk names its area, and QuestieDB's `areaIdToUiMapId` gives
  its zone map (through `subZoneToParentZone` for areas it lacks). The owners are blurred over
  45 yards, so neighbouring zones' art fades into each other along their real border, not
  along the maps' rectangles.
- **Frames:** a zone map's burnt paper edge never shows, and its art fades in over a band
  whose start wobbles with noise, so no straight frame lines show. Where a zone's own map
  stops, or on land nobody owns, the other maps that show the spot fill in, the one deepest
  inside its frame foremost. A city is drawn from its zone's map where that reaches, else from
  its own (Orgrimmar, north of Durotar's frame, shows its city plan).
- **The sea:** the continent's commonest liquid (1250 on both). The zone maps' own sea is kept
  to 80 yards off the coasts and gone by 220. Past that the sea is painted:
  - its colour the maps' own sea 100 to 500 yards off the coasts, carried outward;
  - in large blotches, bluer near the coasts and warmer farther out;
  - on mottled, grainy paper, with wave strokes along the coasts.

  Flat dry ground at exactly 0 counts as sea: the world's last tiles have a dry band along
  their outer edge.
- **Land no map shows** is painted in the colours of the maps round it, shaded by the
  terrain's heights (lit from the north west, 35° up). So far that's the land with no area
  south of Mount Hyjal, the Gates of Ahn'Qiraj south of Silithus's map, and in the Eastern
  Kingdoms the areas no zone map has (17065, 17066, 408, 16757 and a few small ones).
- **Left:** the image's rectangle still ends hard against the page; painted land is plainer
  than the art; Winterspring's purple sea tints the painted sea off its coast. On the
  testers' site since 2026-12-03: these are the continent maps the web map hosts.

#### OpenMap's world tiles (trial, closed)

Closed 2026-12-03: our composed maps (above) are hosted instead, so this stays a local trial.

The OpenMap addon already draws every zone's map onto the world map with the edges blended,
and ships it baked: `Media/Textures/Forever/MapZones/<i>_<j>.blp`, 223 tiles of 512 pixels
(BLP2, DXT5), laid out in `Data/Forever/ZoneArt.lua`. `wgm openmap-tiles --openmap <OpenMap
dir> --dataset out/dataset.ron` (`--maps zones` for the zone art) stitches them into one image
per continent with the `.ron` that places it (`out/openmap/kalimdor.png` and
`eastern-kingdoms.png`), ready for `wgm web-data --continent`. Tried 2026-12-03 on the local
dev site only.

- **Placement:** 16 pixels a world map unit; tile (i, j) covers 510 / 16 units from i and j
  times that across and down the world map's art (1002 × 668 units), its edge pixel on each
  side repeating its neighbours'. The world map's place on each continent is the classic
  clients' (HereBeDragons' table, and the dump's map 947 corners agree). Laid over our own
  stitched zones, roads and names line up to a few yards.
- **Size:** Kalimdor 5100 × 8670 pixels (0.357 a yard), the Eastern Kingdoms 4590 × 8160; as
  web JPEGs 6.8 and 5.6 MB.
- **What the tiles hold:** Blizzard's zone art as OpenMap's map draws it, with Quel'Thalas
  and Gilneas drawn in from Blizzard's other maps, and Santiago Reyes's paintings of the gaps
  between zones (`MapGapFill/`, baked in: Stitch.lua's "the baked tiles have them in"). Not
  the sea, and not the cities: each city's map rectangle is left open (a black hole round
  Orgrimmar once made a JPEG), and the zones' banners for Thunder Bluff and Undercity are cut
  out.
- **What's painted round them,** in OpenMap's own layers (`Map/Stitch.lua`), from its
  textures: the sea (its colour `SEA`, the world's and continent's colour fields
  `MapSeaField/` faded at their edges by `MapFeatherWide`, the crackled paper `MapSeaDark` and
  `MapSeaLight`, the coastal wave strokes `MapHatch` through `MapCoast/`), the land's colour
  field (`MapLand/`, tinted and greyed a little as OpenMap does) and the blank paper on land no
  zone covers (`MapPaper` through `MapGapLand/`, `ns.MapGaps`). Where the tiles leave a hole,
  each zone's own map from `zones/` fills the land (larger zones lower, only its outermost
  edge faded, without its banner for a city: `MapBannerHole/`), then each city's own map cut
  down to the city (`MapCityMask/`, `ns.MapCityCuts`). Over everything, the zones' banners for
  the cities (`MapBanner/`, `ns.MapBanners`), as OpenMap draws them at every zoom.
- **Permission:** the art is Blizzard's, the compositing and the textures it's painted with
  are OpenMap's tools' work (`tools/map-preview/`, not shipped in the addon; the addon's
  `Media/Textures/Forever/NOTICE.md` says where each comes from), and the gap paintings are
  Santiago Reyes's, which he lets OpenMap use. Hosting it would have needed OpenMap's
  author's permission, and through them Santiago Reyes's; the files stay in the ignored `out/`
  folder.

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
text. The licence is committed verbatim in `licenses/OpenMap-MIT.txt`; `wgm import --openmap`
puts it in the dataset's `meta.notices`, and the web app ships it next to the page and links
it from the footer. Its map textures are Blizzard's (and one set a player's), and we don't host
them; the zone map art comes from the `zones/` images (above), `wgm compose-maps` uses none of
OpenMap's, and `wgm openmap-tiles` reads OpenMap's only locally, for a trial since closed (above).

Wowhead content: ship only derived numbers (XP, drop rates), never page content.
**(verify)** that this is acceptable to Wowhead before the first public release.
