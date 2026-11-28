# Roadmap

## Milestones

1. **Workspace and model.** ✅ Done. Cargo workspace, the `model` crate with validation, and
   the hand-made Thornvale fixture (25 quests). See [data-model.md](data-model.md).
2. **Importer.** Mostly done; see [data-sources.md](data-sources.md).
   - ✅ QuestieDB (Forever) TOC store and support files: quest XP, drop rates, zones,
     dungeons.
   - ✅ In-game dump addon for map placements and the flight network. This replaces the
     planned client DB2 export.
   - ✅ Conversion to `Dataset`, `wgm import`, import and validation reports.
   - ✅ First real run with a dump from the game: every spawn placed, every flight master
     matched. Fixes applied: vendor sources, better guessed drop rates, unknown droppers
     skipped.
   - ✅ Flight hop recording works in game (12 hops from one Horde flight master). Reverse
     hops are added on import.
   - ✅ Full flight network, transports and measured flight times from OpenMap (optional
     input). The dump's hops all match it. Measured speed: 29.7 yd/s.
   - ⏳ Wowhead tooltip check, falling back to the saved-page workflow: objective counts,
     drop sample sizes, rewards.
   - ⏳ QuestieDB dynamic corrections (character-dependent).
3. **Simulator and travel.** ✅ Done; see [simulation.md](simulation.md).
   - `travel`: hub network over flights, boats and zeppelins, with walking and riding speeds.
   - `sim`: XP rules, time model, hotspots, and a deterministic step simulator with shared
     kill credit, group drop splitting and respawn limits.
   - `wgm simulate` and the Northshire reference route: 42:26 to Goldshire at level 5,
     which is plausible. Dungeons and grinding are still open; flight point discovery is
     done (flight paths are learned at flight masters as the route passes them).
4. **First planner and CLI.** ✅ Done; see [planner.md](planner.md).
   - Greedy planner: pick up, work and turn in nearby, else move on to the best action
     anywhere. Quests must beat 0.6 × the grinding rate. Starts from any state.
   - `wgm plan` writes a route, a Markdown guide and a RestedXP guide addon, with zone
     coordinates from the dump.
   - Human Warrior 1–10: 2:29:47, 40 quests, planned in 0.2 s at the time. Current numbers
     are in `plans/baseline.ron`.
   - The RestedXP output is untested in game.
5. **Better planner.** Started: an improvement pass that moves steps and blocks
   ([planner.md](planner.md#improvement-pass)). Still to do: boundary value function,
   overlapping windows, beam over end states, ALNS.
   - ✅ The hearthstone: hearth back when it saves 3 minutes or more, set it at hubs on the way
     ([planner.md](planner.md#the-hearthstone)).
   - ⏳ Dungeons, one at a time, "at some point" or "now", with the quests to do picked from
     their chain XP and XP per hour ([planner.md](planner.md#planned-dungeons)).
6. **Snapshots, re-planning, logging and calibration.** In progress; see
   [replanning.md](replanning.md).
   - ✅ `addon/WoWGuideMaker`: per-character snapshot, hearthstone position, known flight
     points, event log.
   - ✅ Snapshot import, `Simulator::restore`, adjustments (skip, slower NPCs), `wgm replan`.
   - ✅ Real objective counts saved from snapshots and applied on import (`Source::Log`).
   - ✅ Comparison with the route followed, and a personal pace factor from the event log.
   - ⏳ Pooled calibration of shared parameters (kill times, downtime, drop rates).
   - The addon writes a character snapshot (completed quests, quest log with objective
     progress, level/XP/rested, position, hearth, known flights) and step timestamps.
   - `wgm replan` loads a snapshot plus adjustments (skip quest, slow camp, drop overrides)
     and plans the rest of the way.
   - Calibration (`sim::calibrate`) fits a player's pace today; fitting shared parameters
     from many players' logs is still to do. Real objective counts from `GetQuestObjectives`
     replace the guessed ones.
7. **Web app.** In progress; see [crates/web/README.md](../crates/web/README.md).
   - ✅ Yew app built with Trunk: settings form, planning in the browser, route view with
     predicted level and time, Markdown and RestedXP (zip) downloads.
   - ✅ `wgm web-data`: the dataset as CBOR (7.4 MB, 1.6 MB gzipped).
   - ✅ Copy and paste with the game: the character string from the addon re-plans in the
     page; the guide string goes into the addon, which hands it to RestedXP.
   - ✅ Browser tests (`crates/e2e`, headless Chrome).
   - ✅ Planning in a Web Worker; the dataset fetched with a content hash; Try again when it
     fails to load; OpenMap's licence shipped and linked.
   - ✅ A map of the guide beside its steps (lines, worked areas, markers; linked to the list),
     over the world map art of the zones with steps, following the list as you scroll (or
     showing every step),
     and a target 10 levels above the character by default, with a warning for longer plans.
   - ⏳ Shareable settings URLs, static hosting.
8. **Pathfinding.** Next, top priority; see [pathfinding.md](pathfinding.md). Navigation
   data built from the client's own terrain, water and buildings (read locally, never
   committed), with hand-made touch-ups and logged movement as backups. Guides get markers
   for detours, swims and cave entrances.
   - ⏳ Read the client (CASC, Kalimdor tiles), walk grid, travel graph, guide markers, WMOs
     (caves, floors), Eastern Kingdoms, movement logging, touch-ups.
9. **Standalone app.** Choose packaging based on how heavy the planner turned out to be.
   Release builds for Windows, Linux and macOS.

## Decided

- **License:** GPL-3.0 ([LICENSE.md](../LICENSE.md)).
- **Web UI:** Yew, kept lightweight.

## Open questions

- **Skyborne's starting flight point:** to look up, in game or on the wiki. Every
  other race starts knowing its home city's (`Race::home_flight_point`); Skyborne starts with
  none until we know which it is. Check the night elves' Rut'theran Village at the same time.
- **QuestieDB dynamic corrections.** Corrections that depend on faction, race or class stay in
  QuestieDB's Lua and aren't applied yet. Check how many there are and whether they matter for
  leveling routes.
- **Quests with no start or end.** About 130 in the current build. Drop them in the importer,
  or leave them for the planner to ignore?

- **Standalone distribution.** Native shell around the web app, local server plus native
  planner, or CLI only. Decide after milestone 7.
- **Wowhead tooltip coverage.** Does the tooltip JSON include quest XP and drop data for Forever?
  This decides how much of the saved-page workflow we need.
- **Guide format.** Emit RestedXP's guide format directly, or our own format with a small
  display addon? Check how RestedXP loads third-party guides.
- **Forever rule changes.** Mount level and cost, XP formulas, quest XP falloff, group bonus.
  Verify all of them from the wiki and logs.
- **Navmesh.** Decided: real pathfinding over the client's terrain, see
  [pathfinding.md](pathfinding.md). Winding factors alone weren't enough (the guide sent a
  player swimming across the Ratchet bay).
