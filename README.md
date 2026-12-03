# WoWGuideMaker

Generate your own leveling guide for **World of Warcraft: Forever**.

Pre-made guides assume one setup. WoWGuideMaker builds a route for *yours*:

- who levels together: you alone, or a group of your characters;
- your starting zone;
- which dungeons you want to run;
- which class quests are worth it to you.

It uses quest XP, quest locations, mob XP, drop rates and travel times to search for the
fastest route to your target level. The result is a guide you can load in game.

**Status:** early, working end to end from level 1 to 60: the importer, simulator, planner,
CLI, web app and the addons run, and guides load in RestedXP (in-game testing goes on). See
[docs/roadmap.md](docs/roadmap.md) for what's done and next, and [docs/](docs/README.md) for
the design.

## Distribution

- A hosted web app (Rust + Yew), open to testers for now. The planner runs in your browser, so
  no server is involved.
- A downloadable standalone application. How it is packaged will be decided once we know how
  heavy the planner gets.

Everything is written in Rust except three small in-game Lua addons: one records the
character (and hands guides to RestedXP), one dumps map data for the importer, and one walks
test paths for checking the pathfinding.

## Credits

- Quest, NPC and spawn data is built from [QuestieDB](https://github.com/Questie/Questie).
- The flight network and transports come from
  [OpenMap](https://github.com/openmap-world/openmap): MIT licence, Copyright (c) 2026 OpenMap
  contributors.
- Some quest XP and objective counts QuestieDB lacks were read from
  [Wowhead](https://www.wowhead.com/forever) by hand.
- The web app's map art and icon are Blizzard Entertainment's.

This project is not affiliated with Blizzard Entertainment, Questie, OpenMap or Wowhead.

## License

[GPL-3.0](LICENSE.md).
