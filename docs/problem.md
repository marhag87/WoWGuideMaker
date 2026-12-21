# The problem

Find a sequence of in-game actions that takes a character (or group) from its starting state to a
target level in the least play time.

The starting state isn't only a fresh character. **Re-planning mid-route is a core goal.** Load
your character as it is now, drop the quest whose camp is too crowded, and get a new guide for
the rest. See [replanning.md](replanning.md).

The actions are:

- accept a quest;
- work on objectives in an area;
- turn in a quest;
- travel: run, fly, boat, hearthstone;
- train;
- run a dungeon;
- grind.

## Why it's hard

This is a variant of the **orienteering problem**, also called prize-collecting routing. It is
NP-hard, so we use heuristics plus a fast simulator, not an exact solver.

- **Optional prizes.** Quests are optional. Leaving out the bad ones is the point.
- **Ordering rules:**
  - accept → objectives → turn-in;
  - quest chains;
  - minimum levels;
  - race and class requirements (quests that need a profession are left out).
- **Capacity:**
  - a **40-slot** quest log in Forever;
  - bag space for quest items and starter items, which usually runs out first.
- **Value depends on level.** Quest XP falls off once you're 6 or more levels above the quest
  (80%, 60%, then half from 8 on), and mob XP depends on the level difference. So a quest's
  worth depends on *when* you do it.
- **Costs don't add up.** Several quests with objectives in the same area cost about as much as one.
- **The world is connected.** Classic and Forever quests often send you across the world. Planning
  zone by zone does not work: long trips have to be batched with other work.

## User settings

| Setting | Effect on the model |
|---|---|
| Group | Kill speed, XP split and group bonus, cost of drop quests, whether elite quests are allowed. One character, copies of one, or a static group of different characters ([groups.md](groups.md)) |
| Faction, race, starting zone | Starting state and which quests are available |
| Class | Kill-speed profile, and which class quests are available |
| Class quests | On by default: always worth doing, since their rewards aren't in the XP model (a breadcrumb only once what it opens is in reach). Valuing them by effect (gear in the kill-time model, skills by weight or deadline) is for later |
| Dungeons | The player picks them; each is run once, now or along the way, with its quests ([planner.md](planner.md#dungeons)) |
| Professions | Not planned: little XP, done on the side. Quests that need one are left out |
| Target level | When to stop (usually 60) |
| Risk tolerance | Partly: a quest is as hard as its mobs (those round its objects and spots too), never more than 2 above you (`MAX_ABOVE`), less with `max_levels_above`. A setting for hardcore is not built |
| Exclusions | Not built: no escort quests, avoid contested zones, and similar. Today quests are skipped one by one |
| Rested XP | The starting rested pool; planning to log out in inns isn't built |

### Group rules

For groups of different characters (classes, levels, progress), see [groups.md](groups.md).

- **Elite quests:** nearly all of them can be done by a duo. Allow them when the group has 2 or more
  players. The player can allow them solo too (`group_quests`).
- **Kill objectives:** credit is shared, so time scales with roughly 1/N.
- **Drop objectives:**
  - Each member needs their own items, and the total number of drops is unchanged by group size.
    Expected kills ≈ `N × needed / drop_rate`, while kill speed scales by about N. So grouping
    doesn't make drop quests faster. The exception: an item a quest wants one of drops for
    everyone who needs it (the player: "Most rare (needing one) drop for both").
  - Forever spreads drops evenly across party members. That doesn't change the expected total,
    but it means members finish at about the same time. Model a group as finishing together
    (no straggler variance).
