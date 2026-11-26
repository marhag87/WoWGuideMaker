# Simulation

The simulator (`crates/sim`) plays out a route step by step and predicts time, level and XP.
The planner will use it as its scoring function. It is pure and deterministic: everything is
an expected value, and nothing is rolled at random. A 25% drop simply costs 4 kills per item.

It builds on the travel network (`crates/travel`). Both build for the web (WASM).

## Travel (`crates/travel`)

A `Network` is built for one traveller situation:

- faction;
- mounted or not;
- which flight points can be used: `FlightAccess::All`, `None`, or a `Known` set.

It collects **hubs** (usable flight nodes and transport docks) and precomputes the fastest
time between every pair with Floyd–Warshall (about 150 hubs). Three kinds of link connect hubs:

| Link | Time |
|---|---|
| Running (same map) | distance × `winding` ÷ speed. Speed is `run_speed`, plus `mount_bonus` when mounted |
| Flight path | measured time, or length ÷ `flight_speed`, plus `flight_overhead` |
| Boat / zeppelin / airship | `transport_wait` + distance ÷ `transport_speed`, or `transport_crossing` between maps |

A query from A to B takes the best of two options:

- run straight there;
- run to one of the 6 nearest hubs, take the best hub-to-hub connection, then run from one of
  the 6 hubs nearest B.

`route()` also returns the legs (run, fly, transport), for guide output later.

