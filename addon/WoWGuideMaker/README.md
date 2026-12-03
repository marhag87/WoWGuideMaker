# WoWGuideMaker addon

Records your character's progress so WoWGuideMaker can plan the rest of the way from where you
actually are, and loads guides from the web app into RestedXP. See
[docs/replanning.md](../../docs/replanning.md).

## Copy and paste, no files

Addons can't use the clipboard on Forever (`CopyToClipboard` is blocked, and reading it was
never possible), so the addon gets as close as it can with one window, redesigned on the
canvas with the player ("The addon, redesigned"): no buttons, and the how-to in hover text. The
minimap button (a spyglass on the minimap's edge; drag it to move it) opens it:

- **Your character** (left click): your full name, level, class and zone, how old the
  snapshot is, and your character as a string (`WGM1S:…`) in a one-line box, selected. Press
  Ctrl+C: it copies and the window closes. Paste it into the web app, which plans from where
  you are. (The old window showed the whole string, a wall of text.)
- **Guide** (right click: the keyboard is in its paste box): the current guide's name and the
  web app version that made it ("Tauren Hunter 1-60 b9d50ff": compare it with the version on
  the web page), a chip per part with its levels, ticked once imported, the next one in gold,
  and a one-line box. Press Ctrl+V with a guide string from the web app's Guide tab (`WGM1G:…`)
  and it's imported at once, the box cleared for the next. The guide is handed to RestedXP
  through its public `RXPGuides.RegisterGuide`, appears under the WoWGuideMaker group, and is
  kept: it loads again on every login until you import another. (`/reload` if RestedXP
  doesn't list it straight away.) A character string pasted there, or anything else, is
  turned away with a line saying what it was.
- **Long guides come in parts**, each a RestedXP guide that leads to the next: paste them one
  at a time, later parts when you get to them. **A group that started apart** has each
  character's guide alone, then the guide together, chips "ALONE 1-10" and "TOGETHER 10-12".
  Each guide's text has a set line (`-- WoWGuideMaker set: <guide> | <tag> | <this part> |
  <every part>`, from `export::SET_PREFIX`), which names the guide and lists all its parts:
  the window shows the parts from it, and keeps the parts of one guide together, a different
  guide replacing them. (Before it, the addon grouped parts by a solo guide's ", part 3/11"
  name, so a group's parts, "Paladin & Mage 14-17 v1 (3/11)", and a guide alone followed by
  the guide together replaced each other. Guides from before still import, without chips.)
- The minimap button's tooltip names the current guide and how many of its parts are in.

`/wgm` opens the window too. `/wgm minimap` hides or shows the button.

**Remove guides** (in the window's Guide section, or `/wgm clear`) takes every WoWGuideMaker
guide out of RestedXP, after asking. RestedXP has no way to drop a guide it has loaded, so the
game reloads to finish. Importing another plan replaces the saved one too, but the old plan's
parts stay in RestedXP's list until the next reload. Each plan's parts are in a submenu of
their own under WoWGuideMaker ("Paladin & Mage 27-37").

Both strings are base64 of Deflate-compressed data, made with the client's `C_EncodingUtil`;
the character string holds CBOR of the snapshot and the last 500 logged events, the addon's
version (`1+dd3f8d07` from a release, which stamps it) and the guide and step RestedXP has the
character on. So a tester's character string is also their report: where they were, and what
they did on the way there.
`/wgm status` prints a summary instead of opening the window.

RestedXP's own Import window takes only strings encrypted for your account (its protection for
its paid guides), so WoWGuideMaker guides go through this addon instead.

It keeps, per character:

- **A snapshot**, refreshed every minute while playing, after turn-ins and level-ups, and on
  `/reload` (a logout reading, which the client reports empty, never replaces a good one):
  level, XP, rested XP, position,
  completed quests, the quest log with each objective's progress and the time left on timed
  quests, hearthstone and its cooldown, known flight points.
- **Where your hearthstone is set**, recorded when you set it at an innkeeper. Set it once
  with the addon running so re-plans know where hearthing takes you.
- **Known flight points**, recorded each time you open a flight map. Until one has opened
  with the addon running, none are known, and the guide walks and sends you for flight paths
  you have: from level 10 the window says "No flight paths recorded yet" when you copy your
  character (a tester's level 42 guide walked everywhere).
- **An event log** with timestamps (quests accepted and turned in, level-ups), for calibrating
  predictions later: each event with your level, XP, a turn-in's XP reward, and **/played**.
  The addon asks the game for /played once a session (at login or `/reload`, without the usual
  chat message) and counts on from there, so level-ups carry exact /played times to compare
  with reference runs. The snapshot has /played too.

## Install

Testers get the addon as a zip from the web app ("Get the addon"), unpacked into
`Interface/AddOns` (see [docs/distribution.md](../../docs/distribution.md#the-addon)). From a
copy of the repository, link this folder into the game's addon folder instead:

```powershell
# From the repo root:
New-Item -ItemType Junction -Path "D:\Games\World of Warcraft\_forever_\Interface\AddOns\WoWGuideMaker" -Target "$PWD\addon\WoWGuideMaker"
```

## Use

1. Play. `/wgm status` prints what the next snapshot holds.
2. When you want a new guide, `/reload` so the game writes the SavedVariables file.
3. Re-plan:

   ```powershell
   cargo run --release -p cli -- replan --dataset out\dataset.ron --plan plans\tauren-hunter-1-10.ron --snapshot "D:\Games\World of Warcraft\_forever_\WTF\Account\<ACCOUNT>\SavedVariables\WoWGuideMaker.lua" --guide out\replan.md --restedxp out\WoWGuideMaker_Guide
   ```

   Add `--character "Name Surname"` when the file holds several characters (the first name
   alone does when no other character there has it; the addon keys characters by full name,
   since many of Forever's share a first name), and
   `--adjustments <file>` for quests to skip or camps that are slower than predicted.
   Each re-plan compares your logged turn-ins with what the guide you were following predicted
   (its `predictions.ron`, in the `--restedxp` folder), and `--use-pace` plans with your own
   pace.
   `--save-counts data/forever/objective_counts.ron` keeps the real objective counts the game
   reported, for the next `wgm import`.
4. Copy the guide addon to `Interface\AddOns` and `/reload`.

The addon only reads game state and does nothing in combat. Its only UI is the minimap button
and the window; it prints a line when it copies your character, and on errors.
