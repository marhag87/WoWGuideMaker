# Re-planning mid-route

A pre-computed guide goes stale while you play:

- a camp is crowded on a busy realm;
- a drop is rarer than its data says;
- you found a duo partner, or lost one;
- you decided to skip a dungeon.

A core goal of WoWGuideMaker is that you can **re-plan whenever you want**. Take your character
as it is right now, say what changed, and get a new guide for the rest of the way. Re-planning
is a first-class use, not an afterthought, and it shapes the rest of the design:

- The planner must start from any state, not only a fresh level 1 character. It already plans
  in level segments from a handoff state (see [planner.md](planner.md)), so re-planning is
  "plan from this state" with the real state as input.
- The simulator must start from a given state (`Simulator::run_from`, and
  `Simulator::restore` to build one from a snapshot).
- The addon must report what you've actually done, because a re-plan built on assumed
  progress is wrong.

## What's built (milestone 6, part 1)

- **Addon** `addon/WoWGuideMaker`: a snapshot per character on `/reload`, every minute while
  you play, and after turn-ins and level-ups (everything in the table below; a reading at
  logout, where the game gives no XP or position, never replaces a good one), the
  hearthstone's position when you set it, known flight points when you open a flight map or
  a flight master teaches one, what
  the bank holds while it is open, and an event log of accepts, turn-ins, level-ups and binds,
  each with its time and /played. See its README.