**Enclosures** (`Dataset::enclosures`) are areas that can only be entered or left through their
exits, like Red Cloud Mesa around Camp Narache with its one ramp. A run into or out of one goes
through its best exit, and the route's legs include the exit as a waypoint, so kills and
pickups along the way follow the real path. They are hand-made, in
`data/forever/enclosures.ron`; see [data-sources.md](data-sources.md#enclosures).

**Plainsrunning** (Forever's Tauren racial): running speed builds up by 2% every 5 s, up to
+60% after 150 s. Every run leg starts from no bonus, since fights and stops reset it. Assumed
not to apply when mounted **(verify)**.

**First measurement:** Camp Narache to Kaga Wildhoof in Bloodhoof took 2:40 on foot with
Plainsrunning. With the mesa's exit and winding 1.3 the model predicts 2:33. A straight line
would have predicted about 1:05.

The simulator keeps two networks, walking and riding, and switches when the character reaches
`mount_level`. **Flight point discovery is not modelled yet:** a route uses either all of the
faction's flight points or none.

## World (`sim::World`)

Built once from the dataset:

- **Hotspots:** each NPC's and object's spawns are clustered greedily into groups. Spawns within
  200 yards of the densest spawn form a group, and that repeats on the rest. Each hotspot keeps
  its center, spawn count and average spacing between spawns.
- **Drop tables:** for each NPC and object, the items it gives and the expected chance per kill
  or use. With a known sample size, the chance is the mean of a Beta posterior under a uniform
  prior, so small samples count for less.
- **Quest XP estimates:** quests imported with no XP (`Heuristic`, value 0) get the median XP of
  quests at the same level.

## State

```rust
struct State {
    time: f32,                  // seconds since start
    level: u8,
    xp: u32,                    // into the current level
    rested: u32,
    position: Position,
    bind: Option<Position>,     // hearthstone
    hearth_ready_at: f32,
    log: Vec<ActiveQuest>,      // ≤ 40, with progress per objective
    completed: BTreeSet<QuestId>,
    trained_level: u8,          // level class spells were last trained at
    cleared: Vec<Cleared>,      // spawns killed on the way, until they respawn
}
```

`Settings` give race, class, group size, flight access, start position, start level and
starting rested XP.

## Steps

A route is a list of `Step`s. Route files are RON (`sim::RouteFile`: name, settings, steps);
see `routes/`.

| Step | Effect |
|---|---|
| `Accept(q)` | Checks the rules, travels to the nearest giver, accepts |
| `Complete(q)` | Does each unfinished objective (below) |
| `TurnIn(q)` | Needs objectives done; travels to the nearest turn-in, gains quest XP with falloff |
| `SetHearth(npc)` | Travels to an innkeeper and sets the bind point |
| `Hearth` | Teleports to the bind point; then on cooldown |
| `GoTo(position)` | Travels there |
| `Abandon(q)` | Drops the quest from the log; it can be accepted again |
| `Train(npc)` | Travels to a class trainer for the character's class and faction, trains (`train_seconds`) |
| `Learn(npc)` | Travels to a profession trainer and learns the chosen professions it teaches (`train_seconds`) |

`Accept` checks, in this order:

1. not already done or in the log;
2. log not full (40);
3. minimum level;
4. race and class;
5. `all_of` and `any_of` prerequisites;
6. `exclusive_with`.

A failing step returns a `StepError` and leaves the state unchanged.

**Professions:** `Settings::professions` lists the professions the character will learn;
`State::professions` the ones learned. A quest with a skill requirement (every Camping 101
except Cooking) needs its profession learned. Skill levels aren't modelled, so quests asking
for more than skill 1 are never available. Turning in a quest with profession books among its
rewards (A Humble Task) picks the book for a chosen profession still to learn and uses it.

**Materials on hand:** `Settings::materials_on_hand` lists professions whose skill-up
materials the player already has (an alt, the bank). Their material objectives are done on
accept.

**Timed quests** (`Quest::time_limit`) must be turned in within the limit after accepting. A
step that runs the clock out fails with `TimeExpired`, so a route that dawdles is invalid.

An item-started quest first obtains its starting item from the cheapest source (usually
kills), then is accepted there.

### Doing objectives

| Objective | How |
|---|---|
| `Kill` | Kill at the best hotspot |
| `KillAny` | The same, at the best hotspot among the NPCs |
| `Collect` | Each source is costed separately, and the cheapest is used. A drop needs `remaining × group ÷ chance` expected kills; an object needs the same number of uses; a vendor is a trip plus `buy_seconds` |
| `Interact` | Uses at the object's best hotspot |
| `Explore` | Travel to the point |
| `Talk` | Travel to the NPC and talk (`accept_seconds`) |
| `UseOn` | Use the item on creatures at their best hotspot (`use_on_seconds`, 15 s, verify), without killing: no kill XP, and kills elsewhere don't count |
| `Skill` | Raise the profession from its current skill: points × `skill_point_seconds` (Fishing 19 s, measured: 6 minutes for 1 to 20; others 30 s, verify). Buying a fishing pole isn't modelled |

- **Choosing a hotspot:** the score is travel time minus a minute per spawn beyond the first
  (counting at most 10), so a big camp a little further away beats one nearby mob.
- **Shared credit:** every kill or use credits **all** active quests that want that NPC, object
  or its drops. Drops are split across the group. This is how overlapping quests get done
  together.
- **Roaming:** when more kills are needed than a camp has spawns, the simulator either walks to
  the nearest camp not visited yet or waits for respawns, whichever costs less per kill
  (waiting: respawn time ÷ camp size, `default_respawn` when the data has none). Spread-out
  mobs like Mulgore's swoops are hunted camp by camp. The camps visited are reported as
  waypoints, and guides show them: a `#loop` of `.goto` waypoints in RestedXP, "→" in
  Markdown.
- **Expected amounts can be fractional,** e.g. 1.03 kills for a 97% drop. Time, XP and credit
  all use the fraction. Once its expected work is done, the objective counts as complete.

### Killing on the way

Every running leg of every trip (not flights or boats) kills mobs that quests in the log still
need, the way players do and RestedXP guides say ("kill Plainstriders en route").

- **Which mobs:** spawns at most `en_route_reach` (40 yd) off the path, nearest the path first,
  as long as killing one still advances an unfinished objective: a kill target, or a drop for a
  collect objective. Items a vendor sells don't count. Elites are skipped solo.
- **Cost:** the fight plus the detour there and back. XP and shared credit work as usual.
- **Respawns:** a spawn killed on the way stays dead until its respawn time has passed
  (`State::cleared`).
- **On the way to a camp:** travel to a camp kills other quests' mobs as usual (quilboars for
  Rite of Strength on the way to Chief Sharptusk), but skips mobs that count for the objective
  being worked there, so those kills aren't counted twice.
- **Reports:** `StepReport::en_route` lists the kills per NPC and the objectives they counted
  for. `en_route_seconds` and `en_route_xp` keep their time and XP apart, so the planner can
  judge a step without the work it did for other quests.

## Time model (`sim::TimeModel`)

All parameters live in one serde struct, so calibration (milestone 6) can replace them without
code changes. Everything here is **(verify)** except the flight speed, which comes from 49
measured flights.

| Parameter | Default |
|---|---|
| Run speed, mount bonus, winding | 7 yd/s, +60% at level 40, ×1.3 |
| Flight speed, overhead | 29.7 yd/s (measured), 15 s |
| Transport wait, crossing, speed | 150 s, 90 s between maps, 20 yd/s |
| Accept, turn-in, buy, interact | 4 s, 4 s, 8 s, 3 s |
| Kill (same level, normal, solo) | 14 s |
| Kill time per level difference | +15% per level above, −8% per level below, never below 35% |
| Elite | ×3 |
| Downtime (rest, eat, drink) | +35% |
| Class kill factor | 1.0 for every class until calibrated |
| Group | kill time ÷ (size × 0.85) |
| Default respawn | 300 s |
| Hearthstone | 25 s, 3600 s cooldown |
| Kill on the way | mobs within 40 yd of a running leg |
| Training | 10 s at the trainer |
| Pace | 1.0; a player's own factor on kill times, from calibration (`wgm replan --use-pace`) |

Walking between mobs inside a hotspot adds the hotspot's spacing × winding ÷ run speed per kill.

## XP rules (`sim::xp`), Classic Era, all **(verify)** for Forever

- **Level table:** Classic XP per level, 400 at level 1 up to 209,800 at 59, totalling 4,084,700
  from 1 to 60. Level cap 60.
- **Quest XP falloff:** full while the player is at most 5 levels above the quest. Then 80, 60,
  40 and 20% for 6 to 9 levels above, and 10% beyond. Rounded to a multiple of 5.
- **Mob XP:**
  - base `level × 5 + 45`;
  - higher mobs: +5% per level, counting at most 4 levels;
  - lower mobs: `× (1 − difference ÷ zero_difference(level))`;
  - gray mobs give 0;
  - elites ×2.
- **Group:** kill XP × group bonus (1.0, 1.0, 1.166, 1.3, 1.4 for 1 to 5 players), then split
  between members.
- **Rested XP:** doubles kill XP until the pool runs out.

## Reference route and calibration

`routes/northshire-human-warrior.ron` is a hand-written Human Warrior route through
Northshire to Goldshire, 13 quests long.

- **Prerequisites:** writing it, the simulator's prerequisite checks caught three ordering rules
  from QuestieDB, e.g. that Simple Letter needs Kobold Camp Cleanup first. The route now
  follows the data.
- **Prediction:** with the real dataset, 39:55 to Goldshire at level 5 (62%). Players typically
  take 25 to 45 minutes, so the prediction is plausible, probably slightly slow.
- **Test:** `crates/sim/tests/real_route.rs` replays it when `WGM_DATASET` is set, and checks
  15 to 60 minutes and level 5 to 6.

```
cargo run --release -p cli -- simulate --dataset out/dataset.ron --route routes/northshire-human-warrior.ron
```

## Not modelled yet

- Flight point discovery: flights are all-or-nothing per route.
- Bag space, gear effects of reward items, and the effect of trained skills. Training is a
  planner rule (see [planner.md](planner.md#class-training)); it costs time but changes
  nothing else. Its gold cost isn't modelled either.
- Dungeons as steps, and grinding steps.
- Hearthstone use by the planner (the simulator supports it).
- Mounts: there's no gold cost; the character simply rides from `mount_level`.
- Deaths, and competition from other players.
- Performance: `World::new` clusters every NPC's spawns, about 2 seconds on the full dataset.
  States clone `Vec`s and `BTreeSet`s. Both need work before the planner's search loop.

## Valuing class quests and gear (planned)

- **Gear reward:** updates a gear profile at turn-in, so kill times change from then on.
- **Skill reward:** either a modelled effect (damage, downtime), or a user weight or deadline.
