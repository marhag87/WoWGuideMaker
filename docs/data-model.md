# Data model

The `model` crate (`crates/model`) defines the dataset everything else works on. It is pure data
plus validation: no I/O, and it builds for `wasm32-unknown-unknown`.

## Dataset

```
Dataset
├── meta: DatasetMeta          name, version, description, licence notices
├── quests: QuestId → Quest
├── npcs: NpcId → Npc
├── objects: ObjectId → GameObject
├── items: ItemId → Item
├── taxi_nodes: TaxiNodeId → TaxiNode
├── taxi_paths: [TaxiPath]     directional: a two-way connection is two paths
├── transports: [Transport]    boats, zeppelins, airships, portals; one direction each
├── zones: UiMapId → Zone       zone maps, for zone-percentage coordinates
├── zone_hints: ZoneHints       which zone a position is in: the terrain's, and from spawns
├── enclosures: [Enclosure]     areas left only through their exits (mesas), hand-made
├── travel_spells: [TravelSpell] class teleports and portals, hand-made
├── navigation: [NavGraph]      how to get around on foot, per map, from the client's terrain
│                              (one binary block each; see pathfinding.md)
└── dungeons: DungeonId → Dungeon  instances: entrance, levels, quests, what's found inside
```

- **Maps:** all maps are `BTreeMap`, for deterministic iteration. They serialize as plain lists
  of entities, each carrying its own `id`, and deserializing rejects duplicate ids.
- **Ids:** each entity kind has its own newtype (`QuestId(u32)`, `NpcId(u32)` and so on), so ids
  can't be mixed up. `Display` prints the kind: `quest 90001`.

## Main types

