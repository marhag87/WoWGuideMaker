# WoWGuideMaker addon

Records your character's progress so WoWGuideMaker can plan the rest of the way from where you
actually are, and loads guides from the web app into RestedXP. See
[docs/replanning.md](../../docs/replanning.md).

## Copy and paste, no files

Addons can't use the clipboard on Forever (`CopyToClipboard` is blocked, and reading it was
never possible), so the addon gets as close as it can with the minimap button (a book on the
minimap's edge; drag it to move it):

- **Left click: copy my character.** Opens the window with your character as a string
  (`WGM1S:…`), selected. Press Ctrl+C: it copies and the window closes. Paste it into the web
  app, which plans from where you are.
- **Right click: paste a guide.** Opens the window with an empty box. Press Ctrl+V with a
  guide string from the web app (`WGM1G:…`, "Copy guide for the game") and it's imported at
  once. The guide is handed to RestedXP through its public `RXPGuides.RegisterGuide`, appears
  under the WoWGuideMaker group, and is kept: it loads again on every login until you import
  another. (`/reload` if RestedXP doesn't list it straight away.)

The window names the current guide with the web app version that made it, e.g. "Tauren
Hunter 1-14 (from level 11) v1 (web app 5c3333b)": compare it with the version on the web
page.

`/wgm` opens the same window with buttons for both (Copy my character, Import guide).
`/wgm minimap` hides or shows the button.

Both strings are base64 of Deflate-compressed data, made with the client's `C_EncodingUtil`;
the character string holds CBOR of the snapshot and the last 500 logged events.
`/wgm status` prints a summary instead of opening the window.

RestedXP's own Import window takes only strings encrypted for your account (its protection for
its paid guides), so WoWGuideMaker guides go through this addon instead.

It keeps, per character:

- **A snapshot**, refreshed every minute while playing, after turn-ins and level-ups, and on
  `/reload` (a logout reading, which the client reports empty, never replaces a good one):
  level, XP, rested XP, position,
  completed quests, the quest log with each objective's progress, professions, hearthstone and
  its cooldown, known flight points.
- **Where your hearthstone is set**, recorded when you set it at an innkeeper. Set it once
  with the addon running so re-plans know where hearthing takes you.
- **Known flight points**, recorded each time you open a flight map.
- **An event log** with timestamps (quests accepted and turned in, level-ups), for calibrating
  predictions later.

## Install

Link this folder into the game's addon folder:

```powershell
# From the repo root:
New-Item -ItemType Junction -Path "D:\Games\World of Warcraft\_forever_\Interface\AddOns\WoWGuideMaker" -Target "$PWD\addon\WoWGuideMaker"
```

## Use

1. Play. `/wgm` prints what the next snapshot holds.
2. When you want a new guide, `/reload` so the game writes the SavedVariables file.
3. Re-plan:

   ```powershell
   cargo run --release -p cli -- replan --dataset out\dataset.ron --plan plans\tauren-hunter-1-10.ron --snapshot "D:\Games\World of Warcraft\_forever_\WTF\Account\<ACCOUNT>\SavedVariables\WoWGuideMaker.lua" --guide out\replan.md --restedxp out\WoWGuideMaker_Guide
   ```

   Add `--character Realm/Name` when the file holds several characters, and
   `--adjustments <file>` for quests to skip or camps that are slower than predicted.
   Each re-plan compares your logged turn-ins with what the guide you were following predicted
   (its `predictions.ron`, in the `--restedxp` folder), and `--use-pace` plans with your own
   pace.
   `--save-counts data/forever/objective_counts.ron` keeps the real objective counts the game
   reported, for the next `wgm import`.
4. Copy the guide addon to `Interface\AddOns` and `/reload`.

The addon only reads game state. It has no UI, does nothing in combat, and prints a line only
when you type `/wgm`.
