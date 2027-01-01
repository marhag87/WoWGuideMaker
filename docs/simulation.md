# Simulation

The simulator (`crates/sim`) plays out a route step by step and predicts time, level and XP.
The planner uses it as its scoring function. It is pure and deterministic: everything is
an expected value, and nothing is rolled at random. A 25% drop simply costs 4 kills per item.

It builds on the travel network (`crates/travel`). Both build for the web (WASM).

## Travel (`crates/travel`)

A `Network` is built for one traveller situation:

- faction;
- mounted or not;
- which flight points can be used: `FlightAccess::All`, `None`, or a `Known` set;
- what lets it through walls (`Traveller::passes`): the keys held, whose locked doors are gone
  through over the navigation graph, and the standings everyone has, whose tunnels are
  (Timbermaw Hold's from Unfriendly); the others stay shut (docs/pathfinding.md, "Locked
  doors").

It collects **hubs** (usable flight nodes and transport docks) and precomputes the fastest
time between every pair with Floyd–Warshall (60 to 90 hubs with the full flight network). Four kinds of link connect hubs:

| Link | Time |
|---|---|
| Running (same map) | over the dataset's navigation graph where it covers both ends (see [pathfinding.md](pathfinding.md)), else distance × `winding` through the enclosures' exits; ÷ speed. Speed is `run_speed`, plus `mount_bonus` when mounted |
| Flight | the fastest chain of flight paths, connections included: measured times, or length ÷ `flight_speed`, plus `flight_overhead` once per flight (not per hop) |
| Boat / zeppelin / airship | `transport_wait` + distance ÷ `transport_speed`, or `transport_crossing` through a loading screen: between maps, or on one map out of sight between its ends (`Transport::loading_screen`, Grom'gol's zeppelin to Undercity; the player, sent by Orgrimmar: "Instead I should take the zep from grom'gol directly to uc") |
| In-world portal, NPC teleport | `world_portal_seconds` (1 s: no cast, no wait, only the loading screen); Rut'theran Village's portal, Sanath Lim-yo's teleport up Xylem's tower |

A query from A to B takes the best of two options:

- run all the way;
- run to one of the nearest hubs (or cast a usable teleport), take the best hub-to-hub
  connection, then run from one of the hubs nearest B.

Runs over 2,500 yards in a straight line first count at a floor (0.8 of the straight line at
full speed), and only the best way so far is worked out over the graph, until it is all real
(`Network::best`). `route()` returns the legs (run, fly, transport, teleport) that guides and
the map use, and `straight`: pieces run in a straight line on a map that has a graph, a bug
wherever it shows. Steps report them (`StepReport::straight`), and `wgm plan` and `replan`
print them as warnings.

**Enclosures** (`Dataset::enclosures`) are areas that can only be entered or left through their
exits, like Red Cloud Mesa around Camp Narache with its one ramp. A run into or out of one goes
through its best exit, and the route's legs include the exit as a waypoint, so kills and
pickups along the way follow the real path. They are hand-made, in
`data/forever/enclosures.ron`; see [data-sources.md](data-sources.md#enclosures).

**Plainsrunning** (Forever's Tauren racial): running speed builds up by 2% every 5 s, up to
+60% after 150 s. Every run leg starts from no bonus, since stops reset it; kills on the way
in the middle of a leg don't (a simplification). Assumed
not to apply when mounted **(verify)**.

**First measurement:** Camp Narache to Kaga Wildhoof in Bloodhoof took 2:40 on foot with
Plainsrunning. With the mesa's exit and winding 1.3 the model predicts 2:33. A straight line
would have predicted about 1:05.

The simulator keeps networks for walking and riding, and switches when the character reaches
`mount_level`.

**Flight points:** the state holds the flight points each character knows
(`MemberState::flights`),
and flights only connect those. With `FlightAccess::All` that is every flight point of the
faction from the start; with `None`, none; with `Known(set)` the set plus the race's home
city's (`Race::home_flight_points`: Stormwind, Ironforge for dwarves and gnomes, Rut'theran
Village and Auberdine for night elves (the player, 2026-12-12: "Night Elf starts with
Rut'theran Village and Auberdine unlocked"), Undercity, Thunder Bluff, Orgrimmar for orcs and
trolls; for Skyborne, who start on Zephras Isle with no flight point there, Stormwind or, for
the Horde, Thunder Bluff and Orgrimmar, the player, 2026-12-12), and
`Step::FlightPath(npc)` goes to a flight master and learns its flight point (the accept time,
4 s). Networks are built when first needed, one per set of known flight points, usable
travel spells and door keys held, walking and riding, and kept for the simulator's lifetime.

**Standings:** each character's standing with the factions followed, which open a way or quests
(`MemberState::reputation`, in the game's points, for the factions in
`Dataset::reputations`): their start value at first, then each quest handed in adds its
reward with them (`Rewards::reputation`) and each kill adds what one gives, weighed like the
kill's XP for a group (`World::kill_reputation`). Timbermaw Hold's tunnels
(`World::gate`, from the graphs' links) are gone through only when everyone stands high enough
(`Simulator::opens`); `Simulator::short_of_gate` says how far the furthest behind is.
`restore` takes a character's standings from its snapshot (`Snapshot::reputation`, the game's,
which the addon reads since 2026-12-07), so kills beyond the quests count. A snapshot without
them (an older addon, or a faction it doesn't list) has them worked out from the quests handed
in, their kill objectives, and the kills in the log, which leaves a grind for reputation out.

**Door keys:** a locked door with a key (the Searing Gorge gate's, `World::door_keys`, from
the navigation graphs' links) is gone through when anyone in the group holds the key
(`MemberState::held`): whoever has it unlocks the gate and the rest follow **(verify** that
it stays open for them**)**. A key is held from the snapshot's bags (the keyring is scanned
with them) or from handing in the quest that gives it (`Rewards::items`: At Last!), and the
travel network changes from then on. The planner doesn't go out of its way for a key: the
quests that give it are planned for their XP like any other (docs/pathfinding.md, "Locked
doors", for what the key is worth).

## World (`sim::World`)

Built once from the dataset:

- **Hotspots:** each NPC's and object's spawns are clustered greedily into groups. Spawns within
  200 yards of the densest spawn form a group, and that repeats on the rest. Each hotspot keeps
  its center, spawn count, average spacing between spawns, and radius (to its farthest spawn,
  at least 15 yards), and the spawn nearest the center, where walks there end: the center
  itself can be off the spawns' ground (Stolen Freewind Supplies lie on the floors of
  Roguefeather Den, their center on the cliff over it, reached only from the Feralas rim: a
  4.7 km way for a 634-yard gap). Travel times between camps run spawn to spawn; guide maps
  draw the area round the center. Spawns listed twice at exactly
  the same spot count once (QuestieDB has some, mostly herbs and ores). A grid makes this fast:
  about 0.1 s for the whole dataset.
- **Drop tables:** for each NPC and object, the items it gives and the expected chance per kill
  or use. With a known sample size, the chance is the mean of a Beta posterior under a uniform
  prior, so small samples count for less. No chance counts as less than 1%.
- **Who drops an item:** a mob counts as dropping it only at no less than a tenth of the
  item's best dropper's chance (`FAIR_DROP_SHARE`, `World::fair_drop`). Elder Mottled Boars
  drop Fizzle's Claw once in 40,000 kills, 1% after the floor; Fizzle Darkstorm 88 times in
  100. Until 2026-12-11 every boar killed on the way counted a hundredth of a claw, boars
  were killed on the way for it, and after Fizzle died a boar, scorpid and crocolisk camp
  was farmed for the rest. The others aren't killed for it, on the way or at their camps,
  no camp is built round them, and their kills don't count towards it; the planner doesn't
  count them as work nearby either.
- **Quest XP estimates:** quests imported with no XP (`Heuristic`, value 0) get the median XP of
  quests at the same level, or at the nearest level that has XP data (the higher one on a tie).

## State

```rust
struct State {
    time: f32,                  // seconds since start
    position: Position,         // the group stays together
    cleared: Vec<Cleared>,      // spawns killed (on the way or at a camp), until they respawn
    members: Vec<MemberState>,  // one per character, the main first
    away: Option<Away>,         // a character off alone (Step::Alone) until it's back or everyone hearths
}

struct MemberState {
    level: u8,
    xp: u32,                    // into the current level
    rested: u32,
    bind: Option<Position>,     // hearthstone
    hearth_ready_at: f32,
    log: Vec<ActiveQuest>,      // ≤ 40, with progress per objective
    completed: BTreeSet<QuestId>,
    trained_level: u8,          // level class spells were last trained at
    flights: BTreeSet<TaxiNodeId>,          // flight points known
    ran: BTreeSet<DungeonId>,               // dungeons run on this route (not in snapshots)
}
```

`Settings` give the characters (`members`, the main first; solo is a group of one) and where
the group starts, and how it runs dungeons (`dungeon_runs`: minutes at each, an hour unless
set). Each `Member` has a race, class, flight access, start level and
starting rested XP. Each step applies to every character it can; see
[groups.md](groups.md).

## Steps

A route is a list of `Step`s. Route files are RON (`sim::RouteFile`: name, settings, steps);
see `routes/`.

| Step | Effect |
|---|---|
| `Accept(q)` | Checks the rules, travels to the nearest giver, accepts |
| `Complete(q)` | Does each unfinished objective (below) |
| `TurnIn(q)` | Needs objectives done; travels to the nearest turn-in, gains quest XP with falloff |
| `SetHearth(npc)` | Travels to an innkeeper and sets the bind point |
| `Hearth` | Teleports to the bind point; then on cooldown. With a minute or less to go
(`hearth_wait_seconds`), it waits for the stone; with more, the step fails |
| `GoTo(position)` | Travels there |
| `Abandon(q)` | Drops the quest from the log; it can be accepted again |
| `Train(npc)` | Travels to a class trainer for the character's class and faction, trains (`train_seconds`): the spells up to the character's level, or up to the trainer's `trains_up_to` (a starting area's, 6) |
| `FlightPath(npc)` | Travels to a flight master and learns its flight point (`accept_seconds`) |
| `Auction(npc)` | Travels to an auctioneer of the character's faction, and everyone buys what the quests in their logs still need from the Auction House ([buying there](#the-auction-house)): `auction_seconds` each, and `buy_seconds` for each kind of item. Nothing to do when nothing is needed. The report's `bought` lists the items |
| `Alone(character, step)` | That character does the step by itself, the others waiting; it stays away (`State::away`) until a step of its own ends within 5 yards of where they wait (`REJOIN_YARDS`; the report's `rejoined`) or everyone hearths, and nothing else goes on meanwhile |
| `Dungeon(d)` | Travels to the dungeon's entrance, then stays the settings' time there (`Settings::dungeon_runs.minutes`: an hour unless a plan file sets it, the same for every dungeon), getting a group together and running it all the way. Its kills (`run.kills` elites of `run.mob_levels`) give XP as shared by five, at the group's highest level, the others found for it taken to be that level. Every objective of the quests in the log done on what's found inside (kills, drops, objects, words, uses) is done: a full run gets them all. An item found outside too, for a quest that isn't the dungeon's, counts only when the run's kills and chests are expected to give as many as the quest asks for (`World::done_inside`): two chests and a captain that may carry a Jade don't. Quests started inside are taken first, by everyone who can, so their work there is done on the same run: by an item dropped inside (The Glowing Shard, from Mutanus), or by an NPC or object found only there (Willix the Importer, whose escort ends at the door). Spots and escorts' ends within their radius of the entrance count as inside (`model::Dungeon::reaches`). A boss summoned with an item (`model::Summon`, Gahz'rilla) comes only when someone has the item: its objectives are left otherwise. Ends at the entrance. The report lists the objectives it did (`done_inside`) and the quests it started (`started`), for guides |
| `Fetch(item)` | Gets the item a dungeon's boss is summoned with, in two steps. First what it is made from: kills for it (the Sacred Mallet, from Qiaga the Keeper), and the main keeps it. Then the item itself: whoever has what it is made from goes where it is made (the Altar of Zul), makes it (`interact_seconds`) and keeps it. The whole group takes part in both. The second's report names what it used in `from_bags`, and the guide says "from your bags" when no step before looted it. With nobody having what it is made from, the second kills for it first. Fails with `Held` when someone has the item already (for the first step, either of the two), and `SummonsNothing` for an item no boss is summoned with |
| `Earn(npc, faction)` | Kills the mob at its camps until everyone stands high enough with the faction to go through its walls (Unfriendly with Timbermaw Hold), in rounds worked out from the reputation still to go. Nothing to do when everyone does; `NoReputation` when its kills give the faction none |
| `Grind(npc, level)` | Kills the mob at its camps until everyone is at the level, as a kill objective does (camp by camp, waiting for respawns, rested XP, XP shared by level, credit for quests in the log), in rounds worked out from the XP still to go. Nothing to do when everyone is there already; `NoXp` when the mob gives someone no XP. `Simulator::grind_candidates` lists the mobs to grind at from here, quickest first: normal mobs hostile to both factions or neutral beasts (`Npc::attackable`), from one above gray to one above the lowest character, in camps of 3 or more on this map; every one weighed as the crow flies first (`crow_estimate`), the 12 quickest over the travel network |

`Accept` checks, in this order:

1. not already done or in the log;
2. not a quest whose work the data doesn't list (`QuestTag::UnknownWork`: `UnknownWork`, which
   `Complete` refuses too; such a quest counts as done only when the snapshot says it's
   finished);
3. log not full (40);
4. minimum level;
5. race and class;
6. no profession needed (`MissingProfession`: professions aren't planned);
7. the standings it asks for (`Standing`): at least `min_standing`, at most `max_standing`,
   and `reach_standing` already, as reputation isn't earned for a quest (Magram Alliance's
   Friendly with the Magram never is). Factions not followed count as Neutral
   (`MemberState::standing`), so Neutral or less is there and anything above is not. A quest
   in the log with a standing to reach is handed in once the standing is there, or the
   snapshot says the quest is complete. Until then `Complete` of it fails with `Standing`:
   the standing isn't its work. `Complete` also fails (`ObjectivesIncomplete`) whenever it
   would leave the quest undone for someone who has it, so a step doing nothing can't be
   taken over and over;
8. `all_of` and `any_of` prerequisites;
9. `exclusive_with`;
10. for a step of another quest (`Quest::parent`), that quest in the log (`ParentNotActive`).

A failing step returns a `StepError` and leaves the state unchanged.

**Steps of a quest** (`Quest::parent`): the quest's work waits for them. Witch Doctor Unbagwa
summons Mokk the Savage, whose heart Fin Fizracket's Stranglethorn Fever asks for, only for the
10 Gorilla Fangs his own Stranglethorn Fever asks for (the player: "Heart of Mokk needs fangs to
summon"). Until everyone who has the quest has handed in its steps, `Complete` and `TurnIn` of
it fail with `StepPending`, it doesn't count as complete, kills, uses and dungeon runs don't
count for it, and its mobs aren't killed on the way (a guide once sent the player after Mokk on
the way to Unbagwa). `Simulator::pending_steps` lists the steps still to hand in. A step's XP is
never estimated (`World::quest_xp`): QuestieDB has XP for few of them, as they are repeatable,
and the quest they are a step of is what's worth doing.

**Professions** aren't planned: they give little XP and are done on the side. A quest with a
skill requirement (every Camping 101 but Cooking's) is never accepted. Characters had
professions, trainers taught them, reward books and skill objectives were modelled; all of it
went on 2026-11-30.

**Timed quests** (`Quest::time_limit`) must be turned in within the limit after accepting. A
step that runs the clock out fails with `TimeExpired`, so a route that dawdles is invalid.

**Items that spoil** (`Item::spoils`, the Undamaged Venom Sac's 30 minutes) work the same way
from when they are looted: each character's state keeps the clock of each of its quests'
(`MemberState::spoiling`) until the quest is handed in or dropped. When the quest's own work is
only that item, the clock starts as the first of them drops: the work's end for one, a fifth of
the way in for five. Looted on the way, in a run or among other work, the moment isn't known:
it counts from the step's start, but for no more than half the item's time.

An item-started quest first obtains its starting item from the cheapest source (usually
kills), then is accepted there. A named mob's starter, which every kill gives everyone
(`sim::world::sure_drop`), is kept from any kill of it (`MemberState::held`): Broodmother
Valraxx, killed for The Broodmother, leaves the Bloody Parchment, and A Darker Truth is then
taken where the group is with no kill of its own (the player: "I got this when killing the mob
for "The Broodmother", the guide doesn't care about it"). The report names the item
(`from_bags`), and guides say to use it. A snapshot doesn't list the bags. When the quest also asks for that item (Mirage Mirror: "Find
someone in the Badlands that would be interested in this discovery", 19 quests, mostly
Forever's), each taker holds one already: that objective is done on accepting, rather than
another one farmed. The mobs hunted for the item are reported (`hunted`, with no objective), and
guides list them to target on the step that gets it (the player: "Mirage Mirror doesn't have a
target").

Items a quest's work needs first (`Quest::needs`) are got at the start of its Complete step,
one for each taker who hasn't one, from the quickest source as a starter is, before any
objective: The Sacred Flame's Etched Phial from the Raynewood dryads, then the Ashenvale
Moonwell (the player: "This one requires a drop before you can fill it"). They stay in
`MemberState::held` until the work is done, which uses them up. Nothing is got when the
objectives are already done.

### Doing objectives

| Objective | How |
|---|---|
| `Kill` | Kill at the best hotspot |
| `KillAny` | The same, at the best hotspot among the NPCs |
| `Collect` | Each source is costed separately, and the cheapest is used. A drop needs what everyone still needs (summed; the most anyone needs for an item a quest wants one of, which drops for everyone) ÷ chance expected kills; an object needs the same number of uses; a vendor is a trip plus `buy_seconds`; the Auction House is a trip there and back, plus `auction_seconds` and `buy_seconds` |
| `Interact` | Uses at the object's best hotspot |
| `Explore` | Travel to the point, and use the quest's item there when it has one (`use_on_seconds`: Valuable Vantages' vials on each peak). Several spots (and talks) are visited nearest first, as below |
| `Escort` | Travel to the quest giver's spot nearest the end (the escorted NPC sets off from there once asked), wait for them (`escort_wait_seconds`, 120 s: on a busy server someone else often has them), walk their way at their pace (`escort_speed`, 2.5 yards a second, over the same way a run takes), and their script (`escort_script_seconds`, 60 s: talk and ambushes, or a defended spot's waves). All verify; the group escorts together |
| `Talk` | Travel to the NPC and talk (`accept_seconds`). When all that is left of a quest is talking to two or more people (Touring the Grounds: four around the Bulwark), they are visited nearest first, each from the last (`sim::visit_order`, straight lines), not in the quest's order; guides write a step for each, with its own arrow and `.target`, in that order. Spots to reach (`Explore`) go round the same way, each with a `.use` button for the quest's item |
| `UseOn` | Use the item on creatures at their best hotspot (`use_on_seconds`, 15 s, verify), without killing: no kill XP, and kills elsewhere don't count |
| `Cast` | Cast the spell right where the character is: `cast_seconds` (3 s, verify), no travel. A spell that must be cast in a particular place isn't modelled (only Skyborne's Falling With Style asks for one) |

- **Choosing a hotspot:** the score is travel time minus a minute per spawn beyond the first
  (counting at most 10, and no more than the kills or uses still needed), so a big camp a little
  further away beats one nearby mob, but a single kill doesn't send you to a far camp.
- **Some of the objectives:** `Simulator::complete_objectives` does only the objectives named
  and leaves the rest, as a guide written by hand may split a quest over its steps (RestedXP's,
  timed by `wgm rxp`: [planner.md](planner.md#restedxps-guides-timed)). It reports a
  `Step::Complete`; `Simulator::step` with one does every objective.
- **Shared credit:** every kill or use credits **all** active quests that want that NPC, object
  or its drops. Drops are split across the group. This is how overlapping quests get done
  together.
- **Roaming:** when more kills or uses are needed than a camp has spawns, the simulator either
  walks to the nearest camp not visited yet or waits for respawns, whichever costs less per
  kill. Waiting happens at the **biggest camp visited** (respawn time ÷ its size,
  `default_respawn` when the data has none), going back there if needed. A camp's size there
  is all its spawns, dead or not: those killed lately are back within a respawn, so a camp
  just cleared is as good to wait at as one untouched (until 2026-12-21 it counted one spawn
  for an emptied camp, and RestedXP's Headhunting, right after four kills there for another
  quest, waited 3 hours). Objects work the same
  way as mobs. Spread-out mobs like Mulgore's swoops are hunted camp by camp. The camps visited
  are reported as waypoints, and guides show them: a `#loop` of `.goto` waypoints in RestedXP,
  "→" in Markdown.
- **Where each part was done:** a `Complete` step's report has its camps and spots objective by
  objective (`StepReport::work`), so a guide can send the player to each. For an objective
  with nothing left when the step got to it, done by kills on the way or for the quest's other
  objectives, it has where to finish it should those come short: 15 Beast Entrails at 25% are
  60 kills on average, and half of the time it takes more. That is the camp of its mobs best
  by the walk from where the step's work ended and by size (as the crow flies, the first of
  the best three that can be reached), or the step's own ground when they are there. It costs
  no time in the prediction, which counts the average.
- **Named mobs roaming between spots:** the only source of an item a quest wants one of (its
  starter, or one to collect), carrying it at least half the time, with two to four spawn
  points (`model::NAMED_SPAWNS`), is one mob seen at any of them, not one waiting at each
  (`World::roaming`; the player: "Owatanka can spawn in many places"). So is one with more
  spawn points when the item or a quest wanting it is named after it
  (`model::named_after`: "WANTED: Ghostmaw", "Ghostmaw's Fang"): QuestieDB has Ghostmaw at
  169 places along the Riverglades' river (the player: "Ghostmaw spawns anywhere along the
  river"). About 65 in the current dataset (about 30 before the names counted, 2026-12-17),
  nearly all named (Owatanka, Washte Pawne, Lakota'mani, Isha Awak, Gobbler, Tethis,
  Bhag'thera); a quest's kill of one isn't enough, as its count is often a guess and caught kinds
  of mob (Venture Co. Lookouts). It is looked
  for round its spots (those within 80 yards are one: twice the 40 yards looked round each,
  so the circles meet; Ghostmaw's 169 are 35), nearest first and then the nearest not
  seen yet, found at any as likely: the walk expected is the trip to the first, plus each
  further leg times the chance it wasn't at the spots before. Kills beyond the first wait for
  its respawn. Its spots are the step's waypoints, so guides walk them in a `#loop`, and its
  map areas (40 yards round each). It isn't killed on the way to other work.
- **Choosing a source:** an item's drop, object and vendor sources are costed with the same camp
  plan as the work itself (travel, roaming and respawn waits), and the cheapest is used. A
  `KillAny` objective picks its NPC the same way.
- **Kinds sharing a camp:** when other kinds of mob that drop the item stand at a dropper's
  camp (`sim::world::DropCamps`: their spawns within 200 yards of its center), the camp is
  worked with all of them (the player, of Satyr Horns at Bleakheart Hollow: "they drop from
  many different satyrs"). Only kinds worth killing count: a drop chance at least half the best there, so
  Canvas Scraps' Kul Tiras Sailors (35%) don't bring in the boars around them (0.09%). The camp
  holds the drops its spawns up carry; a drop takes the kinds' fight and walk times by their
  spawns, over their chances; the kills are shared between the kinds by their spawns up, the
  most numerous first, and each is reported as hunted, so the guide lists them all. Each dropper
  is still costed on its own camps, and the cheapest wins.
- **Not far above the group:** a drop is farmed only from kinds whose top level is at most
  `FARM_LEVELS_ABOVE` (2: yellow) above the group's lowest character, or no higher than its
  easiest dropper when that one is higher: such droppers aren't costed, and they are left out
  of other droppers' camps (`DropCamps::keeping`). Kill time grows only 15% a level above, so
  before this a level 30 pair was sent among level 34-35 Sparkleshell Snappers for Hardened
  Tortoise Shells that the 30-31 Sparkleshell Tortoises drop as often (the player: "I'm being
  told to kill mobs in a camp that has 34-35 when I'm 30"). When nothing within the limit can
  be reached, any kind is.
- **Expected amounts can be fractional,** e.g. 1.03 kills for a 97% drop. Time, XP and credit
  all use the fraction. Once its expected work is done, the objective counts as complete.

### The Auction House

`Settings::auction_house` says what is bought there:

| Setting | What is bought |
|---|---|
| `Never` | Nothing: a quest asking for a rare drop, or for something only a profession makes, can't be done |
| `Rare` (default) | Only what can't be got otherwise: rare drops from any mob, things made by professions |
| `Quicker` | Those, and anything else players sell whenever buying is quicker than farming |

- `auction_seconds` (30 s, verify) is a visit: finding the item and fetching it from the
  mailbox outside. What is bought comes by mail at once.
- Without an `Auction` step, a quest's `Complete` buys what it needs itself, first or last,
  whichever end of the work is nearer an auctioneer (`Simulator::auction_first`): never half
  way through the work out in Arathi.
- Prices, gold and what is on sale aren't modelled.

### Killing on the way

Every running leg of every trip (not flights or boats) kills mobs that quests in the log still
need, the way players do and RestedXP guides say ("kill Plainstriders en route").

- **Which mobs:** spawns at most `en_route_reach` (40 yd) off the path, nearest the path first,
  as long as killing one still advances an unfinished objective: a kill target, or a drop for a
  collect objective. Items a vendor sells don't count. Elites are skipped solo, and so are
  mobs more than `MAX_LEVELS_ABOVE` (2) above the group's lowest character (their top level),
  the cap the planner keeps for quests too: a Dwarf Paladin at 14, carrying Banner of the
  Fallen, killed Headsplitter (15 to 17) on the way. The player: "hard cap +2".
- **Cost:** the fight plus the detour there and back. XP and shared credit work as usual.
- **Checked cheaply:** the wanted mobs' spawns that could be in reach at all are found once a
  trip (inside the box round its points, widened by the reach), and each leg checks only
  those: a walk over the graph has about 20 legs, and checking every wanted spawn on each was
  half of a plan's time.
- **Respawns:** a spawn killed on the way, or at a camp, stays dead until its respawn time has
  passed (`State::cleared`). Camps count only their living spawns, and work at a camp kills
  only the spawns it needs, those up first: four kills for one quest leave the rest of a camp
  of twenty up for the next. Kills on the way are stamped after the travel time of their leg.
- **On the way to a camp:** travel to a camp kills other quests' mobs as usual (quilboars for
  Rite of Strength on the way to Chief Sharptusk), but skips mobs that count for the objective
  being worked there, so those kills aren't counted twice.
- **Set aside:** quests in `State::aside` get no kills on the way. A guide for dungeons alone
  sets aside the log's quests that are neither the dungeons' nor on their chains
  ([planner.md](planner.md#dungeons)). Mobs killed anyway, at a camp or fought on the way,
  still count for them.
- **Reports:** `StepReport::en_route` lists the kills per NPC, the objectives they counted
  for and where each was (its spawn, and the run it was on: how many rides came before), for
  a guide's step at them. `StepReport::hunted` lists the mobs the step's own work killed,
  each with the objectives it was doing (for an item, the source chosen to loot it from),
  for a guide's list of mobs to kill. `en_route_seconds` and `en_route_xp` keep their time and XP apart, so the planner can
  judge a step without the work it did for other quests. `StepReport::areas` lists where the
  step's own work was done (each camp's center and radius, explore spots), for guide maps.
  `StepReport::members` says, for each character of a group, whether the step was theirs, the
  XP they gained, their level after it and the objectives of their quests done by its end and
  not before (`finished`: the step's own, and others its kills and loot counted for too, for
  the guide to list them where they are done); the report's own level and XP are the main's.
  `trail` is every point the runs turned at (for the map and the guide's walk steps),
  `elevators` the ones ridden, `doors` the locked doors gone through with their key, and
  `straight` the runs drawn in a straight line where a graph is. `travel_seconds` is all the
  step's travel; `approach_seconds` the part before its work began (to the giver or ender, or
  to a quest's first place; none when it began where the group stood), which a dungeon block
  orders its steps by (docs/planner.md, "From the block's level"). `began` is where that
  trip ended, or where the group stood: rebuilding visits measures trips to it, as a quest's
  work can end far from where it began (docs/planner.md, "Rebuilding visits"). Not saved.

### Fights on the way

Mobs that attack on sight are fought when a run on foot can't get past them: where the
ground leaves no way round, and where the run starts or ends. The player, of Thunder Ridge in
Durotar: "You can jump down to Frizzle, but you have to fight 10-15 lizards on the way out".
Until 2026-12-11 only the mobs quests wanted were killed on the way, so going in and out of a
camp twice looked free: the five Orc Warlocks' guide went in for Fizzle and out, and came
back a few steps later for the Thunder Lizards' organs ("This is higly inefficient"). From
then until 2026-12-15 every such mob within 15 yards of a run was fought, wherever it stood.
A Paladin and Mage's guide from 39 to 40 then counted 328 fights on the way, 44% of its XP,
and left them at 39 with less than half the kill XP it predicted: the player, "I avoid most
mobs, unless they are part of a quest".

- **Which mobs:** spawns at most `aggro_yards` (15) off a running leg, nearest the leg's
  start first (`World::hostile_near`, a 50-yard grid), of kinds that attack on sight:
  friendly to no faction (QuestieDB marks the yellow beasts, such as Mottled Boars and
  Plainstriders, friendly to both: `Npc::neutral`, ground but never fought on the way), with
  no services, not elite, not a quest giver or
  ender or a mob to talk to or use an item on, not a named mob that roams between a few
  spots, and not inside a dungeon. Not mobs 3 or more levels below the lowest character
  (`FIGHT_LEVELS_BELOW`), nor 5 or more above (`DANGER_LEVELS`, the same as the
  [danger rule](groups.md#starting-apart) for a run to a meeting): they hit too hard to
  fight through, and a level 2 Orc Warrior running alone from Durotar to Mulgore once won
  its way through the Barrens' level 10s and arrived at level 3. Nor a named mob dropping a quest's starter at every kill: its own
  step says to kill it, and killed here its starter would be used from the bags with no
  word of where it came from.
- **Where:** a spawn whose ground leaves no way round it, as `wgm terrain docks` marks it
  on its continent's navigation graph (`NavGraph::blocking`, `World::no_way_round`; see
  [pathfinding.md](pathfinding.md#mobs-with-no-way-round-2026-12-15)): in a canyon, on a
  bridge, at a doorway. Or one within `aggro_yards` of where the run starts or ends (the
  NPC, object or camp it goes to): you stand by it. Elsewhere the run goes round. A
  dataset with no graphs has no marks, so only mobs at a run's ends are fought.
- **Not when:** everyone rides (`mount_level`), on flights, boats and portals, or for the
  mobs the step hunts and those whose kills count for the objective being worked: those
  are its own work. Wanted mobs within 40 yards are killed first, as above.
- **Cost:** the fight, with no detour; XP and quest credit as for any kill. Each spawn
  stays dead until it respawns (`State::cleared`), so a way walked twice within its
  respawn fights it once.
- **15 yards (verify):** on Thunder Ridge, 10 such spawns lie within 15 yards of the
  graph's way out to Orgrimmar (7 Thunder Lizards, 2 Burning Blade Fanatics and a
  scorpid) and 19 of the way out to Skull Rock; within 10 yards, 6 and 13. The player
  counts 10 to 15. Since 2026-12-15, 7 of the ridge's 11 Thunder Lizards and 17 of the 23
  Burning Blade Fanatics (Skull Rock is a cave) stand where there's no way round.
- **How many (2026-12-11):** the Human Warrior 1-10 fights 89 mobs on the way (26
  minutes, 18% of its time, 20% of its XP) and reaches level 10 with 26 quests, not 31;
  the Night Elf Hunter 1-60, 2,203 (12⅓ hours, 10% of its time, 10% of its XP), and reaches
  60 in 117:52 with 782 quests, against 125:45 and 896 with no fights counted (the quests
  the fights replace are the slowest);
  the Orc Rogue 1-6, 17 (11% of the time, 13% of the XP); the five Orc Warlocks 11-20, 192
  (13 minutes, 4% of the XP).
- **How many (2026-12-15, only where there's no way round or at a run's ends):** the
  Paladin and Mage's 39 to 40 fights 75 mobs (13:38, 10% of the XP) instead of 328 (57:04,
  44%); against the pair's logged session they made 89% of the plan's kill XP, 61% before.
  Over the real terrain the Human Warrior 1-10 fights 126 (34:34, 22% of the time, 28% of
  the XP) and reaches 10 with 30 quests in 2:34:31. Over `dataset.ron`, which has no
  graphs, only the ends count: the baseline's seven plans took 12% longer (20:20 to 22:48)
  with more quests, the Human Warrior 1-10's 31 as before 2026-12-11.
- **Reports:** `StepReport::fought` lists the mobs fought by NPC, `fought_seconds` their
  time and `fought_xp` the main's XP from them, all part of the step's own (not of
  `en_route_seconds`); `wgm plan` prints the route's totals.

## Time model (`sim::TimeModel`)

All parameters live in one serde struct, so calibration (milestone 6) can replace them without
code changes. Everything here is **(verify)** except the flight speed, which comes from 49
measured flights.

| Parameter | Default |
|---|---|
| Run speed, mount bonus, winding | 7 yd/s, +60% at level 40, ×1.3 |
| Flight speed, overhead | 29.7 yd/s (measured), 15 s |
| Teleport, portal | 25 s, 30 s, from anywhere but the zone it lands in (travel spells the group can use; see groups.md) |
| In-world portal, NPC teleport | 1 s |
| Transport wait, crossing, speed | 150 s, 90 s between maps, 20 yd/s |
| Accept, turn-in, buy, interact | 4 s, 4 s, 8 s, 3 s |
| Kill (same level, normal, solo) | 14 s |
| Kill time per level difference | +15% per level above, −8% per level below, never below 35% |
| Elite | ×3 |
| Downtime (rest, eat, drink) | +35% |
| Class kill factor | 1.0 for every class until calibrated |
| Group | damage adds up: 0.85 × the sum of each character's own kill rate, never slower than the fastest alone (copies: kill time ÷ (size × 0.85)) |
| Default respawn | 300 s |
| Hearthstone | 25 s, 3600 s cooldown; waits for it with a minute or less to go |
| Kill on the way | mobs within 40 yd of a running leg |
| Fights on the way | mobs that attack on sight within 15 yd of a run on foot (`aggro_yards`) with no way round them (marked on the graph) or within 15 yd of the run's start or end, not 3 or more levels below nor 5 or more above (`DANGER_LEVELS`); none riding |
| Training | 10 s at the trainer |
| Untrained ranks | kill time +5% per class spell rank reached but not trained (at most 4); ranks at 4, 6, 8, ... |
| Switching characters | 2 s: in a group, each character after the first that talks, casts, buys, trains or hearths |
| Pace | 1.0; a player's own factor on kill times, from calibration (`wgm replan --use-pace`) |
| NPC factor | none; per-NPC kill time multipliers, from re-planning adjustments (`slower`) |

Walking between mobs inside a hotspot adds the hotspot's spacing × winding ÷ run speed per kill.
That, and the detours for kills on the way, are on foot even when mounted: you fight
dismounted, and the walks are short.

Distances are computed in `f64` with a plain square root, not `hypot` (`model::position::yards`,
for positions and the navigation graph's ways alike), so native and WASM builds round them the
same way and give identical plans. `hypot` is the platform's own: over a million distances of
up to 2,000 yards each way, `f32::hypot` gave other bits in WASM than natively for 129,000 of
them (13%), while the `f64` square root agreed every time, and natively matched `hypot` every
time. The ways over the navigation graph still used `hypot` until 2026-12-06: a tester's plan
in the browser and the same plan replayed by the CLI went apart a hundred steps in (Searing
Gorge 125 against 133), on ways a hair apart in length.

## XP rules (`sim::xp`)

Classic Era values, all **(verify)** for Forever, except the quest XP falloff and rounding.

- **Level table:** Classic XP per level, 400 at level 1 up to 209,800 at 59, totalling 4,084,700
  from 1 to 60. Level cap 60.
- **Quest XP falloff (Forever):** full while the player is at most 5 levels above the quest.
  Then 80% and 60% for 6 and 7 levels above, and 50% from 8 on (Classic Era goes down to 10%).
  Rounded as the game does: to 5 up to 100 XP, to 10 up to 500, to 25 up to 1000, and to 50
  above. Both come from Questie's `QuestieXP.lua` (`getAdjustedXP`), which has a Forever branch.
- **Mob XP:**
  - base `level × 5 + 45`;
  - higher mobs: +5% per level, counting at most 4 levels;
  - lower mobs: `× (1 − difference ÷ zero_difference(level))`;
  - gray mobs give 0;
  - elites ×2;
  - an NPC with a level range (3 to 4) gives the average XP over its levels, each equally
    likely. Rounding the mean level would always count the higher level, which nearly doubles
    XP close to gray.
- **Group:** kill XP worked out at the group's highest level, × group bonus (1.0, 1.0, 1.166,
  1.3, 1.4 for 1 to 5 players), then shared in proportion to level.
- **Rested XP:** doubles kill XP until the pool runs out.

## Reference route and calibration

`routes/northshire-human-warrior.ron` is a hand-written Human Warrior route through
Northshire to Goldshire, 13 quests long.

- **Prerequisites:** writing it, the simulator's prerequisite checks caught three ordering rules
  from QuestieDB, e.g. that Simple Letter needs Kobold Camp Cleanup first. The route now
  follows the data.
- **Prediction:** with the real dataset, 42:26 to Goldshire at level 5 (62%). Players typically
  take 25 to 45 minutes, so the prediction is plausible, probably slow.
- **Test:** `crates/sim/tests/real_route.rs` replays it (`WGM_DATASET`, `-- --ignored`), and
  checks 15 to 60 minutes and level 5 to 6.

```
cargo run --release -p cli -- simulate --dataset out/dataset.ron --route routes/northshire-human-warrior.ron
```

## Not modelled yet

- Bag space, and gear effects of reward items. Training is a planner rule (see
  [planner.md](planner.md#class-training)); it costs time, and skipping it slows kills
  (untrained ranks); its gold cost isn't modelled.
- Dungeon runs are a hand-made kill count each and an hour at each (a plan file can set it;
  see data-sources.md), not simulated pull by pull, and drop chances inside aren't used for
  the dungeon's own quests: a full run is taken to get every objective.
- Auction House prices, and what is on sale.
- Mounts: there's no gold cost; the character simply rides from `mount_level`.
- Deaths, and competition from other players.
- Performance: states clone `Vec`s and `BTreeSet`s, about 1–5% of a step's cost. Travel
  queries are most of it (5–7 µs each without navigation graphs; over the graphs, long ways
  are searched with landmarks, see pathfinding.md). Where a whole plan's time goes:
  [architecture.md](architecture.md#where-planning-time-goes-profiled-2026-11-30).

## Valuing class quests and gear (planned)

- **Gear reward:** updates a gear profile at turn-in, so kill times change from then on.
- **Skill reward:** either a modelled effect (damage, downtime), or a user weight or deadline.