| Type | Notes |
|---|---|
| `Quest` | `level` (drives XP falloff), `min_level`, `xp: Sourced<u32>`, `starts` / `ends` endpoints, `objectives`, `requirements`, `prerequisites`, `parent` (a step of another quest, QuestieDB's `parentQuest`: offered only while that quest is in the log, whose work waits until it is handed in; Witch Doctor Unbagwa's Stranglethorn Fever, whose Gorilla Fangs summon Mokk the Savage for Fin Fizracket's), `provided_items`, `needs` (items each character must get before the work, which the quest neither gives nor asks for: QuestieDB's required source items, where the data has a source; The Sacred Flame's Etched Phial, carried by the Raynewood dryads and filled at the Ashenvale Moonwell), `rewards`, `tags` (`QuestTag`, below), `suggested_group`, `time_limit` (timed quests: seconds from accept to turn-in) |
| `QuestTag` | `Elite`, `Escort`, `Dungeon`, `Raid`, `Pvp`; `UnknownWork` (the data doesn't list what the quest wants done, so it's never planned); `HandIn` (a book picked up and handed in at once: it starts only at the book's object and the book is its provided item, so guides say to pick it up, not to accept it) |
| `Endpoint` | `Npc`, `Object`, or `Item`. An item is only valid as a start (item-started quests) |
| `Objective` | `Kill` (credit shared in a group), `KillAny` (credit from any of several NPCs), `Collect` (per member), `Interact` (use an object), `Explore` (reach a point, optionally using the quest's item there), `Escort` (take an NPC to a point or stand by them through their event: QuestieDB's end trigger, when its text or the quest's objective text says escort, protect, defend, escape, safety or rescue; the trigger's text comes along, "Erland must reach Rane Yorick"; QuestieDB has no escort flag, and its party-accept event flag also marks quick scripted events such as Mulgore's well cleansings), `Talk` (speak with a friendly NPC; Questie stores these as creature targets, the importer converts them), `UseOn` (use an item on a creature without killing it, such as taming with a Taming Rod; from creature targets Questie marks as interactions, with the item the quest provides), `Cast` (cast a spell wherever you are: QuestieDB's spell objectives, such as Forever's The Goddess Provides asking a Night Elf to cast Elune's Light and Shadowmeld; QuestieDB has the `SpellId` but no name, so the quest's objective text comes along to name it). Counts are `Sourced<u16>`, since imported counts are guessed from quest text |
| `Requirements` | `races`, `classes` (empty means anyone), and an optional `skill` minimum (a quest needing one is never planned: professions aren't). Races include Forever's `SkyborneAlliance` and `SkyborneHorde` |
| `Prerequisites` | `all_of`, `any_of`, `exclusive_with` (not part of the prerequisite graph): QuestieDB's `exclusiveTo` (breadcrumb pairs), and for a breadcrumb the quest it leads to (`breadcrumbForQuestId`, or the target's `breadcrumbs`), since the game stops offering a breadcrumb once you have its quest or have done it (Lost Deathstalkers after Wild Hearts) |
| `Npc` | `level: LevelRange`, `rank` (elite and so on), `spawns`, optional `respawn`, `services` (innkeeper, flight master, class trainers, vendor, auctioneer), `friendly_to` (factions; empty when unknown), `trains_up_to` (a class trainer that teaches only up to a level: the starting areas', 6, from `trainers.ron`) |
| `GameObject` | `spawns`, optional `respawn` |
| `Item` | `sources`: `Drop { npc, chance }`, `Object { object, chance }`, `Vendor { npc }`, `WorldDrop { source }` (any mob in a level range, a very low chance: never farmed, found by `wgm import` or listed in `world_drops.ron`) or `Auction { source }` (players sell it at the Auction House). `obtainable()` is whether it has a source other than the last two. Empty for items only handed out by quests. `spoils`: how long it lasts once looted, for the few that don't last for good (the Undamaged Venom Sac, 30 minutes) |
| `TaxiNode` / `TaxiPath` | Flight network; path `length` in yards, and an optional measured `time` in seconds |
| `Zone` | A zone map (`UiMapId`, name, map) and its world placement, for zone percentages. `Dataset::zone_at` picks the zone a position is in (see below) |
| `Enclosure` | An area left and entered only through its `exits`: `zone`, `outline` and exits as zone percentages (no outline: the whole zone), `exit_seconds` (elevators), `source`, `note` |
| `TravelSpell` | A class teleport or portal: `name`, `class`, `min_level`, `portal` (takes the group), `faction`, the landing `zone` and spot `at` (zone %), `source`, `note`. From `data/forever/travel_spells.ron` |
| `Transport` | A boat, zeppelin or airship trip, or a step through an in-world portal (`TransportKind::Portal`), one direction: `kind`, `route`, `from` and `to` docks, optional `faction` and where it comes from (`faction_source`), an optional `npc` to talk to where no portal is stepped into (Sanath Lim-yo's teleport up Xylem's tower), and `loading_screen` for a ride out of sight between its ends (OpenMap draws it in pieces: Grom'gol's zeppelin to Undercity), timed like one between maps |
| `WorldPortal` | A hand-made in-world portal, one direction: `route`, `from` and `to` (`ZoneSpot`: zone and spot as zone %), `faction`, optional `npc` (an NPC's teleport), `source`, `note`. From `data/forever/portals.ron`; `wgm import` adds each as a `Transport` |
| `Dungeon` | An instance, by QuestieDB's area id (`DungeonId(718)`, Wailing Caverns): `entrances` (its portal, where its spawns inside are placed), `levels` (the group finder's), `raid`, `quests` (QuestieDB's quests sorted under it, or under an area named like it where they are done inside: Ruins of Lordaeron's), `npcs` and `objects` found inside (some live outside too, like the Deviate creatures of the outer cave), an optional hand-made `run`, and `summons` |
| `DungeonRun` | What a full clear by a group of five at the dungeon's level kills: `kills` (elites), `mob_levels`, `source`, `note`. From `data/forever/dungeons.ron`; a dungeon without one isn't planned. How long a run takes is a setting (`sim::DungeonRuns::minutes`: an hour unless a plan file sets it) |
| `DungeonCorrection` | An entry of `data/forever/dungeons.ron`: `id`, `name` (checked against QuestieDB's, or the group finder's for a dungeon QuestieDB lacks), `run`, `wing_of` for a wing run on its own (Scarlet Monastery's, Dire Maul's, Blackrock Spire's, Stratholme's), and `summons` |
| `Summon` | A boss called up with an item, by hand: Zul'Farrak's Gahz'rilla, with the Mallet of Zul'Farrak (the player: "you need it to summon Gahz'rilla"). `npc` (one of the dungeon's), `item`, what it is made `from` and where (`at`, and the `place` for guides: the Sacred Mallet Qiaga the Keeper drops, used at the Altar of Zul), `chance` (`from`'s drop rate by hand, where QuestieDB has none), `source`, `note`. One in the group needs the item, and it is kept after ("Only one person in the party needs to have it. And you keep it after use"); see [planner.md](planner.md#dungeons) |
| `WingOf` | What makes a wing of a dungeon QuestieDB has as one (Scarlet Monastery's): the `dungeon` and its `name`, and the `npcs` and `objects` found in that wing only. The import makes the wing a dungeon of its own (see [data-sources.md](data-sources.md#dungeons)) |
| `ObservedCount`, `XpCorrection`, `DropCorrection`, `ItemDuration`, `WorldDrop`, `HiddenQuest`, `TransportFaction` | The other hand-made inputs of `wgm import`, from `data/forever/`: objective counts seen in game or on Wowhead (`objective_counts.ron`), quest XP QuestieDB lacks (`quest_xp.ron`), loot chances where the imported ones are wrong (`drop_rates.ron`), how long quest items last that spoil (`item_durations.ron`), items any mob may drop that are never farmed (`world_drops.ron`, besides those the import finds), quests kept out (`hidden_quests.ron`), which faction may take a transport route (`transport_factions.ron`) |

Class quests are quests with a non-empty `requirements.classes`. There is no separate flag.

### Which zone a position is in

Guides show positions as zone percentages, so each position needs a zone. Zone maps are
bounding rectangles that overlap their neighbours a lot, and the game decides the real zone
from the terrain's areas. Picking the smallest map containing the point was wrong for a
quarter of all spawns, e.g. Red Cloud Mesa came out as Dustwallow Marsh.

`Dataset::zone_at` therefore asks, in order:

1. **The terrain (`ZoneChunks`):** imported with `--client`, every terrain chunk (33⅓ yards a
   side) of the three continents names the area it is part of, the game's own borders. Its
   zone is the area's zone map, or its parent area's (QuestieDB's `areaIdToUiMapId` and
   `subZoneToParentZone`), kept as runs along each row of chunks (about 11,000 runs, 150 KB of
   the dataset). The chunk's zone wins if its zone map contains the point.
   - **Indoors:** a zone with QuestieDB spawns that no chunk is lies under ground or indoors
     (Undercity under Lordaeron's ruins, Ironforge inside its mountain), and the chunk above
     names the zone outside. Positions have no height, so where the nearest hint cell (below)
     is in such a zone (`ZoneHints::indoors`), it wins over the terrain.
2. **Hint cells:** QuestieDB gives every spawn's zone. The importer cuts the world into 50-yard
   cells and keeps each cell's most common zone. The nearest cell within 2 cells whose zone map
   contains the point wins.
3. **Margin:** otherwise, of the zone maps containing the point, the one it is furthest inside.

The hint cells alone missed where spawns are few: the road from the Barrens down to the Great
Lift has none within 100 yards, and the margin rule put it in Dustwallow Marsh, so guides said
"Out of The Barrens into Dustwallow Marsh" and straight back (the player: "This zonechanging is
strange").

On held-out spawns this gets QuestieDB's zone back 99.3% of the time; without the terrain
99.7%, the margin rule alone 86.7%, the smallest map 74.6%. QuestieDB's zone isn't the truth
here: it names one zone for each NPC, and the spawns it disagrees with lie along borders
(Hillsbrad Foothills' NPCs standing in Alterac Mountains, the Blasted Lands' in the Swamp of
Sorrows); the import report lists the commonest. The hint cells are about 36,000, 1.5 MB of
the dataset.

## Provenance

Values that come from imperfect sources are wrapped in `Sourced<T> { value, source }`. That
covers quest XP, objective counts, drop chances, respawn times, quest time limits, and flight
lengths and measured flight times. `Source`
names the origin:

- `Fixture`, `Manual`;
- `Questie`, `Wowhead`, `WarcraftDb`, `ClientDb`;
- `Formula`;
- `Heuristic` (guessed by the importer, the least trustworthy);
- `QuestieTrace` (measured in game by QuestieTrace users);
- `OpenMap` (flight lengths and times from OpenMap);
- `Log` (measured by our own logging addon).

Structural facts derived from QuestieDB fields (elite tags, trainers found by subtitle, vendor
sources, a quest level raised to its minimum level) and the fixed 20-yard radius of explore
objectives aren't wrapped; the import report counts each kind. No drop chance has a sample
size yet: Questie's Wowhead rates come without one, so the simulator's Beta posterior
([simulation.md](simulation.md)) waits for Wowhead or our own logs.

`DropChance { chance, samples }` keeps the sample size, so the time model can trust a 40-kill
estimate less than a 2,100-kill one.

## Units

- Positions are `Position { map, x, y }` in world yards. The importer converts zone
  percentages.
- Respawn times are in seconds.
- Money is in copper.

## Validation

`Dataset::validate()` returns every `Issue` in a deterministic order. An empty result means the
dataset is usable. It checks:

- unknown references: NPCs, objects, items, quests, flight nodes;
- quests with no start or no end, or an item used as an end;
- NPCs or objects a quest needs that have no spawns;
- items a quest needs the player to loot that have no loot source;
- `min_level` above the quest level, invalid NPC level ranges, objectives with count 0;
- drop chances outside `0..=1`;
- cycles in the `all_of` / `any_of` prerequisite graph that make quests impossible: a cycle
  through one `any_of` alternative is fine while another alternative can be done;
- enclosures in an unknown zone (travel would ignore them, and the wall would vanish);
- travel spells landing in an unknown zone;
- dungeons with no entrance, or naming unknown NPCs, objects or quests;
- unknown items to use on creatures (`UseOn`).

The importer's validation report (see [data-sources.md](data-sources.md#reports))
builds on this.

## Test fixture

`crates/model/fixtures/thornvale.ron` is **Thornvale**, a fictional starting area with 51 quests.
It is hand-made, not game data, so it carries no licensing concerns. It covers:

- every objective type, including `KillAny` with a heuristic count;
- quest chains;
- a breadcrumb pair;
- an item-started quest;
- provided items;
- Warrior and Mage class quests, and a Mage breadcrumb to a quest far above its level;
- an elite duo quest;
- drop rates with large and small samples;
- a vendor source next to an object source;
- a long-distance turn-in reached by flight, with one measured flight time;
- a boat between the two towns, one direction Alliance-only;
- two timed delivery quests, one with enough time and one without;
- a quest whose item spoils ten minutes after it is looted (Fresh from the Reef), as the
  Undamaged Venom Sac;
- a dungeon, the Hollow Barrow: a pre-quest, a kill and a drop inside, a quest started by the
  boss's drop and its follow-up outside, an escort given and done inside (Out of the Barrow,
  as Willix the Importer), and a hand-made run;
- a quest started by a world drop, never planned unless held (The Tarnished Locket);
- an auctioneer in Highport, a Mage quest asking for a rare drop bought there (Stones of
  Power), and an item both farmed and sold there (Wolf Pelt);
- a wing of it run on its own, the Barrow Crypt, sharing a quest with it (The Barrow Lords),
  and with a quest whose chain goes through the Hollow Barrow's run (Down to the Crypt);
- a mage's teleport and, later, portal to Highport;
- an item a quest wants one of, which drops for the whole group (The Bandit Captain's Seal);
- hidden markers to visit with the quest's item used at each (Beacons on the Ridge);
- a book picked up from an object and handed in (`HandIn`, The Thornvale Chronicle);
- a step of another quest (`parent`): the parts that summon The Marsh Horror, handed in to
  Hedge Witch Morwen while its quest is in the log.

Other crates load it through the `fixture` feature:

```toml
[dev-dependencies]
model = { workspace = true, features = ["fixture"] }
```

```rust
let data = model::fixture::thornvale();
```

## Not modeled yet

These get added when the simulator needs them:

- bag space and stack sizes;
- gear effects of reward items;
- vendor inventories.
