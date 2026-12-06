# Design docs

| Doc | Covers |
|---|---|
| [problem.md](problem.md) | What we're optimizing, and which user settings exist |
| [architecture.md](architecture.md) | Crates, targets (CLI, web, standalone) and how data flows between them |
| [data-model.md](data-model.md) | The `model` crate: dataset types, provenance, validation, test fixture |
| [data-sources.md](data-sources.md) | Where each piece of data comes from and the import pipeline |
| [simulation.md](simulation.md) | Simulator state, the time model and XP rules |
| [how-the-planner-works.md](how-the-planner-works.md) | The planner in plain words, for non-specialists: how a route is built, what counts as worth doing, the settings. Start here |
| [planner.md](planner.md) | Splitting the route into level segments, plus search and improvement |
| [pathfinding.md](pathfinding.md) | Routes over the real terrain: navigation data from the client, touch-ups, logged movement |
| [replanning.md](replanning.md) | Re-planning mid-route from a character snapshot, with adjustments (a core goal) |
| [groups.md](groups.md) | Static groups of different characters, as a multiboxer plays them |
| [polestar.md](polestar.md) | Polestar Guides, the closest project: how it differs, and its open data we could use |
| [distribution.md](distribution.md) | Getting the web app to testers: hosting, `wgm release`, caching |
| [standalone-app.md](standalone-app.md) | The downloadable app: what it's for, planning on the GPU, the gpui trial |
| [roadmap.md](roadmap.md) | Milestones and open questions |

Values marked **(verify)** are assumptions from Classic Era. Check them against Forever, using
the wiki and our own logs, before relying on them.
