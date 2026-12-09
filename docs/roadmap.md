# Roadmap

## Milestones

1. **Workspace and model.** ✅ Done. Cargo workspace, the `model` crate with validation, and
   the hand-made Thornvale fixture (39 quests now). See [data-model.md](data-model.md).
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
   - ✅ Zones from the client's terrain (`wgm import --client`): every chunk's area, so
     zone borders follow the game's, not the spawns'.
   - ✅ Quest XP QuestieDB lacks, from saved Wowhead NPC pages (`data/forever/quest_xp.ron`:
     the librarians' books and Crest of Lordaeron).
   - ⏳ Wowhead tooltip check, falling back to the saved-page workflow: objective counts,
     drop sample sizes, rewards. Looked at by hand once: the tooltip has objective counts but
     no XP.
   - ⏳ QuestieDB dynamic corrections (character-dependent).
3. **Simulator and travel.** ✅ Done; see [simulation.md](simulation.md).
   - `travel`: hub network over flights, boats and zeppelins, with walking and riding speeds.
   - `sim`: XP rules, time model, hotspots, and a deterministic step simulator with shared
     kill credit, group drop splitting and respawn limits.
   - `wgm simulate` and the Northshire reference route: 42:26 to Goldshire at level 5,
     which is plausible. Grinding is a step since 2026-12-03, the fallback where no quest is
     left (see [planner.md](planner.md#grinding-as-the-fallback)); flight point discovery is
     done (flight paths are learned at flight masters as the route passes them).
4. **First planner and CLI.** ✅ Done; see [planner.md](planner.md).
   - Greedy planner: pick up, work and turn in nearby, else move on to the best action
     anywhere. Quests must beat 0.6 × the grinding rate. Starts from any state.
   - `wgm plan` writes a route, a Markdown guide and a RestedXP guide addon, with zone
     coordinates from the dump.
   - Human Warrior 1–10: 2:29:47, 40 quests, planned in 0.2 s at the time. Current numbers
     are in `plans/baseline.ron`.
   - The RestedXP output loads in game; guides of more than 250 steps go in parts.
5. **Better planner.** Started: an improvement pass that moves steps and blocks
   ([planner.md](planner.md#improvement-pass)). Still to do: boundary value function,
   overlapping windows, beam over end states, ALNS.
   - ✅ The hearthstone: hearth back when it saves 3 minutes or more, set it at hubs on the way
     ([planner.md](planner.md#the-hearthstone)).
   - ✅ Dungeons alone (the Dungeons goal: a guide for nothing else) and along the way (its quests and chains
     picked up in passing, the run at the level of its quests): every quest for a dungeon and
     the chains leading there, then the run, then the hand-ins
     ([planner.md](planner.md#dungeons)). The web page has "Dungeons" (alone, one or several:
     every quest first, the runs back to back, then the hand-ins) and "Level up", each with
     a box per dungeon; a run takes an hour. (Boosted runs and the minutes at a
     dungeon were on the page once; the player dropped them: dungeon XP is "low enough to be
     noise", and a re-plan fixes the rest.)
   - ✅ Picking which quests to do, each with its chain's XP and, once planned, its time and
     XP an hour; warnings for quests far from your level for the Dungeons goal.
   - ✅ Scarlet Monastery a wing at a time: each wing a dungeon of its own, a quest spanning
     wings carried from run to run. Dire Maul, Blackrock Spire and Stratholme too.
   - ✅ Every dungeon the group finder lists, Forever's own among them (The Drowned City,
     Krol'dok Stronghold, Alcaz Prison, Blackmaw Hold, The Shaper's Terrace), with a run (guesses).
   - ✅ Planning time: memos and kills on the way gathered once a trip (2026-12-01): a Tauren
     Hunter 1-20 in the browser from 156 to 49 seconds, the guides the same
     ([architecture.md](architecture.md#where-planning-time-goes-profiled-2026-11-30)).
   - ✅ Travel costs: ways of weighing travel compared over six 1-60s; a step into another zone
     counts 2 minutes more by default, for fewer zone changes
     ([planner.md](planner.md#travel-costs)).
   - ✅ Steps of a quest (`Quest::parent`): done first, while the quest is in the log
     ([planner.md](planner.md#steps-of-a-quest)).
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
   - ✅ `wgm web-data`: the dataset as CBOR (6.8 MB, about 1.4 MB gzipped, without the
     navigation graphs; 82.3 MB with them).
   - ✅ Copy and paste with the game: the character string from the addon re-plans in the
     page; the guide string goes into the addon, which hands it to RestedXP.
   - ✅ Browser tests (`crates/e2e`, headless Chrome).
   - ✅ Planning in a Web Worker; the dataset fetched with a content hash; Try again when it
     fails to load; OpenMap's licence shipped and linked.
   - ✅ A map of the guide beside its steps (lines, worked areas, markers; linked to the list),
     over the continent's map (composed by `wgm compose-maps`) or else the zones' map art,
     following the list (or showing every step).
   - ✅ The result in tabs: the Guide (figures, the guide strings as a grid of copy icons, where
     to meet, the files) and Steps & map, built in the background once the guide shows (its
     continent maps fetched while planning, so it opens at once) and filling the window, the
     wheel stepping through the list; a search box finds a quest's steps by name or id.
   - ✅ Tags on the steps, the search and the map: a dungeon's quests and run carry its name
     (a diamond marker), a class's quests the class (a ring in its colour round the marker).
   - ✅ 1-60 plans, with a progress bar while planning and a step list that stays quick. The
     suggested target is 20, or 10 levels above the character when that's higher.
   - ✅ Hosted for testers on Cloudflare R2 (`wgm release`, `wgm upload`): files named by
     their content, "New version: reload", "Get the addon", Copy report (`wgm report`); see
     [distribution.md](distribution.md).
   - ✅ Shared guides: a link (or its text file) that replays the route in another browser,
     the same guide, map and steps, without planning; see `crates/web/README.md`.
8. **Pathfinding.** Mostly done, quirks sorted out as play finds them; see
   [pathfinding.md](pathfinding.md). Navigation data built from the client's own terrain,
   water and buildings (read locally, never committed), with hand-made touch-ups and logged
   movement as backups. Guides get markers for detours, swims and cave entrances.
   - ✅ Read the client: `crates/terrain` opens the local CASC storage and decodes a tile's
     heights, holes and water; `wgm terrain tiles` / `wgm terrain tile` (all 988 Kalimdor
     tiles decode; Ratchet's bay and shore check out).
   - ✅ Walk grid: layered 1-yard grid with terrain, water and models' collision, A*, `wgm
     terrain path`, the WoWGuideMakerPath test addon; walked in game: Ratchet to Sen'jin
     both ways, Red Cloud Mesa by the ramp without its enclosure.
   - ✅ Travel graph: navigation graphs for Kalimdor, the Eastern Kingdoms and Zephras Isle
     in the dataset, used by `travel` for runs, drawn on the web map; plans run over the real
     terrain.
   - ✅ WMOs, floors under the terrain and elevators; guide steps at elevators and zone
     borders; no straight runs, and landmarks for long searches.
   - ✅ Locked doors with their keys (the Searing Gorge gate), Timbermaw Hold's tunnels from
     Unfriendly with the standing earned on the way, and closed borders over the hills round
     them.
   - ⏳ Cave entrance and swim markers, movement logging, touch-ups, and smaller graphs for
     the web (82.3 MB of web data with all three).
9. **Static groups.** Built; see [groups.md](groups.md). Different characters leveling
   together, as a multiboxer plays them: one route, a guide per character, each starting from
   its own state. First pair: a Tauren Druid and an Orc Rogue.
   - ✅ Solo as a group of one: settings and state per character, solo plans unchanged.
   - ✅ Different characters in the simulator: drops and uses by need, talking and casting
     one character after the other, reports per character.
   - ✅ Planning for a group: everyone to the target, XP weighed per character, training per
     class, plan files starting after solo plans. Tauren Druid and Orc Rogue 6-12 in the
     baseline.
   - ✅ Guides for a group: names in the Markdown guide; one RestedXP guide for the group,
     each character seeing its own steps (a guide each when two can't be told apart and one
     does a step alone, and for a split group's parts alone, which lead on to one guide
     together), guide strings to match.
   - ✅ Snapshots per character: `wgm replan --snapshot` per account, calibration from every
     character's log.
   - ✅ The web app's list of characters, and copy buttons for the guide strings.
   - ✅ Training trips once someone's training is overdue, and untrained characters killing
     slower in the simulator.
   - ✅ Class travel spells: mage teleports and portals, Teleport: Moonglade (hand-made data).
   - ✅ Going alone before a hearth (the druid's Moonglade: training, the bear form chain), and
     class quests always worth doing (`class_quests`).
   - ✅ Starting apart: each character alone from its own starting area, the planner picking
     the level and place they meet (quickest, with a danger rule for the run), guides alone
     then together. Tauren Druid and Orc Rogue 1-12 in the baseline.
   - ⏳ Other solo legs; leaving a character out of a quest; quest sharing; the druid's flight
     from Moonglade.
10. **Standalone app.** Choose packaging based on how heavy the planner turned out to be.
   Release builds for Windows, Linux and macOS.

## Decided

- **License:** GPL-3.0 ([LICENSE.md](../LICENSE.md)).
- **Web UI:** Yew, kept lightweight.
- **Guide format:** RestedXP's own, registered by our addon (`RXPGuides.RegisterGuide`).
- **Hosting:** Cloudflare R2, built locally ([distribution.md](distribution.md)).
- **Navmesh:** real pathfinding over the client's terrain, see
  [pathfinding.md](pathfinding.md). Winding factors alone weren't enough (the guide sent a
  player swimming across the Ratchet bay).
- **Continent maps:** our own, composed from the zones' art over the client's terrain (`wgm
  compose-maps`); OpenMap's stitched tiles were tried and set aside
  ([data-sources.md](data-sources.md#continent-maps)).

## Open questions

- **Skyborne's starting flight point:** to look up, in game or on the wiki. Every
  other race starts knowing its home city's (`Race::home_flight_point`); Skyborne starts with
  none until we know which it is. Check the night elves' Rut'theran Village at the same time.
- **QuestieDB dynamic corrections.** Corrections that depend on faction, race or class stay in
  QuestieDB's Lua and aren't applied yet. Check how many there are and whether they matter for
  leveling routes.
- **Polestar** ([polestar.md](polestar.md)): import forever-db's objective counts, map frames
  and recorded escort times? Write Polestar guides as well as, or instead of, RestedXP guides?
- **Quests with no start or end.** About 130 in the current build. Drop them in the importer,
  or leave them for the planner to ignore?
- **Standalone distribution.** Native shell around the web app, local server plus native
  planner, or CLI only. Decide after milestone 7. gpui was tried and set aside (its browser
  build needs nightly Rust); see [standalone-app.md](standalone-app.md).
- **Wowhead tooltip coverage.** The tooltip has Forever's objective counts but no quest XP;
  saved NPC pages have the XP of the quests they start and end. Drop data is still to check.
- **Forever rule changes.** Mount level and cost, XP formulas, quest XP falloff, group bonus.
  Verify all of them from the wiki and logs.
