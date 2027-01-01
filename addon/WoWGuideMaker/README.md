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
  kept for this character: it loads again on every login until the character imports
  another. Each character on the account keeps its own (the player: "My paladin guide got
  removed when I loaded my priest guide on the same account"). A guide kept from before, one
  for the whole account, goes to the first character of the class it was made for to log in.
  (`/reload` if RestedXP doesn't list it straight away.) A character string pasted there, or
  anything else, is turned away with a line saying what it was.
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

**Remove guides** (in the window's Guide section, or `/wgm clear`) takes this character's
WoWGuideMaker guides out of RestedXP, after asking; other characters keep theirs. RestedXP has
no way to drop a guide it has loaded, so the game reloads to finish. Importing another plan
replaces the character's saved one too, but the old plan's parts stay in RestedXP's list
until the next reload. Each plan's parts are in a submenu of
their own under WoWGuideMaker ("Paladin & Mage 27-37"). The character keeps its skipped
quests (below) through Remove guides: before 2026-12-08 they went with the guides.

Both strings are base64 of Deflate-compressed data, made with the client's `C_EncodingUtil`;
the character string holds CBOR of the snapshot and the last 500 logged events, the addon's
version (`1+dd3f8d07` from a release, which stamps it) and the guide and step RestedXP has the
character on. So a tester's character string is also their report: where they were, and what
they did on the way there. It also hands back the quests the guide the character imported
last was planned without: the web app writes them into each guide (`-- WoWGuideMaker skipped:
5621 90017`, from `export::SKIP_PREFIX`), the addon keeps them with the character's guide, and
a page that has lost its skipped quests (Reset, another browser) takes them back from the
pasted character (the player: "Save skipped quests in exports so we don't have to reenter them
if we reset the web"). The character string is made as the window opens and again after each
import, so a character copied right after importing its guide, in the same window, carries
that guide's skipped quests (before 2026-12-07 it was the string from before the import).
`/wgm status` prints a summary instead of opening the window.

RestedXP's own Import window takes only strings encrypted for your account (its protection for
its paid guides), so WoWGuideMaker guides go through this addon instead.

It keeps, per character:

- **A snapshot**, refreshed every minute while playing, after turn-ins and level-ups, and on
  `/reload` (a logout reading, which the client reports empty, never replaces a good one):
  level, XP, rested XP, position,
  completed quests, the quest log with each objective's progress and the time left on timed
  quests, hearthstone and its cooldown, known flight points, and what the bags hold (the
  keyring too), so a re-plan knows what the character has already: Gahz'rilla's Mallet of
  Zul'Farrak isn't fetched again (the player: "Can we tell if it is already available for a
  player when planning?"). And the standing with Timbermaw Hold, whose furbolgs let you
  through their tunnels from Unfriendly: a re-plan takes the game's (furbolgs killed beyond the
  quests count too) instead of working it out from the quests (since 2026-12-07). `/wgm
  status` prints it, in the game's points: -3000 is the bottom of Unfriendly, 0 of Neutral.
  With Barkskin Burrow's too (since 2027-01-01), whose quests in Mount Hyjal ask for Neutral.
- **What the bank holds**, recorded while it is open (the game shows the bank only then).
  With the **Syndicator** addon installed, its own record of the bank is used until this addon
  has seen the bank itself (the player: "Can we use OpenMap for flight point data and
  Syndicator for bag data if they are available?"). Planning counts on only a few items:
  quest starters and what quests need come from the bags, and from the bank only what a boss
  is summoned with (or that is made from), with a note to take it out.
- **Where your hearthstone is set**, recorded when you set it at an innkeeper. Set it once
  with the addon running so re-plans know where hearthing takes you.
- **Known flight points**, recorded each time you open a flight map, and each flight master
  that teaches you one ("New flight path discovered!": the first talk teaches it and opens no
  map, and a flight map shows only its own continent's). With the **OpenMap**
  addon installed, the flight points it saw the character learn (its own record, by name)
  count too, from before this addon was there. Until a flight map has opened with either
  running, none are known, and the guide walks and sends you for flight paths you have: from
  level 10 the window says "No flight paths recorded yet" when you copy your character (a
  tester's level 42 guide walked everywhere).
- **An event log** with timestamps (quests accepted and turned in, level-ups), for calibrating
  predictions later: each event with your level, XP, a turn-in's XP reward, and **/played**.
  The addon asks the game for /played once a session (at login or `/reload`, without the usual
  chat message) and counts on from there, so level-ups carry exact /played times to compare
  with reference runs. The snapshot has /played too.

## Playing together

When a group's characters each run the addon (several accounts, or friends), they keep an eye
on each other (the player, after a mage followed an older guide than its paladin: "Since we
can read from rested xp maybe we should set up some sync for when you have multiple
characters?", and "lets give a warning if we're not on the same steps as well, with some
leeway"). Every few seconds while in a party, each addon tells the others, in a short addon
message (prefix `WoWGuideMaker`, sent only when something changed and every 30 seconds):

- the guide RestedXP has the character on (`RXPCData.currentGuideName`);
- the plan it's from: the fingerprint at the end of the guide's set line (`-- WoWGuideMaker
  set: <guide> | <tag> | <part> | <parts> | <fingerprint>`, from `export::signed`). Every part
  of one plan, alone or together, for every character, has the same; any other plan, an older
  build's or one planned again, has another;
- where it is in the plan: the latest `#wgmstep` among RestedXP's active steps
  (`RXPFrame.activeSteps`; the current step and the reminders before it). Each step of a
  group's guide has one: the seconds of the plan done together before it and once it's done
  (`#wgmstep 1534 2134`). Steps someone does alone take none, so a character waiting for the
  other's errand is where the plan has it.

A character's own message comes back to it, and is left out (it was taken for another's, so
each warned about itself: the player, "And it warns for both characters for some reason").

Each addon compares the others with its own character and prints a line in chat (and in the
middle of the screen) when one is:

- **on another guide**: "Mage is on another guide: Paladin & Mage 28-32 07244aa (1/2); you're
  on Paladin & Mage 29-33 eb2959e (1/2)." Import the same guide on both.
- **more than 5 minutes of the plan away**: "Mage is 7 min of the plan behind you." Again
  each time it grows by another 5 minutes; "Mage is with you again." once they're within 2½.
  The distance is from the end of the one's step to the start of the other's: the steps one
  has done that the other hasn't begun. One a step ahead is with the other however long that
  step is, so finishing a long trip a moment before the other doesn't warn (the player: "The
  warning can trigger instantly if a step has long travel next").

The first time a character is heard: "Mage is with you; you'll be told if you drift apart."
The window lists the party under the guide (green with you, gold apart, red on another
guide), and so does the minimap button's tooltip; `/wgm party` prints it. A character that
isn't on one of our guides holds no one to anything. Guides from before the fingerprint and
the step places are compared by neither. These are RestedXP's internals, not an API: an
update could rename them, and the warnings would stop.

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
and the window; it prints a line when it copies your character, when a party member drifts
apart or is on another guide, and on errors. Its only messages are the short ones to the party
above.
