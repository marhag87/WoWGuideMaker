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
  - race, class and profession requirements.
- **Capacity:**
  - a **40-slot** quest log in Forever;
  - bag space for quest items and starter items, which usually runs out first.
- **Value depends on level.** Quest XP falls off once the quest is gray for you, and mob XP depends
  on the level difference. So a quest's worth depends on *when* you do it.
- **Costs don't add up.** Several quests with objectives in the same area cost about as much as one.
- **The world is connected.** Classic and Forever quests often send you across the world. Planning
  zone by zone does not work: long trips have to be batched with other work.

## User settings

| Setting | Effect on the model |
|---|---|
| Group | Kill speed, XP split and group bonus, cost of drop quests, whether elite quests are allowed. Today copies of one character; a static group of different characters is planned ([groups.md](groups.md)) |
| Faction, race, starting zone | Starting state and which quests are available |
| Class | Kill-speed profile, and which class quests are available |
| Class quests | Optional. Valued by their effect: gear changes the kill-time model, skills get a user weight or deadline |
| Dungeons | Each one is a large optional node with a time cost, mob XP and its quest bundle |
| Professions | Time for gathering detours and loot, trainer visits, profession quests, gold |
| Target level | When to stop (usually 60) |
| Risk tolerance | Highest mob level above the player we plan to fight (matters a lot for hardcore) |
| Exclusions | No escort quests, avoid contested zones, and similar |
| Rested XP | Starting rested pool, and whether to plan for logging out in inns |

### Group rules

For groups of different characters (classes, levels, progress), see [groups.md](groups.md).

- **Elite quests:** nearly all of them can be done by a duo. Allow them when the group has 2 or more
  players. Optionally let the user allow them solo for specific classes.
- **Kill objectives:** credit is shared, so time scales with roughly 1/N.
- **Drop objectives:**
  - Each member needs their own items, and the total number of drops is unchanged by group size.
    Expected kills ≈ `N × needed / drop_rate`, while kill speed scales by about N. So grouping
    doesn't make drop quests faster.
  - Forever spreads drops evenly across party members. That doesn't change the expected total,
    but it means members finish at about the same time. Model a group as finishing together
    (no straggler variance).
