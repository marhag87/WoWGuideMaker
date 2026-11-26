# Planner

## What's built: the greedy planner (milestone 4)

`crates/planner` has a first, deterministic planner. It builds a route the way a human guide
writer would, by repeating cycles of four phases:

1. **Pick up quests right here:** givers within `here_seconds` (20 s).
2. **Work** nearby objectives: active quests whose remaining objectives need at most
   `work_travel_seconds` (120 s) of travel, however long the fighting takes; least travel
   first. Finished quests nearby are turned in along the way. Judging by travel, not total
   time, keeps a long kill quest next to camp (The Battleboars at Camp Narache) from being
   left for a return trip later.
3. **Turn in** finished quests within `turn_in_seconds` (150 s).
4. **Pick up nearby quests:** givers within `pickup_seconds` (90 s).

Local work comes before the farther pick-ups. Otherwise a giver a short walk away pulls the
route off before the camp it is in is finished (Bloodhoof's quests before Chief Sharptusk).

**When a quest is worth picking up**, nearest first:

- **On its own:** doing it alone (accept, complete, turn in, simulated from the current state)
  yields at least `min_efficiency` (0.6) × the **grinding XP rate** at the current level.
  Grinding is the baseline a quest has to beat.
- **As a detour:** the same threshold, but the trip to the giver counts there and back, and
  the turn-in counts only as the detour from where another quest in the log is turned in. A
  map found in a quilboar camp (Attack on Camp Narache) is turned in next to Break
  Sharptusk!, so its trip back to Camp Narache is almost free.
- **Right here and worth carrying:** within `here_seconds`, at least `carry_efficiency` (0.3) ×
  the grinding rate. Such quests are carried until the route passes their objectives or
  turn-in. This catches breadcrumbs like Rites of the Earthmother.
- **Limit:** pick-up stops at `max_unfinished` (20) unfinished quests in the log.

Pick-up for quests right here also runs **after every turn-in** (the follow-up quest from the
same NPC) and **after finishing objectives** (quest starters found in camps).

**On the way:** before every trip, the planner looks at the path it is about to run. Quest
givers at most `on_the_way_yards` (40) off it are accepted on the way when worth it as a detour
(the detour there and back, objectives, and the turn-in as a detour), or worth carrying. A Task
Unfinished, from Antur Fallow at the bottom of the Camp Narache ramp, is picked up this way.

When a cycle finds nothing nearby, the planner **moves on**. It takes the single most
efficient action anywhere in the world: a new quest, an active quest's objectives, or a
turn-in. Quests with far-away objectives or turn-ins stay in the log until the route passes
them, so batching across zones falls out of the loop.

A turn-in is judged as a trip: it, then the other finished quests a short walk
(`turn_in_seconds`) from there, nearest first, as the next cycle hands them in. Four quests
waiting in Thunder Bluff are worth the flight together, though none is alone.

### Filters

- A quest's **difficulty** is its level, or the top level of the mobs its objectives are
  done on if higher (`World::quest_difficulty`). The Zhevra is level 13, but Zhevra Runners
  are 13 to 14: 14. For items, the easiest of the mobs with at least half the best drop
  chance count (Makrura eyes drop from level 7 crabs as well as level 19 ones). Items from
  vendors or objects need no fighting.
- Quests whose difficulty is above `level + max_levels_above` (0: at or below your level)
  are left out while there's anything else to do. When nothing is left, the window widens
  one level at a time, up to `MAX_STRETCH` (4 above; red quests at 5 never), and narrows
  again at the next level-up. Starting zones need this: their first quests are level 2 to 4.
  (Grinding isn't planned yet; it would be the alternative.)
- Quests whose difficulty is above the character's level count as less worth doing: their
  efficiency is multiplied by `above_level_factor` (0.8) per level above, when picking them
  up and when doing them. So the planner prefers same-level and lower quests and leaves
  higher ones until it has caught up.
- Quests 10 or more levels below the character are left out: they give 10% XP.
- No dungeon or raid quests yet.
- Elite quests are planned only for groups of 2 or more, unless `solo_elites` is set.
- `skip` lists quests never to plan, for re-planning adjustments.

### Timed quests

A timed quest is accepted only when a trial of accept, objectives and turn-in, with nothing in
between, fits its limit. After accepting, the planner does exactly that: no other quests, no
training. Guides mark the accept step "(timed: 10 min, go straight there)".

### Professions

The character's professions are a setting (`professions` in the plan file). A chosen
profession still to learn is learned:

- after any step, when one of its trainers is right here (`here_seconds`, 20 s);
- as an errand once nothing local is left, when a trainer is within `train_detour_seconds`
  (120 s).

Learning isn't eager, so quests that need the trainer come first: Camping 101: Cooking (no
skill needed) is accepted at Kaga Wildhoof, then Cooking is learned and the quest handed in at
Pyall Silentstride in one visit. Professions a quest in the log, or one that can be accepted now,
gives as a book are left out: A Humble Task's Mining for Dummies saves the trip to a trainer.
Guides say which book to choose and `.use` it.

### Camping 101 recipes

Camping 101 quests teach a camp recipe, useful to level 60, but most need the profession
raised first (Fishing 20 took 6 minutes in game), which the XP doesn't pay for.
`camping_recipes` in the plan options lists the professions whose Camping 101 quest the player
wants:

- **Chosen:** the quest is always worth doing, skill-up and materials included.
- **Not chosen:** a Camping 101 quest that still needs a skill-up isn't planned, and one
  already in the log is abandoned at the start of the route ("Abandon Camping 101: First Aid
  (needs First Aid 20, not chosen as a camping recipe)"), so the route doesn't farm cloth for
  it.
- **No skill-up needed** (Cooking): an ordinary quest.

### Class training

The simulator doesn't model what skills do, so training can't win on XP per second. It is a
rule instead (`PlanOptions`):

- New ranks unlock at `first_train_level` (4) and every `train_every` (2) levels after, as in
  Classic **(verify for Forever)**.
- After every step, if ranks are due and a class trainer for the character's class and faction
  is within `train_detour_seconds` (120 s), the planner trains there.
- Once two rank levels have passed untrained, it goes to the nearest trainer however far.
- `train: false` turns it off.

Trainers are filtered by faction using QuestieDB's `friendlyToFaction`, stored on each NPC as
`friendly_to`.

### Properties

- **Starts from any `State`:** re-planning from a snapshot is the same call.
- **Valid routes:** every planned route replays exactly in the simulator.
- **Speed:** a 1–10 route plans in about 3 s, nearly all of it the improvement pass.
  - Human Warrior: 2:01:25 with 41 quests, Northshire through Elwynn Forest.
  - Tauren Hunter: 2:19:20 with 31 quests, through Mulgore and Thunder Bluff, training at 4,
    6, 8 and 10.

### Improvement pass

The greedy planner never revisits a choice, and small changes to its thresholds fix one spot
and break another. So the finished route gets an improvement pass (`improve.rs`, the "trip
move" operator from the design below):

- Move each step, or block of up to 3 steps, up to `improve_window` (12) places earlier or
  later.
- Replay the changed route in the simulator. Keep the move if the route reaches the target
  level at least a second sooner. Routes that fail a step, train before a new rank, put
  anything between a timed quest's accept and turn-in, or accept a quest above the level
  window at a lower level than the planner took it are rejected.
- A candidate is dropped as soon as it is 30 s behind the current route at the same step, so
  most candidates cost a few simulated steps.
- Repeat for up to `improve_passes` (3) passes; steps after the target level are dropped.

It fixes things like walking to the next village and back for turn-ins that could have been
done before leaving. It cut 1–10 from 2:30 to 2:19 (Tauren) and 2:18 to 2:01 (Human).
For 1–60 it will need to get faster: time grows with route length.

### Known limits

- No hearthstone use, no grinding steps.
- Flight points are all-or-nothing (see [simulation.md](simulation.md)).
- Only moves are tried in the improvement pass. Removing or swapping quests, segments, beam
  search and ALNS (milestone 5) come later.

### Loopholes the planner found

The planner is good at finding data errors that make quests look free. Two came up on the
first real run, and both are fixed:

- **"Speak with" objectives:** Questie stores them as creature targets, so the simulator was
  killing quest givers. They are now `Talk` objectives (357 in the current build).
- **"Use an item on" objectives:** Taming the Beast was a kill, so the guide said "Kill Swoop"
  and counted kill XP. Creature targets Questie marks as interactions are now `UseOn`
  objectives (24: the taming quests, Lazy Peons, Curing the Sick and a few more).
- **Item-started quests:** these were accepted for nothing. Accepting one now obtains the
  starting item first.

Expect more of these. Check any quest that looks too good.

### Plan files and commands

A plan file (`plans/*.ron`) gives the name, the simulator `Settings` and `PlanOptions`:

```
cargo run --release -p cli -- plan --dataset out/dataset.ron --plan plans/human-warrior-1-10.ron --out out/route.ron --guide out/guide.md --restedxp out/WoWGuideMaker_Guide
```

- `--out` writes a route that `wgm simulate` replays.
- `--guide` writes a Markdown guide.
- `--restedxp` writes a RestedXP guide addon; see [Output](#output).

## Approach: level segments, not zones (milestone 5)

Forever quests send you all over the world, so planning zone by zone fails. Instead the route is
split into **level segments**, e.g. 1–6, 6–10, 10–14 and so on. Shorter segments go where quests
are dense.

- Each segment is planned over the **whole world**.
- Segments are connected by the full simulator [`State`](simulation.md#state): position, bind
  point, quest log with progress, items, gear, gold, flight paths.
- A segment ends when its target level is reached.

### Handoff between segments

The quest log is not empty at a breakpoint. These mechanisms keep segments from undercutting each other:

1. **Boundary value.** A segment is scored as `time − V(end state)`. V rewards:
   - quests carried in the log that are cheap to finish;
   - partly done objectives;
   - ending near the next segment's likely hubs;
   - leaving good quests in the pool.

   Start with a hand-written estimate and improve it later.
2. **Overlapping windows.** Plan through the next level as well (e.g. 10–16), but commit only up
   to the segment's level (14). The next window starts from the committed state.
3. **Accept-only actions.** Inside a segment, the planner may pick up quests meant for later
   segments, for example while passing a city. Their value comes in through V. This keeps
   cross-world batching possible.
4. **Beam over boundary states.** Keep the K best end states per segment, chosen to differ (end
   location, quest log contents). Plan the next segment from each of them.
5. **Improvement passes.** After a full route exists, re-plan segment k with its start fixed.
   Score it on its own time plus a re-simulation of segment k+1. Repeat for 2–3 passes.

## Inside a segment

### Building a first route

Use regret insertion:

1. **Candidates:** quests that can be accepted in the segment's level range (plus margins),
   carried quests, dungeons and class quests the settings allow.
2. **Insert:** repeatedly add the candidate with the best `XP / marginal time`. Marginal time is
   the detour from the current route. A turn-in in a city the route already visits costs almost
   nothing.
3. **Treat chains as one unit.** A chain is inserted or removed as a whole.
4. **Fallback:** if no quest is available at the current level, insert a `Grind` step at the area
   with the best XP per minute. This should be rare in Forever. When it happens, flag it in the
   validation output: it usually means data is missing.

### Improvement: ALNS (adaptive large neighbourhood search)

Each operator destroys part of the route and repairs it. Accept the result based on simulated time.

| Operator | What it does |
|---|---|
| Chain remove/insert | Take out or add a whole quest chain |
| Turn-in batching | Move a turn-in to a later visit of the same hub |
| Trip move | Move a contiguous segment of the route (a trip) earlier or later |
| Hearth edit | Change the bind point, or add or remove a hearth |
| Area swap | Swap the order of two areas with overlapping levels |
| Random removal | Remove k random quests, then re-insert by regret |

Operator weights adapt to how often each operator succeeds, as in standard ALNS. Moves are
evaluated in parallel with `rayon` on native.

## Output

The planner returns a `Plan`: the steps, and the simulator's report for each one (time, level,
XP and position after the step). `crates/export` turns that into guides. Positions become zone
percentages using the dataset's zone maps, e.g. Deputy Willem at Elwynn Forest 48.17, 42.94,
the same spot RestedXP's own guides use.

**Markdown guide** (`Guide::markdown`):

- numbered steps in sections per level;
- "On the way, kill …" under steps whose travel kills quest mobs;
- each step says what to do (with objective counts), where, and the predicted time.

**RestedXP guide** (`Guide::restedxp` and `restedxp_toc`): a small addon folder with a `.toc`
(`## Dependencies: RXPGuides`) and `Guide.lua`. The syntax follows RestedXP's own guide files
(github.com/RestedXP/RXPGuides):

- one `RXPGuides.RegisterGuide([=[ ... ]=])` call, after a faction check;
- headers `#classic`, `#forever`, `<< Alliance` or `<< Horde`, `#group WoWGuideMaker`,
  `#name`, `#version`;
- one `step` per route step, with `.goto Zone,x,y` and then `.accept id`, `.complete id,index`
  (one per objective), `.turnin id`, `.home`, `.hs`, `.trainer` or `.abandon id`;
- flights and boat or zeppelin rides on the way (`StepReport::rides`; connecting flights are
  one) become steps before it: `.goto` the flight master and `.fly Thunder Bluff >>Fly from
  Crossroads to Thunder Bluff`, or `.goto` the dock and `.zone Durotar >>Take the zeppelin
  …`. Markdown and the web page show "Getting there: …" under the step;
- kills on the way become a step before it, as in RestedXP's own guides:
  `#sticky`, `#completewith wgmN` (the step's `#label`), `>>Kill Plainstrider (x7) en route`
  and the `.complete` lines they count for;
- a `-- predicted: level, time` comment on each step;
- `.xp N >>Reach level N first` on an accept the route reaches only just in time (the quest's
  minimum level equals the predicted level). Predicted levels drift from real ones, so the
  step waits until the player really is that level. The Markdown guide says "(needs level N)".

**Not tested in game yet.** Objective indexes follow our import order. That may differ from the
game's quest log order for quests with several objective types. A step completes when all of
its objectives are done either way, so only the text shown next to each objective could be off.

Still to come:

- `.fly` legs for flights;
- splitting long routes into several guides with `#next`;
- notes like "you should be level 23 here", so the player can see whether they're ahead of
  or behind the plan.

## Re-planning

The planner must start from any state, not just level 1: re-planning mid-route from a real
character snapshot, with adjustments such as skipped quests or slow camps, is a core goal.
The level-segment design already plans from a handoff state; re-planning feeds it the
snapshot. See [replanning.md](replanning.md).
