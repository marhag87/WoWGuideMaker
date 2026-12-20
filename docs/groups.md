# Static groups

**Built:** steps 1 to 8 of the [build order](#build-order) are done; the hard cases below are
next. Plans for a fixed group of
different characters leveling together, the way a multiboxer plays two accounts. The first pair
to plan for is a Tauren Druid and an Orc Rogue.

## What was wrong with group size

`group_size` (gone now) treated the group as copies of one character: same race, class, level
and quests. Kill time was divided by size × 0.85, kill XP was split evenly, and drop quests
needed size × the items. That fit a friend on the same route, not two different characters.
Characters in a static group differ in:

- **class:** trainers, class quests, kill speed;
- **race:** race quests;
- **level:** one can be a few levels ahead, which changes the XP split, which quests are open
  and how much they give;
- **progress:** each has its own completed quests, quest log, known flight points,
  hearthstone and rested XP.

## Scope

- **Start apart, then meet.** Each character levels through its own starting zone with a solo
  guide. Then the player runs one to the other, and the group plan starts there, from different
  states at one place. A plan file can leave where and when to the planner: see
  [Starting apart](#starting-apart).
- **Always together.** The group has one position and one clock. A step only one character
  needs, like its trainer or its class quest, is done with the others along, helping with kills.
- **One guide for the group.** Each client runs the same RestedXP guide, each character seeing
  its own steps; a guide per character when RestedXP can't tell two apart.
- **The main comes first.** The first character is the one played from: the group starts where
  it is, and its guide leads.
- One faction, up to 5 characters (a party).

## Solo is a group of one

Settings and state split into a shared part and a part per character. A solo plan is a group
of one, so there is one simulator and one planner. Today's numbers then test the split: the
baseline must not move. `group_size` goes away; copies are a group of identical characters.

| Shared | Per character |
|---|---|
| Time, position, spawns cleared, who is off alone (`away`) | Level, XP, rested XP, quest log, completed quests, trained level, known flight points, hearthstone bind and cooldown, dungeons run |

`Settings` gets `members`, each with a race, class, start level, rested XP and flight
access. The start position and how dungeons are run
(`dungeon_runs`) stay shared.

## Steps apply to whoever they can

Route steps keep their form. Each one applies to every character it can, and its report says
who that was. A step that applies to no one is an error, like any impossible step today.

| Step | Applies to |
|---|---|
| Accept | Everyone who can accept it: race, class, level, prerequisites, log space, not done yet |
| Complete | Everyone with it in their log. The group works the objectives together |
| Turn in | Everyone who has it complete |
| Train | Characters of the trainer's class |
| Flight path | Everyone who doesn't know it yet |
| Set hearth | Everyone |
| Hearth | Everyone. Needs one shared bind and every hearthstone ready. After one went off alone, only that one when the others wait no further from the inn than a hearth takes: they walk over and keep their hearthstones |
| Go to | The group |
| Abandon | Everyone with it in their log |
| Dungeon | Everyone: the group runs it together |
| Alone | The one character it names; the others wait until it is back where they are or everyone hearths (the one away hearths back; see Hearth: the player, a paladin told to hearth five yards from the inn, "It was a split with the mage, who should teleport and then hearth back") |

## Rules

Values from the wiki are for Classic, all **(verify)** for Forever. Two characters' event logs
side by side can check the XP split: both log the XP of each kill.

- **Kill time:** damage adds up. Kill rate = 0.85 × the sum of each character's solo rate (its
  class, its level against the mob's), and never below the fastest one alone. Two copies give
  ÷ 1.7.
- **Kill XP:** worked out at the group's highest level, times the group bonus, then shared in
  proportion to level: `share = level ÷ sum of levels`. This is warcraft.wiki.gg's two-member
  rule (Mob experience, "Group Experience"), from limited testing before Cataclysm. A mob gray
  to the highest gives nothing; the wiki says the lower character still gets a little, amount
  unknown. Rested XP doubles a character's own share.
- **Quest XP:** each character gets the full XP at its own level, with its own falloff.
- **Kill credit:** shared. Every character with the objective gets the kill.
- **Drops:** each quest item drops for one character (the player, on Forever: "Regular drop
  quests are one only"). Expected kills = the sum of what each still needs ÷ the drop chance;
  quest items drop only for those who need them, and Forever spreads them evenly between them
  **(verify)**. An item a quest needs only one of (a rare's head, a key, a note) drops for
  everyone who needs it ("Most rare (needing one) drop for both"), so one character's kills
  do (`shared_item` in `sim::simulator`). An item that starts a quest mostly drops for everyone who can take
  it ("A lot of quest starters drop for both, but it is not guaranteed"): a pair needs 1.25 on
  average, not 2 (`TimeModel::starter_for_all`, 0.75 **(verify)**). A sure drop, a named
  mob's quest starter (Tideress, Owatanka), drops for everyone: one kill for the group ("All of
  those quest items have 100% and drop for everyone in the party"). Before this, a pair killed a
  rare twice for its quest starter, waiting for the respawn: the Undead Paladin and Mage 24-34
  spent 3.1 hours more on such drops than the Mage alone.
- **Objects:** like drops, each character uses and loots its own **(verify)**: the uses add
  up, and each one counts for one character who still needs it. Uses on creatures (a Taming
  Rod) add up the same way. Exploring a place counts for everyone there.
- **Talking, casting, buying, training:** one player drives both clients, so each character
  does its own, one after the other: accepts, turn-ins, Talk objectives, Cast objectives,
  vendor buys, class training, flight paths and
  setting the hearthstone. Each character after the first adds `switch_seconds` (2 s,
  **(verify)**) for changing windows. Hearthing is one cast each, side by side, a window
  switch apart.
- **Travel:** at the slowest character's speed, so no riding until everyone has a mount.
- **Flights:** only between flight points every character knows. A flight path step teaches
  the flight point to whoever is missing it.
- **Elite quests:** planned for groups of 2 or more by default; `PlanOptions::group_quests`
  turns them off for a group or on alone, and the web page's "Group quests" box sets it (on
  with more than one character until it's clicked). Starting apart, the characters' parts
  alone leave them out: a group's "on" is for the group.
- **Class travel spells** (`Dataset::travel_spells`, see
  [data-sources.md](data-sources.md#travel-spells)): a teleport takes only its caster, so it
  moves the group only when everyone has it (two mages); a portal takes everyone, so one mage
  is enough. Routes use them from anywhere but the zone they land in (no Teleport: Orgrimmar
  from Orgrimmar's Cleft of Shadow to its flight master: a rune spent to skip a short walk;
  `travel::Teleport::zone`): 25 s for a teleport (cast and loading), 30 s for a portal (and
  everyone clicking) **(verify)**. Alone, a druid teleports to Moonglade and a mage to its
  cities.

## Planner

Built in `crates/planner/src/group.rs`. Alone, each rule is what it always was, and solo plans
come out the same.

- **Goal:** every character at the target level. The group's level is its lowest character's:
  segments, the level window's stretch and the end of planning go by it.
- **What XP is worth:** what it saves each character in grinding, by how far each has to go.
  Each character's XP counts × (grinding rate at the group's level ÷ its own) × its share
  (`group::balance`). The group is done when the one with the most XP still to go reaches the
  target, and most quests are shared, so XP only a character ahead gets mostly ends up as XP
  past the target: the shares go by the XP each still needs, counted within half a level of the
  most. Two characters level with each other share evenly, so a quest only one of them takes
  is worth half of one they both do; one half a level ahead gets nothing until the other
  catches up, nor once at the target. The thresholds stay in grinding XP at the group's level.
  Until 2026-12-05 the shares were even however far apart: the Tauren Druid and Orc Rogue's
  6-12 over the terrain took the druid's own Tauren quests in Mulgore while it was ahead, and
  the rogue levelled alone for 56 minutes after the druid reached 12 (5:32 in all; now 5:08,
  both at 12 together). Half a level was measured against a whole one and less over eleven
  pairs, each over straight lines and the terrain: 21 minutes saved in all, one plan 5
  minutes slower (the constant `BALANCE_LEVELS`).
- **Which quests are open:** a quest is open when someone can take it, within the level window
  of that character's level. The planner judges a quest at the highest level of those it is
  for: the others come along and help.
- **Quests someone has done:** a quest someone in the group has handed in is not planned for
  the others, together or as an errand alone (`group::done_by_someone`): the one who did it
  would only tag along or wait. Class quests are each character's own, and a ticked dungeon's
  block still takes its quests for whoever hasn't done them, as the group runs it either way.
  Until 2026-12-18 such a quest counted for the XP of those who took it: a Tauren Druid and an
  Orc Rogue who started apart (to 20, meeting at 10 at Bloodhoof) spent their first half hour
  together on the Mulgore quests the druid had done alone (the player: "I don't like how that
  when the rogue and druid meet up, the rogue is told to do a bunch of quests that the druid
  has already done"). Now they set off on the druid's own quests and to the Barrens, and reach
  20 five minutes sooner (19:05:51, was 19:11:20). The same pair's 1-12 starting apart is 12
  minutes quicker (6:15:51, was 6:28:11); their 6-12 from Razor Hill 14 minutes slower
  (4:35:48, was 4:21:32): the druid no longer does A Solvent Spirit, which the rogue did alone,
  and the greedy choices go another way from there.
- **Errands:** training when someone has ranks due, at a trainer of their class, on the way or
  right here, as for solo, and a trip of its own once someone's training is overdue (two ranks
  due; see [planner.md](planner.md#class-training)). A trainer passed trains everyone of its
  class.
- **Improvement pass:** works on the step list as before. The level rule for a quest's
  objectives uses the level of those it is for; the training and flight paths kept by the
  target are checked for each character; a route that ends short is charged the grinding of
  the one furthest behind.

## Guides

Built in `crates/export` (`Guide::member`, `Guide::for_member`). Alone, guides are what they
were, byte for byte.

- **Who's who:** a character is called by its class, by race and class when another shares
  the class ("Orc Rogue"), or by class and number for copies ("Rogue 2").
- **A guide per character**, from the shared route. A character's own steps read as they always
  have. A step only others do becomes a step to wait at in its guide: `.goto` where the step
  ends and "+Rogue: Train your class spells at Kaplak" in the druid's, a box to tick once the
  rogue is done, so both guides stay in step and the main's guide always says where the group
  goes next. RestedXP counts a step of only `.goto` and `>>` text as done at once (it skipped
  them when already there), so the `+` line is what holds it **(verify in game)**.
  Flights and boats are everyone's, so they are in every guide; a quest only the others have is
  left out of the kills-on-the-way stickies, since this character's log can't track it.
  Levels in the guide (`-- predicted:`, the level checks, the parts' levels) are the
  character's own.
- **The Markdown guide** lists every step once, with who does it in front when not everyone
  does ("Rogue: Turn in **Report to Sen'jin Village**"), and everyone's level at the end. The
  web page's step list reads the same; its "Steps for" shows one character's steps alone, on
  the list and the map, with that character's levels.
- **RestedXP, one guide for the group** (`Guide::group_parts`), when RestedXP can tell each
  character apart by class, or race and class ("Undead Mage"; Skyborne's race name isn't
  known): a step the same in every character's guide is written once (its predicted level the
  main's), and a step that differs once per character, shown only to it (`step << Rogue`, which
  RestedXP leaves out when loading the guide for anyone else): the rogue's training for the
  rogue, its `+Rogue:` wait for the druid. The guide shows for all of them (`<< Horde
  Druid/Horde Rogue`), named with the main first: "Druid & Rogue 14-19 v1", or for a dungeon
  alone "Paladin & Mage: Wailing Caverns v1" (`Guide::title`; the plan above it counts several
  dungeons when listing them is too long: "Paladin & Mage: 6 dungeons"). One string to import in
  every character's game: `wgm plan --restedxp` writes `guide-string.txt` (`-1`, `-2`, ... for
  parts) and the web page one row, "Everyone", in its Guide tab **(verify in game)**.
- **RestedXP, one guide for copies doing everything together** (`Guide::alike_tags`): when
  RestedXP can't tell them apart (two Orc Rogues, five Orc Warlocks) but every step reads the
  same in each one's guide (but the predicted level), the group's one guide fits them all,
  shown for their class (`<< Horde Warlock`) with nothing in it for one alone. Five Orc
  Warlocks to 20 got a guide each, ten strings in two parts (the player: "check why this is
  giving me 10 guides instead of 2 shared"); now two.
- **RestedXP, a guide each**, when two can't be told apart (two Orc Rogues) and some step is
  for one of them alone, and for a split group's parts alone: `Guide.lua` registers every
  character's guide, shown only for its class
  (`<< Horde Rogue`) when no one else in the group has it. Each is named with the character
  first and its own levels: "Rogue & Druid 14-19 v1", " (1/2)" after it for a part; a split
  group's guide alone is "Rogue alone 1-6 v1". RestedXP shows only "14-19 v1 (1/2)"
  (`#displayname`) over the plan ("Rogue & Druid 14-24"). The plan's own name is in the Markdown
  guide and the files. Each character gets its own guide strings: `guide-string-rogue-1.txt`
  and so on, and the web page a row each in its Guide tab ("Copy Rogue 1's guide").

## Starting conditions

- **From the game:** a snapshot per character, from each account's
  `WTF\Account\<account>\SavedVariables\WoWGuideMaker.lua`, given with `wgm replan --snapshot`
  once per character, the main first (`--character` too, in the same order, when a file holds
  several). `sim::group_settings_from` and `Simulator::restore_group` take each character's
  race, class, level, XP, quests, flight points and hearthstone from its own
  snapshot. The group starts at the main's position; the others are assumed to be there, with
  a note when one is over 100 yards away. Notes name the character they are about.
  Hearthstone binds can differ until the plan sets one for everyone. A snapshot's bind is
  where the character stood when setting it; the inn is the innkeeper within 20 yards of
  that (their spot, as the plan's own Set hearth takes it), so two characters bound at one
  inn share it. Taken as recorded, they were a yard apart and the group never hearthed: from
  Undercity a Paladin and Mage bound at Freewind Post were sent by zeppelin and flight (the
  player: "I was told to zep and fly to Freewind Post from Undercity even though I have my HS
  there"). Guides name that innkeeper too.
- **Calibration from every log:** a group's guide writes predictions per character
  (`predictions-druid.ron`, `predictions-rogue.ron`: the steps each takes part in, at its own
  level and XP, `Predictions::for_member`), and `wgm replan` compares each character's event
  log with its own. One player plays them all, so `--use-pace` plans with one pace: every
  character's compared time together. Kill XP is compared per character too: a share by level
  that is off shows as different ratios for the two.
- **Previews:** a plan file can start each character where a solo plan ends (`after`, a plan
  file per character next to it, the main first; `planner::start_state`). The group meets at
  the settings' start, its clock at 0; cooldowns and quest timers carry over. Then the whole
  run, starting zones and group, can be planned before playing:
  `plans/tauren-druid-orc-rogue-6-12.ron` starts after `tauren-druid-1-6.ron` and
  `orc-rogue-1-6.ron`, meeting at Razor Hill's inn. `wgm plan --out` refuses such a plan, as
  `wgm simulate` replays routes from a fresh start.
- **Web app:** a card per character, the main first, up to five: race (the main's faction
  only), class, an optional pasted string (a newer copy pasted over it takes its place, in
  the same card; one that doesn't read leaves it), remove, and Add a character. Pasted
  characters start as they are, new ones at level 1, all where the main is
  (`sim::group_settings_from` and `restore_group` take an optional snapshot per character).
  The guide is named for everyone ("Tauren Hunter and Tauren Warrior 1-20"), with one copy
  button for the group's guide, or one per character when RestedXP can't tell them apart
  and some step is for one alone (see Guides).

## Hard cases, for later

- **Route quality for mixed pairs.** The 6-12 pair takes 4:58:56 (the baseline, without
  navigation graphs), training at 6, 8, 10 and 10 between them. Each trains at its own class's
  trainers, now with trips when overdue (planner.md, class training). The route goes back and
  forth between Durotar and Mulgore, and visits Zephras Isle for its quests. Before training trips it took 4:39, but the druid never trained, and nothing counted
  what that costs. Some of the rest is real (the druid hasn't done the Valley of Trials chain,
  they share no flight point, their hearthstones differ until they bind), some is the greedy
  planner taking another road.
- **The druid's own flight from Moonglade** to Thunder Bluff isn't in the data: going back
  any other way than the hearthstone is a 20-minute walk, so Moonglade waits for a hearth.
- **Solo legs other than before a hearth and the run to meet:** a druid going to Moonglade and
  back while the others go on, say.
- **A quest worth little to one character,** gray to the higher one, say, with drops that
  double the kills. That character should leave it out, so steps need a way to name characters,
  tried by the improvement pass.
- **Quest sharing.** A character too low to accept at the giver could get the quest shared
  later, instead of a trip back. QuestieDB may not say which quests can be shared.
- **Escorts:** assumed to give credit to everyone in the group **(verify)**.

## Going alone before a hearth

How a player gets a druid to Moonglade: "Moonglade portal when I'm already about to hearth".
The druid teleports there, does what's there (its trainer, Loganaar; the bear form chain), and
hearths home; the others hearth and wait at the inn. The way back is the hearth the group takes
anyway.

- **Steps alone** (`Step::Alone(character, step)`): one character does a step by itself, from
  wherever it is, with its own way of getting there (its teleports, its flight points), while
  the others wait. It stays away (`State::away`) until everyone hearths, or until a step of its
  own ends within 5 yards of where they wait (`sim::REJOIN_YARDS`: a `GoTo` there, the way
  back of an [errand alone](#errands-alone)); meanwhile nothing else goes on. Alone, a step
  alone is just the step.
- **Errands before hearthing** (`Planner::detour_before_hearth`): when the group is about to
  hearth, for each character's own teleport (`Simulator::own_teleports`), the planner gathers
  what it has to do within 500 yards of where it lands, the quickest next each time, at most 8:
  training due at its class's trainer, its quests to hand in there or whose objectives are all
  there, and quests to take there that go on from one just handed in or are done there. It
  goes when that trains, does a pinned quest (a class quest), or its XP beats the threshold.
  While a dungeon block is on, only the block's quests: dungeons alone have no others (the mage
  went off to Orgrimmar for Meal Appeal in the middle of Blackfathom Deeps). Accepts are
  within its level window, and in a group only what is its own: no trainer another uses, no
  quest another has in its log or could take too. Done alone, those leave the others a trip of
  their own later: the paladin flew to Undercity for Battle of Hillsbrad after the mage had
  handed in its own there by teleport.
- **Hearthing for them:** with such errands waiting, the group also hearths when that costs
  the next step at most a minute (`DETOUR_HEARTH_SECONDS`), not only when it saves three.
- **Alone too:** a solo druid stops in Moonglade before hearthing, and a mage in a city.
- **Guides:** "Druid, alone: Turn in **Moonglade**" in the Markdown guide; the druid's
  RestedXP guide has the steps as usual, with "Cast Teleport: Moonglade"; the others' guides
  leave them out and go on with the hearth.
- **Effect:** the Tauren Druid and Orc Rogue 6-16 trains the druid at Loganaar at 10, 12 and
  14, does the bear form chain at 11 (teleport, hand in Moonglade, the Great Bear Spirit, then
  hearth, Back to Thunder Bluff), in 11:02 against 10:56 before. A solo Tauren Druid 1-14 does
  the chain at 11 and takes 5:33 against 5:39.

## Errands alone

The player, of a Paladin & Mage pair at Splintertree Post flying to Orgrimmar and back for the
mage's Waters of Xavian: "Mage is told to fly on a mage-only side-step even though they have
teleport". A step only one character takes part in moved everyone, so its way there was the
group's: flights all of them know, no teleport only one has.

- **When** (`Planner::errand_alone`): before an accept, turn-in or training in a group, with
  nobody away and no timed quest running. Taken together, only one character takes part and the
  way there is at least a minute. Then its way alone (`Step::Alone`: its teleports, its flight
  points) there and back to where the others wait is timed against everyone going and coming
  back; alone wins when it saves at least `ALONE_MIN_SAVING_SECONDS` (60): the others wait idle
  and the player switches over. Coming back is assumed: the trip is for one character, and the
  others' work is where they are.
- **What it does there:** its other errands there, as before a hearth (see above: its own
  only, within its level window), then a `GoTo` back to where the others wait, which ends its
  time away. Accepting a timed quest stays with the group, which rushes it.
- **Moves:** the improvement pass may move the group's hearth in before the way back; then the
  one away hearths back with the others, and the way back, left with nothing to do, is dropped
  (`improve::drop_idle_steps`).
- **Where the group goes next** (`fold_errands_alone`, once the route is done): coming back is
  assumed, so an errand alone can be where the group's next work is. The player, of an Undead
  Paladin and Mage: the mage teleported to Undercity to hand in Test of Lore, then hearthed to
  Grom'gol with the paladin, and both rode the zeppelin back to Undercity for Into The Scarlet
  Monastery: "The mage is told to hearth to Grom'gol, to get back to UC, after handing in a
  quest that is in UC". (Before the improvement pass, the mage rode back to Grom'gol by
  itself.) For each run of one character's steps alone, its hand-ins, pick-ups, training and
  flight paths within `DETOUR_YARDS` (500) of where the group's next work begins, past its
  trips and hearths, are done with the group right before that work. The way back goes when
  nothing else was done away. Kept when the route still replays, ends no later, and reaches
  the target if it did. That pair's guide: the mage takes Test of Lore at Sun Rock Retreat
  alone, everyone hearths, and it hands it in at Undercity with the paladin.
- **At the target:** a route never ends with someone away. The improvement pass judges a
  move by when the target is reached, and that now counts once everyone is together again: a
  candidate that reaches it on an errand alone waits for the way back, and one that ends with
  someone away is refused (`improve::finish`). The cut after the target keeps the way back too
  (`improve::cut_after_target`). Before (2026-12-06), a move took a Night Elf Druid's two
  hand-ins in Darnassus, alone, to the end of the 40-50 segment, past its way back, which was
  then dropped as idle; the segment ended at 50 with the druid away, and the 50-60 segment
  could plan nothing (while someone is away only their own steps or a hearth run), so the plan
  ended at 50, ten levels short, with no word why. A plan short of its target now says so on
  the page ([planner.md](planner.md#long-routes-segments)).
- **Guides:** "Mage, alone: Go back to the Paladin" in the Markdown guide, with its travel;
  the mage's RestedXP guide has the steps, "Cast Teleport: Orgrimmar" and the flight back; the
  others' have a box to tick at their spot, "+Mage: Go back to the Paladin", so they wait for
  it. Its time alone isn't time together (`#wgmstep`).
- **Effect:** the Undead Paladin and Mage from Splintertree Post at 28: the mage teleports to
  Undercity and Orgrimmar for Speak with Deino and Waters of Xavian, and to Orgrimmar again to
  hand in Waters of Xavian and take Laughing Sisters, flying back each time; before, the pair
  took the airships to Undercity and the zeppelin to Orgrimmar, and later flew from
  Splintertree Post to Orgrimmar and back for the hand-in. To 31 for both in 7:09:18,
  against 7:29:48 with the paladin still 30. Replanned from their snapshots to 36: 17:41:42,
  against 17:50:03.

## Starting apart

Each character starts in its own race's starting area and levels alone, then the others run to
one of them and they go on together. Where and when they meet is the planner's choice
(`planner::journey::plan_journey`), from a plan file with `split` instead of `after`:
`plans/tauren-druid-orc-rogue-1-12.ron` starts the druid at Camp Narache and the rogue in the
Valley of Trials.
A journey can be replayed from its routes, each alone and together, with the meetings as they
were tried (`planner::journey::replay_journey`): the web app's shared guides do, nothing
planned.

- **Meetings tried:** at each of `split.levels` (default 1, 2, 4, 6, 8, 10, below the target),
  with each character as the host. Everyone's route alone is planned once, up to the highest
  of those levels, and cut where each reaches the level (with the training right there). The
  host stays where it is then; the others run there (`Step::GoTo`, by their own flight points
  and teleports). The group is planned from there quickly (greedy, no improvement pass) to
  compare, and the chosen meeting in full.
- **Time apart adds up:** one player plays them all, so a meeting costs everyone's time alone,
  one after the other, plus the runs, plus the time together. Meeting early saves the second
  character's time alone; meeting late keeps the runs safe.
- **Danger** **(verify)**: mobs 5 or more levels above a runner (red to it), within 20 yards of
  its way, not friendly to the faction, with no services and giving or taking no quests. A
  way past 10 or more such spawns is too dangerous (`DANGER_SPAWNS`): a few strays can be steered
  around, a road lined with them can't. The planner takes the quickest safe meeting, or the
  least dangerous when none is safe. Spawns have no height, so mobs in a cave under the way
  count: Wailing Caverns' outer cave lies under the Lushwater Oasis. The simulator doesn't
  fight such mobs on the way (`sim::simulator::DANGER_LEVELS`, the same levels), so a runner
  gains no XP from them.
- **Guides:** the Markdown guide has a "Where to meet" table (every meeting tried, its times and
  the mobs that make it dangerous), then each character alone ("Druid alone, from Mulgore
  44.5, 77.6", its last step "Run to meet the **Rogue**"), then the group ("Together, from
  Durotar 39.7, 29.2"). Each character's RestedXP guide is its part alone ("Druid alone 1-10
  v1", shown for its class, or its race and class when another shares the class, ending
  ">>Meet the Rogue here") going on (`#next`) to the group's one guide together, the same for
  everyone ("Druid & Rogue 10-12 v1", shown for both, a step that differs once per character
  as for a group that starts together; `export::Journey::all_parts`, `Together::Shared`). The
  player: "Note the need of merging guides for split starters". So each character imports its
  guide alone, `guide-string-druid-alone.txt` (`-alone-1`, `-alone-2`, ... in parts), and
  everyone the same `guide-string-together.txt` (`-together-1`, ...): five characters 1-60
  import 18 strings, not 70. When RestedXP can't tell two apart (copies started apart by a plan
  file), each goes on with its own guide together (`Together::Each`), its strings
  `guide-string-warrior-1-1.txt` and on, alone then together **(verify the `#next` from each
  guide alone to the shared one in game)**. Predictions are written for both:
  `predictions-druid-alone.ron` and `predictions-druid.ron`. `wgm plan --out` and `--compare`
  refuse a split plan, which has more than one route.
- **Web app:** new characters from different starting areas always start apart, each from
  its race's start (it was a choice, "Start in their own zones"; the player: "I don't think you
  can do the first quests for another race, so remove the option with on as the default. If
  someone wants to do it manually they can paste their characters when they're there").
  Pasted characters start where they are, together. The Guide tab says where they meet
  (the level, the host and the place, and how long each takes alone and together; the
  meetings tried stay in the Markdown guide), and its grid has a row per character, its guides
  alone in columns headed "Alone" ("Copy Druid's guide alone, levels 1–10"), then the guide
  together as one cell across every row ("Copy the guide together, levels 10–12"); a host with
  no steps alone has only that. Steps & map has one list numbered on from section to section
  (each character alone, then together) and one map of it all. The progress bar counts the
  meetings tried.
- **Effect:** the Tauren Druid and Orc Rogue 1-12 take 8:05:41 in all on the dataset without
  navigation graphs (the baseline), meeting at level 10 in Durotar, the druid running to the
  rogue. Over the graphs (2026-11-29) they meet at level 8 in Thunder Bluff instead, the rogue
  running there, 7:29:41 in all: the druid's run to Durotar had been a straight line over the
  mountains, timed far too short, until routes searched the graph as far as it takes. Planned
  in 3¾ minutes over the graphs. When first built, meeting at once (the druid running to the
  Valley of Trials at level 1) went past 48 red mobs in the Barrens.

## Build order

Each step ends with the tests, the baseline and the browser tests green.

1. ✅ **Groups of one.** Settings and state are split. Solo routes, plans, guides, snapshots
   and the web app go through a group of one, and solo plans come out exactly as before (the
   1-10 baseline plans and the 1-60 Night Elf Hunter, step for step). The web app's group size
   makes copies of the character.
   - Already in place for different characters: steps apply to whoever they can (accepts,
     training by class, flight paths, binds), damage adds up, kill XP is shared
     by level, flights use the flight points everyone knows, riding waits for everyone, and
     Plainsrunning only counts for a group of Tauren.
   - The planner and the guides look at the main character, and a snapshot fills in only the
     main.
2. ✅ **Different characters in the simulator.** Drops and object uses by need, each
   character's own talking, casting, buying and training one after the other
   (`TimeModel::switch_seconds`), and step reports per character (`StepReport::members`: who
   took part, XP gained, level). Tests on the fixture's class quests (Warrior, Mage) and race
   quest (Night Elf), with characters at different levels; solo plans are unchanged.
3. ✅ **Planning for a group.** The goal, what XP is worth, errands per class (see
   [Planner](#planner)), plan files that start `after` solo plans, and the Tauren Druid and Orc
   Rogue 6-12 plan in the baseline. Fixture tests plan a Warrior and Mage pair to the target and
   start a pair after two solo plans. Solo plans are unchanged.
4. ✅ **Guides per character.** Labels in the Markdown guide and the web page, a RestedXP
   guide per character with waypoints for the others' steps, guide strings per character
   (files from `wgm plan`, copy buttons on the page). Solo guides are unchanged.
5. ✅ **Snapshots per character.** `wgm replan` with a snapshot per character, predictions and
   the pace and kill XP comparison per character, one pace for the player. Tests restore a
   Warrior and Mage pair from two snapshots and check the predictions are each one's own; a
   solo re-plan reads as before.
6. ✅ **Web app.** The list of characters under Group (replacing group size), a guide and
   guide strings per character. The browser test adds a character (the main's faction only),
   checks a string each for two of a kind and for a Hunter and Warrior, and removes it.
7. ✅ **Going alone before a hearth**, training trips and class travel spells (see above and
   [planner.md](planner.md)).
8. ✅ **Starting apart.** `split` plan files, meetings tried by level and host with the danger
   rule, guides alone then together, `wgm plan` and the web page (new characters from
   different starts).
   The Tauren Druid and Orc Rogue 1-12 is in the baseline. Fixture tests plan a Warrior at the
   abbey and a Mage in Brookmere.
9. **Later:** other solo legs, leaving a character out of a quest, quest sharing.
