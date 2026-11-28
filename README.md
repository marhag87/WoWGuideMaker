# WoWGuideMaker

Generate your own leveling guide for **World of Warcraft: Forever**.

Pre-made guides assume one setup. WoWGuideMaker builds a route for *yours*:

- how many players are in your group;
- your starting zone;
- which dungeons you want to run;
- your professions;
- which class quests are worth it to you.

It uses quest XP, quest locations, mob XP, drop rates and travel times to search for the
fastest route to your target level. The result is a guide you can load in game.

**Status:** early, working end to end for levels 1 to 10: the importer, simulator, planner,
CLI, web app and both addons run, and guides load in RestedXP **(untested in game)**. See
[docs/roadmap.md](docs/roadmap.md) for what's done and next, and [docs/](docs/README.md) for
the design.

## Planned distribution

- A hosted web app (Rust + Yew). The planner runs in your browser, so no server is involved.
- A downloadable standalone application. How it is packaged will be decided once we know how
  heavy the planner gets.

Everything is written in Rust except the two small in-game Lua addons: one records the
character (and hands guides to RestedXP), the other dumps map data for the importer.

## Credits

- Quest, NPC and spawn data is built from [QuestieDB](https://github.com/Questie/Questie).
- The flight network and transports come from
  [OpenMap](https://github.com/openmap-world/openmap): MIT licence, Copyright (c) 2026 OpenMap
  contributors.

This project is not affiliated with Questie or OpenMap.

## License

[GPL-3.0](LICENSE.md).
