# WoWGuideMakerPath addon

A test tool for the walk grid ([docs/pathfinding.md](../../docs/pathfinding.md)): it shows the
way along paths planned over the client's terrain, and records where you actually went, so
the two can be compared.

## Paths

`wgm terrain addon` plans the routes in `data/forever/path-checks.ron` and writes them to
`Paths.lua` in this folder (not committed: it's built from the client's map data):

```powershell
cargo run --release -p cli -- terrain addon --client "D:\Games\World of Warcraft"
```

Then `/reload` in game.

## Use

- `/wgmpath` lists the paths. `/wgmpath 2` walks the second one.
- A window (drag it to move it) shows:
  - an arrow towards the next waypoint and the distance to it;
  - what the way there is like ("swim", "steep climb 45°, jump", "drop down 60°");
  - the time so far against the planned time.

  Where the client supports it, the next waypoint also gets the map's own pin. Waypoints are
  reached within 6 yards; cutting a corner past one is fine.
- `/wgmpath stuck <words>` marks where you are, e.g. `/wgmpath stuck cliff, can't climb`.
  `/wgmpath note <words>` does the same for anything else worth knowing.
- `/wgmpath next` and `/wgmpath back` move to the next or previous waypoint; `/wgmpath stop`
  ends the run.

Each run is saved in `WoWGuideMakerPathDB` (the last 20), and written to the SavedVariables
file on `/reload` or logout:
- the path's name and planned time;
- a position every second, as `t, x, y, flags` (flags: 1 swimming, 2 falling, 4 mounted);
- when each waypoint was reached;
- your notes.

## Install

Link this folder into the game's addon folder:

```powershell
# From the repo root:
New-Item -ItemType Junction -Path "D:\Games\World of Warcraft\_forever_\Interface\AddOns\WoWGuideMakerPath" -Target "$PWD\addon\WoWGuideMakerPath"
```