- **Other addons, when they are there:** OpenMap's record of the flight points a character
  learned (by name: `flightNames`, which `sim::resolved` turns into ids against the dataset's
  flight points, whose names come from OpenMap's own tables), and Syndicator's record of the
  bank until this addon has seen it.
- **Reading it:** `importer::snapshot::parse` reads the SavedVariables file into
  `model::Snapshot`, one per character.
- **Restoring:** `Simulator::restore` turns a snapshot into a `State`. Quest log objectives
  are matched to the dataset's by the target's name in the game's objective text, falling back
  to their position. Only kinds that fit match (a kill to a "monster" objective, an item to an
  "item" one), and the closest name wins: the objective's label exactly ("Murloc slain"), then
  a plural ("Wolves"), then the name as whole words anywhere. Where the game's count differs
  from the dataset's guess, what is left follows the game, and the difference is reported.
  Timed quests keep the time the game says is left (the addon records quest timers); without
  a timer they get their full limit, with a note, and a delivery no longer in the bags has
  spoiled: it is abandoned. Something looted that spoils (the Undamaged Venom Sac) is handed in
  first, as the snapshot doesn't say when it was looted: half its time is taken as gone. It also
  notes quests the dataset doesn't
  know, a race token it doesn't know, a hearthstone set before the addon saw it, and an
  XP-per-level mismatch with our table. The log's quests are marked as found
  (`ActiveQuest::found`): the planner goes out of its way for one only when the trip is worth
  it, as for a new quest, and otherwise does it when the route passes by (see
  [planner.md](planner.md), "moves on"). The Family Crypt, carried from level 13, is no
  longer a trip back to Tirisfal at 29.
- **Settings:** `sim::settings_from` takes race, class, position, level, rested XP and known
  flight points from the snapshot, the rest from the plan file. The snapshot is the main
  character's: in a group, the others start as the plan has them, until each gets a snapshot
  of its own ([groups.md](groups.md)). Forever's Skyborne race is
  read from any race token naming Skyborne, with the faction (`UnitFactionGroup`) picking
  the Alliance or Horde side; the exact token is still **(verify)**.
- **Adjustments** (`planner::Adjustments`, RON): `skip` (quests never to plan) and `slower`
  (kill-time multipliers per NPC, e.g. a crowded camp).
- **`wgm replan`**: dataset, plan file, snapshot, optional adjustments; writes the Markdown and
  RestedXP guides, named "… (from level N)". For a group, `--snapshot` once per character, the
  main first, and the guides are "… (from levels 8 and 7)"; see
  [groups.md](groups.md#starting-conditions).
- **Real objective counts:** `--save-counts data/forever/objective_counts.ron` adds the counts
  the game reported where they differ from the dataset's guess. `wgm import` applies that file
  (`Source::Log`), so every re-plan makes the data a little more correct.
- **Comparison and pace** (`sim::calibrate`): every RestedXP guide is written with a
  `predictions.ron` next to it: each accept's and turn-in's predicted time and level, and for a
  re-plan the snapshot time it started from. `wgm replan` reads the one in its `--restedxp`
  folder before replacing it (or `--previous <file>`), and matches the addon's logged accepts
  and turn-ins after that start (each quest's first accept and first turn-in) to the
  predictions. Real over predicted time, summed over consecutive matched events (gaps over 20
  minutes and three times the prediction count as breaks), is your pace. A guide from a fresh
  character counts from your first accept; older `predictions.ron` files have turn-ins only,
  and then the stretch before the first turn-in is lost. The report also gives the plan's
  expected level at the last matched event against your real one. `--use-pace` re-plans with kill times scaled by it (`TimeModel::pace`); travel isn't
  scaled, since measured runs matched the model.
- **Kill XP** (`sim::calibrate::kill_xp`): accepts don't change XP, so the XP the addon logs
  at two accepts gives the XP gained between them exactly. Taking off the rewards logged at
  the turn-ins in between leaves the XP from kills; the plan's comes the same way from
  `predictions.ron` (`accept_xp`, `rewards`). The report says how they compare ("yours 2644,
  the plan's 3535 (75%)"): fewer kills than planned, from other players taking mobs in a busy
  zone, say, means less XP and later levels. Measured only, not applied yet: it needs more
  play to tell the model what to change. Rested XP counts in both.
- **/played** (`planner::reference::played_levels`): with addons from 2026-11-27 on, level-ups
  carry /played. `wgm replan --compare data/reference/<run>.ron` sets your level times beside
  a reference run's.

- **Strings instead of files:** addons can't use the clipboard on Forever, so the addon's
  window (minimap button: left click copies, right click pastes; or `/wgm`) copies the character as a string
  (`WGM1S:`, CBOR of the snapshot and recent events, Deflate, base64 via `C_EncodingUtil`) and
  imports guide strings (`WGM1G:`, the RestedXP guide text, Deflate, base64), registering them
  with RestedXP and keeping them across logins. Each guide text has a set line (`--
  WoWGuideMaker set: ...`, `export::SET_PREFIX`) naming its guide and listing every part, so
  the addon's window shows which parts are in and which comes next, and ending with the plan's
  fingerprint (`export::signed`), so the addons of a group's characters can tell when they
  follow different plans (see `addon/WoWGuideMaker/README.md`, "Playing together"). The web app reads character strings
  (`exchange::snapshot::from_string`) and re-plans from them in the browser; `wgm replan
  --snapshot` also accepts a file holding one. `wgm plan`/`replan --restedxp` also write
  `guide-string.txt`.

Still to do: pooled calibration of shared parameters from many players' logs.

## 1. Character snapshot (from the game)

The addon writes a snapshot of the character. These client APIs exist on the Forever client;
Questie uses all of them.

| What | API |
|---|---|
| Completed quests | `C_QuestLog.GetAllCompletedQuestIDs()`, falling back to `GetQuestsCompleted()`. `C_QuestLog.IsQuestFlaggedCompleted(id)` checks one quest |
| Quest log | `C_QuestLog.GetNumQuestLogEntries()` and `C_QuestLog.GetInfo(index)` (quest id, headers), or `GetQuestLogTitle(index)` |
| Objective progress | `C_QuestLog.GetQuestObjectives(questID)`: per objective `numFulfilled`, `numRequired`, `finished` |
| Quest timers | `C_QuestLog.GetTimeAllowed(questID)` where the client has it, else `GetQuestTimers()` with `GetQuestIndexForTimer` |
| Level, XP, rested | `UnitLevel("player")`, `UnitXP`, `UnitXPMax`, `GetXPExhaustion()` |
| Position | `C_Map.GetBestMapForUnit("player")`, `C_Map.GetPlayerMapPosition`, then `C_Map.GetWorldPosFromMapPos` for world yards |
| Hearthstone | `GetBindLocation()` for the inn's name; the position is recorded when the hearthstone is set (`HEARTHSTONE_BOUND`), and a bind set before the addon gets a note on import; cooldown from `GetItemCooldown(6948)`. The simulator takes the innkeeper within 20 yards of that position as the bind, so a group's characters bound at one inn share it (docs/groups.md) |
| Known flight points | Only visible at a flight master: record the node states on `TAXIMAP_OPENED`, per character (the dump addon already hooks this event). The map shows only its own continent's, and the first talk to a flight master teaches its flight point without opening it: on "New flight path discovered!" (`UI_INFO_MESSAGE`, `ERR_NEWTAXIPATH`) the flight master talked to or targeted is kept by NPC id (`flightMasters`), and `sim::resolved` adds its flight point. OpenMap's per-character record (`OpenMapCharDB.worldmap.flightsKnown`, by name) is added when it is there |
| Bags | Every slot of the backpack, the bags and the keyring (`C_Container.GetContainerItemInfo`, else `GetContainerItemInfo`): `{ id, count }` pairs, stacks added up |
| Bank | Only readable while it is open: recorded on `BANKFRAME_OPENED`, and again as things move (`PLAYERBANKSLOTS_CHANGED`, `BAG_UPDATE`) until it closes. Before that, Syndicator's record (`Syndicator.API.GetByCharacterFullName(Syndicator.API.GetCurrentCharacter()).bank`) |
| Standing | For the factions in `data/forever/reputations.ron` (Timbermaw Hold; the addon's `FACTIONS`, kept the same by `crates/importer/tests/data_files.rs`): `GetFactionInfoByID(id)`'s sixth value, the raw standing (-3000 is the bottom of Unfriendly, 0 of Neutral), else `C_Reputation.GetFactionDataByID(id).currentStanding`; `{ faction, value }` pairs, since 2026-12-07. The client knows every faction's standing, met or not, so a new character's Timbermaw Hold should read -3500 **(verify in game)** |
| Race, class, faction | `UnitRace`, `UnitClass`, `UnitFactionGroup` |
| Gold | `GetMoney()` |

The snapshot maps directly onto the simulator's `State`:

- level, XP, rested;
- position and bind point;
- the quest log with progress;
- completed quests;
- known flight points;
- held items (`MemberState::held`): of the bags, what a plan counts on (`World::bag_items`:
  quest starters, what quests' work needs first, what a boss is summoned with and what that is
  made from); of the bank, only the summoning items, with a note to take them out;
- standings with the factions followed, which open a way or quests (`MemberState::reputation`): the game's
  (`Snapshot::reputation`); from an addon before 2026-12-07, worked out from the quests handed
  in and their kills ([simulation.md](simulation.md), "Standings").

### A bonus: real objective counts

`GetQuestObjectives` returns `numRequired` for every quest in the log. Those are the counts we
currently guess from quest text (`Source::Heuristic`, see
[data-sources.md](data-sources.md)). Every snapshot and log fills in true counts
(`Source::Log`) for the quests a player picked up.

## 2. Getting the snapshot into the app

- **CLI and standalone app:** read the addon's SavedVariables file directly. The game writes it
  on `/reload` or logout.
- **Web app:** a browser can't read the game folder on its own.
  - Built: the addon's character string (`WGM1S:`, compressed and base64-encoded with
    `C_EncodingUtil`), copied in game and pasted into the page. This needs no `/reload`. A
    character that came with a shared guide's link is kept as `WGM1P:` instead, CBOR of the
    snapshot as planning reads it (no event log, money or realm), so it plans the same way.
  - Not built: picking the SavedVariables file in a file dialog, read locally (nothing
    uploaded).

## 3. What can change

Re-planning takes the snapshot plus **adjustments**. Adjustments are kept per character and
apply to every later re-plan, until removed.

| Adjustment | Effect |
|---|---|
| Skip a quest | Never planned again; abandoned at the start when it's in the log. In the web app: the Skip button on any step, or the Skipped quests search on the Plan tab, puts it on the skipped list (kept in the browser, and written into each guide string, which the addon hands back with the character string, so a page that lost its list after Reset or in another browser takes it from a pasted character) without planning; the Plan tab counts the skips waiting for Plan (the player: "When you press skip on the map view, there is no indication that a plan is running"), and the step's button (then "Skipped") or the list's pill takes it back. Showing what else a skip removes (follow-ups in the chain) is still to do |
| Too slow here | A time multiplier for a quest's objectives, an NPC or a zone (e.g. ×2 for a crowded camp) |
| Rarer than expected | An override for a drop chance, from what you've seen |
| Settings changed | The group's characters, dungeons, class quests: any planner setting |
| Must do | Pin a quest you want regardless (e.g. a class quest reward) |

Built (`planner::Adjustments`): skips (`PlanOptions::skip`) and time multipliers per NPC
(`TimeModel::npc_factor`). Still to do: multipliers per quest and zone, drop-chance overrides,
and pinned quests.

The planner treats skipped quests like quests that don't exist, and pinned quests as
mandatory.

## 4. Flow

1. Play with the current guide. The logging addon records timestamps per step.
2. Something goes wrong, or you just want a check-in. `/reload` (or copy the export string).
3. In the app, load the snapshot. Still to do: showing where you stand against the plan,
   for example "level 23, 14 minutes behind; *The Defias Brotherhood* took 2× the predicted
   time" (`wgm replan` prints the pace and the level at the last step matched so far).
4. Add adjustments if needed, then re-plan. The done part stays. The planner plans from the
   snapshot state to the target level.
5. Load the new guide in game (`/reload`).

The same snapshot and adjustments always give the same new guide.

## 5. Feeding calibration

Snapshots and step timestamps show where predictions and reality differ. They feed calibration
(milestone 6) in two ways:

- **Per player:** this character is slower or faster at killing than the default model, and
  the factor applies to its re-plans.
- **For everyone:** pooled logs fix shared parameters (kill times, downtime, real drop rates,
  objective counts).

The two are kept apart. A crowded camp on one realm at launch shouldn't slow everyone's
guides forever, so per-quest "too slow" adjustments stay personal unless the logs show a
consistent pattern.

## Open questions

- **Picked-up items:** quests started by items, and items picked up for future quests, are
  not in the quest log until used. Should the snapshot also record relevant bag items
  (`GetItemCount`)?
- **Abandoned quests:** a quest you abandoned isn't completed, but is still possible. The
  planner can offer it again. Should it, by default?
