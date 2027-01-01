# How the planner works

What the planner does when you press Plan, in plain words, for someone who knows the game well
but not optimization. Numbers are the code's defaults unless the text says they are
illustrative. Words in `code font` are setting names ([The knobs](#the-knobs)) or commands: you
can skip them. Quotes from "the player" are the play-testing requests that set a rule. The links
lead to developer-level detail, mostly in [planner.md](planner.md), and are optional.

## The short version

The planner writes a guide the way a guide writer would: one step at a time, always asking
"what is worth doing from here?". It picks up the quests next to you, does the ones whose camps
are close, hands in what is done and takes the next quest a short walk away. When nothing is
left nearby, it finishes the zone it is in, then goes to the zone with the most worth doing.

To decide what is worth doing, it plays each option out on paper with the **simulator**, which
gives a time and an XP gain, and compares the XP per second with what killing same-level mobs
would give. A quest has to give at least 60% of that.

Once a first route exists, a polishing pass tries moving steps to other places and keeps every
move that gets you to the target level sooner, counting each trip back to a camp you already
worked as 2 minutes longer. Long routes are planned ten levels at a time.
The result is a good route built from sensible rules, not a proven best one.

A second way, in plan files for now, goes [zone by zone](#zone-by-zone-the-zone-sweep): every
quest in a zone, at most two visits to a zone where possible, then the quests worth least cut.

```mermaid
flowchart LR
    you(["Your character<br/>and settings"]) --> build["Build 10 levels:<br/>rounds of pick up, work,<br/>hand in, move on"]
    build --> polish["Polish them:<br/>move steps, keep<br/>what is quicker"]
    polish --> more{"Target level<br/>reached?"}
    more -- "no: the next 10" --> build
    more -- yes --> whole["Whole route:<br/>long moves, hand in<br/>and pick up when passing"]
    whole --> guide(["Your guide"])
```

## What the planner is trying to do

The goal: take the character, or the group, from where it is now to the target level in the
least play time ([problem.md](problem.md)). It can accept quests, work on them, hand them in,
travel, train, use the hearthstone, run the dungeons you ticked and, as a last resort, grind.

### Why it can't just try every route

A computer is fast, so why not try every order and keep the best? Because the number of orders
explodes:

- 3 quests can be done in 6 orders (3 × 2 × 1).
- 10 quests, one after the other, in 3,628,800 orders (10 × 9 × 8 × ... × 1).
- But a guide takes several quests, works them together and hands them in later. Count accept,
  objectives and hand-in as three steps, each quest's in that order, and 10 quests can be laid
  out in about 4.4 × 10²⁴ ways. Checking a million a second would take 140 billion years.

A real route is far bigger: the Night Elf Hunter's 1-60 has 2,490 steps and 925 quests
([reference runs](planner.md#reference-runs)), chosen from thousands.

So the planner doesn't search every route. It follows rules of thumb that build a good route
quickly (a **heuristic**) and checks each choice with the simulator. A 1-60 plans in a few
minutes, in two parts:

1. **Build a first route** step by step. This is **greedy** planning: always take the step that
   looks best right now, and never go back on a choice.
2. **Polish it** with the improvement pass: try moving steps around, and taking a visit's
   quests out and putting them back elsewhere; keep what helps.

Since 2026-12-16 the route is built [zone by zone](#zone-by-zone-the-zone-sweep): the same
steps and rounds, but every quest is worth doing, the route finishes one zone before it goes
to the next, and the least efficient quests are cut afterwards. The sections up to that one
describe the rounds and how the route was built before (still there in plan files, as
`strategy: Greedy`, for comparing).

## The two tools behind every decision

### The simulator: a stopwatch and an XP counter

The simulator ([simulation.md](simulation.md)) plays a route on paper. Give it a list of steps
("accept The Battleboars", "complete it", "turn it in", "hearth") and it works out how long each
takes, how much XP each character gets and where the group ends up. Every time in your guide
comes from it.

It never rolls dice. Everything uncertain is replaced by its average (its **expected value**): a
25% drop simply "costs" 4 kills per item. So the same route always gives the same answer.

- **Travel** comes from the travel network ([below](#travel-how-a-trip-is-timed)).
- **Talking:** 4 s to accept, 4 s to hand in.
- **Fighting:** a normal mob of your level takes 14 s, plus 35% for eating and drinking: 18.9 s.
  Each level the mob is above you adds 15%, each level below takes off 8%. Elites take three
  times as long; each spell rank you haven't trained, 5% more. Every class is the same for now,
  gear doesn't count, and two characters together kill about 1.7 times as fast.
- **Camps:** the walk between mobs, and waits for respawns when a camp runs out. A quest
  that kills four mobs of a camp leaves the rest standing for the next quest there, and a camp
  emptied a moment ago fills up again within one respawn time (5 minutes when the data has
  none): waiting there takes that time shared by all its mobs, not by one.
- **Named mobs:** one of them is alive at a time, seen at any of the places the data has it
  at, so it is looked for round them: the nearest first, then the nearest not seen yet, and
  found at any as likely. The guide walks those places in a loop. Ghostmaw is seen at 169
  places along the Riverglades' river (the player: "Ghostmaw spawns anywhere along the
  river"), looked for at 35 spots 80 yards apart, where the 40 yards you look round each
  meet. A mob is a named one when it has at most four places, or a quest or its item is named
  after it ("WANTED: Ghostmaw", "Ghostmaw's Fang"). Its quest item drops every time when the
  data has no drop chance for it.
- **Fights on the way:** you go round mobs that attack on sight (the player: "I avoid most
  mobs, unless they are part of a quest"), except where you can't. That is where the ground
  leaves no room to pass them (a canyon, a bridge, a mine's tunnels, a doorway), and right
  by where a run starts or ends (the NPC, object or camp you go to). There, those within 15
  yards of your path are fought, whether a quest wants them or not, until you ride. Not
  mobs 3 or more levels below you, nor 5 or more above (you couldn't fight through those),
  elites, or named mobs (their own step says to kill them). Each stays dead until it
  respawns. Where there's no room comes from the game's terrain: a mob's 15 yards, with
  those of the mobs next to it, cut the ground round it in two. The player, of Thunder
  Ridge: "You can jump down to Frizzle, but you have to fight 10-15 lizards on the way
  out": 7 of its 11 Thunder Lizards stand where there's no way round. In Elwynn Forest it is
  mostly the kobolds in the mines.
  Until 2026-12-15 every such mob near your path was fought. A Paladin and Mage's guide
  from 39 to 40 then counted 328 of them, 44% of its XP; the pair made only 61% of the
  kill XP it predicted and were still 39 at its end. Planned again with this rule it
  fights 75 (10% of its XP), and they made 89% of its kill XP. Over the real terrain the
  Human Warrior 1-10 fights 126 mobs (a fifth of its time, 28% of its XP) and reaches 10
  with 30 quests. Without the terrain (a dataset with no navigation graphs) only the mobs
  at a run's ends are fought.
- **Drops:** a mob counts as dropping a quest item only if it drops it at least a tenth as
  often as the best dropper. Boars that drop Fizzle's Claw once in 40,000 kills don't
  count; Fizzle, 88 times in 100, does.
- **XP:** Classic's tables. Quest XP is Forever's: full until you are 6 levels above the quest,
  half from 8 on. Rested XP doubles kill XP until it runs out.

These numbers are the **time model**. All but the flight speed are estimates still to be
checked in game ([time model](simulation.md#time-model-simtimemodel)).

To weigh an option, the planner has the simulator play just that option from where the route
stands: a **trial**, a dry run that changes nothing in the route. A kill counts for every quest
in your log that wants it. But kills made on the way for *another* quest are left out: if the
run to The Battleboars' camp passes plainstriders another quest needs, the route kills them, but
The Battleboars' trial doesn't count their time or XP.

**Example: The Battleboars at Camp Narache.** It asks for 8 Battleboar Snouts and 8 Battleboar
Flanks, each dropping about half the time. So 8 snouts take about 16 kills, and those same kills
bring about 8 flanks: the second objective comes free. At about 24.5 s a kill (illustrative:
boars 30 yards apart, no respawn waits), that is about 6½ minutes, for roughly 940 XP from the
kills and 445 XP at the hand-in: 3.5 XP/s. At level 4 a quest needs 1.59 (next section): easily
worth it.

### The yardstick: XP per second, against grinding

Every option is judged by its **efficiency**: the XP it gives, kills and hand-in together,
divided by the seconds it takes, the trip there included. To tell whether that is good, the
planner compares it with grinding: killing normal mobs of your level one after another, 30
yards apart.

- **Grind rate** at level L: 5 × L + 45 XP per kill, over 18.9 s of fighting plus 5.6 s of
  walking (30 yards × 1.3, since real paths wind, ÷ 7 yards a second): 24.47 s a kill.
- **Threshold**: 0.6 × the grind rate (`min_efficiency`). A quest is worth doing when it gives
  at least 60% of what grinding would.
- **Carry bar**: 0.3 × the grind rate (`carry_efficiency`), for quests that cost almost nothing
  to pick up ([below](#what-counts-as-worth-doing)).

From the default time model, solo:

| Level | Grind rate | Threshold (60%) | Carry bar (30%) |
|---|---|---|---|
| 4 | 2.66 XP/s | 1.59 XP/s (about 96 XP a minute) | 0.80 XP/s |
| 10 | 3.88 XP/s | 2.33 XP/s (about 140 XP a minute) | 1.16 XP/s |
| 20 | 5.93 XP/s | 3.56 XP/s (about 213 XP a minute) | 1.78 XP/s |
| 30 | 7.97 XP/s | 4.78 XP/s (about 287 XP a minute) | 2.39 XP/s |

Since kill XP counts, a quest with its mobs close by nearly always passes. The ones that fail
are mostly deliveries, breadcrumbs and far-off quests, where the walking earns nothing.

**A worked example** (the quest is illustrative). At level 10 a quest gives 900 XP, kills and
hand-in together. Walking to the giver, doing the objectives and walking to the ender takes 6
minutes from where you stand.

- 900 XP ÷ 360 s = 2.5 XP/s, above 2.33: worth doing.
- From 4 minutes' walk farther away: 900 ÷ 600 = 1.5 XP/s. Not worth a trip on its own.
- One level above you: by default not offered until you reach its level
  ([level window](#the-level-window)). Once the window allows it, it counts ×0.8: 2.0 XP/s,
  below 2.33.

So **the score depends on where you stand.** The same quest can fail from across the zone and
pass once the route is close. That is often why a guide takes a quest later than you'd expect.

**Why not just grind?** The grind rate is a best case: mobs always up, 30 yards apart, nobody
else in the camp. And there aren't enough quests to be picky: to reach 60 a route needs nearly
every quest in its level window (850 to 900), and settings that made far-off quests look worse
left routes out of quests around 30. So the bar only leaves out poor quests, and grinding stays
the [last resort](#grinding-the-last-resort). A lower bar, 45%, made no gain; no higher one is
on record ([travel costs](planner.md#travel-costs)).

## Building the first route

Picture a guide writer at a desk with the map. At a quest hub they take the quests there, do the
close ones, hand them in, pick up the follow-ups, take the next quest a short walk off, and only
then look further. The planner does the same, in **rounds**:

```mermaid
flowchart TD
    top(["Start of a round"]) --> target{"Target level<br/>reached?"}
    target -- yes --> stop(["Stop"])
    target -- no --> here["1. Pick up quests right here"]
    here --> work["2. Work quests whose camps are near.<br/>After each: 1 and 3 again"]
    work --> turnin["3. Hand in finished quests nearby,<br/>then 1 again"]
    turnin --> walk["4. Pick up one quest a short walk away"]
    walk --> any{"Did any of 1-4<br/>do something?"}
    any -- yes --> top
    any -- no --> errands{"Errand to run?<br/>flight path within 60 s,<br/>or training overdue"}
    errands -- yes --> top
    errands -- no --> moveon["Move on<br/>(next sections)"]
    moveon --> top
```

| Step | Reach | Roughly, running |
|---|---|---|
| 1. Right here (`here_seconds`) | 20 s, the 4 s accept included | 110 yards: inside the camp |
| 2. Work nearby (`work_travel_seconds`) | 120 s of travel | 840 yards |
| 3. Hand in nearby (`turn_in_seconds`) | 150 s, the 4 s hand-in included | 1,000 yards |
| 4. A short walk away (`pickup_seconds`) | 90 s, the 4 s accept included | 600 yards |

Yards of path at 7 a second; Camp Narache to Bloodhoof Village is about 2½ minutes' run.
Mounted, the same seconds reach farther.

- **Right here** takes every quest worth doing, nearest first, until 35 quests the guide took
  are unfinished (`max_unfinished`, for the whole group together). Finished ones don't count,
  nor do the quests you had when you copied your character, and nobody's log goes past
  Forever's 40.
- **Work nearby** picks the quest whose objectives need the least travel. Only the travel
  counts, so a long kill quest next to camp is done now, not left for a return trip. Camps
  hold quest starters, like a dropped map, hence step 1 again.
- **Before the killing starts**, here or anywhere else, it first takes the quests that want the
  same mobs: Pirate Hats Ahoy! before the pirates of Southsea Shakedown, so one visit to their
  camp does for both. The giver has to be a short walk away, or the way round by them shorter
  than the fighting it saves. It used to go and kill first, as the giver was 26 s away and
  "right here" is 20.
- **Hand in nearby**, then right here again: a hand-in often opens a follow-up. With
  `sweep.hold_hand_ins` on (off for now), a quest finished out where the work is waits in the
  log while the next work is nearer than its giver, and is handed in when the route comes
  back by, as RestedXP's guides do; a quest with a follow-up is handed in at once. Before
  the +2 cap it made the Orc Rogue 1-60 3.1% faster; with the cap, the Orc Rogue and Human
  Warrior 1-60s are as fast with it as without (0.2% either way).
- **A short walk away** takes only *one* quest per round, so the next round works it before the
  route walks off for another.
- **Errands**, only when 1 to 4 did nothing: a flight master you haven't discovered within 60 s
  (`flight_detour_seconds`), or the nearest trainer, however far, once anyone has 2 new spell
  ranks waiting (`train_trip_ranks`). The trainers in the starting areas teach only up to level
  6, so past that it's one in a town or a capital (an Orc Hunter at 16 trains in Razor Hill
  or Orgrimmar, not back with Jen'shan in the Valley of Trials). Or an auctioneer within 90 s
  (`auction_detour_seconds`), when a quest in your log needs something
  [bought there](#what-you-buy-at-the-auction-house).

**Around every step.** Before each trip, the planner stops at what is within 40 yards of the
path: a class trainer (when anyone has new ranks waiting), a flight master you haven't
discovered, an innkeeper at a hub, an auctioneer (when a quest needs something bought), a quest
giver whose quest is worth it ([on the way](#what-counts-as-worth-doing)). After each step, it
trains, learns a flight path or buys when that NPC is within 20 s.

**Hubs.** A **hub** is an inn where at least 2 unfinished quests in your log end, within 150
yards (`bind_hub_quests`): a place the route will come back to. It binds there when the
innkeeper is within 20 s or on the way, it isn't bound within 300 yards already, and more of
the log's quests end there than where it is bound now. Once the route is done, a bind it never
hearths back to is dropped. The player: "Hearthstone should only be set if we plan to use it to
that place in the future".

**Why this order.** Before local work came first, a giver a short walk away pulled the route off
too soon: down to Bloodhoof Village's quests before killing Chief Sharptusk, up by the camp.

## What counts as worth doing

A quest is taken if any one of these passes:

| Way | The bar | Example |
|---|---|---|
| On its own | The whole quest from here (walk, accept, work, walk, hand in) beats the threshold | Most quests |
| Right here, carried | Giver within 20 s, whole quest beats the carry bar (30%) | Rites of the Earthmother |
| As a detour | What it adds to the quests already in the log beats the threshold | Attack on Camp Narache |
| On the way | Giver within 40 yards of the path: whole quest beats the carry bar, or the detour beats the threshold | A Task Unfinished |

A **carried** quest is taken now and done when the route passes its objectives or ender anyway.

**As a detour**, a quest costs what it adds to the route you are on. It needs another quest in
the log; timed quests never count this way. Made-up numbers at level 10 (threshold 2.33): 500
XP, the giver 30 s off your route, 90 s of objectives, and the ender 10 s from where another
quest in your log is handed in.

- To the giver and back, with the accept: 2 × (30 + 4) = 68 s.
- The objectives in full: 90 s.
- The hand-in as a detour from that other ender, there and back: 2 × 10 + 4 = 24 s (or the
  real trip from the objectives, if shorter).
- 500 XP ÷ 182 s = 2.7 XP/s: worth it. On its own, with a 2-minute walk to hand it in, it would
  be 500 ÷ (34 + 90 + 124) = 2.0 XP/s, and not.

**On the way**, the detour is there and back on foot: for a giver 40 yards off
(`on_the_way_yards`), 2 × 40 × 1.3 ÷ 7 = 14.9 s. Runs before and after a flight or boat count
too.

**A trip to hand in** counts the other finished quests within 150 s of its ender too: four
quests waiting in Thunder Bluff are worth the flight together, though none is alone.

### A walk-through at Camp Narache

A Tauren around level 4 (threshold 1.59, carry bar 0.80), each step labelled with the rule
that fires. Quests and places are real; the XP per second figures are illustrative, so a real
guide's order can differ.

- **Right here.** The quests in camp worth doing are taken, The Battleboars among them. Rites of
  the Earthmother, a breadcrumb from Chief Hawkwind to Baine Bloodhoof, is mostly a walk: say
  1.2 XP/s, under the threshold but over the carry bar. So it is carried until the route goes
  to Bloodhoof Village anyway.
- **Work nearby.** The Battleboars' boars are next to camp, so the quest is done now.
- **Right here again, as a detour.** In a quilboar camp a map drops that starts Attack on Camp
  Narache. It is handed in next to Break Sharptusk!, which the route hands in anyway, so it
  costs a few seconds as a detour.
- **Hand in nearby.** Back in camp, finished quests are handed in and follow-ups picked up.
- **Move on.** Only when nothing around camp is left does the route leave Red Cloud Mesa, down
  its one ramp.
- **On the way.** At the foot of the ramp the path passes Antur Fallow: A Task Unfinished is
  worth its detour of at most 14.9 s.

### The level window

A quest's **difficulty** is its own level, or that of the mobs you fight for it if higher (the
player: "The level of the quest isn't what is important. It is the mobs you will fight in that
area"):

- The mobs its objectives are done on, by their top level: The Zhevra's Zhevra Runners are 13
  to 14, so 14. For an item, the easiest mobs that drop it about as often as the best.
- Objects to loot or use, a spot to explore, someone to talk to: the mobs that attack on sight
  within 20 yards of each (about how far a mob of your level notices you from). Of all the
  objects, the middle one counts, as you pick which to go to; when most stand clear, there's
  no fight. Elites don't count: the route goes round them.
- Mobs below the quest's level don't make it easier: the data has many of Forever's own
  mobs at level 1 that aren't (Sickening Lights, level 40, would count as level 1).

- **The window:** by default, quests at or below your level (`max_levels_above`, 0; the web
  page's "Highest quest level"). The planner can't see danger (in its model a higher mob only
  takes longer), so it keeps to your level unless you raise that setting.
- **Stretching:** when nothing is worth a trip anywhere, the window widens a level at a time, up
  to 2 above, and narrows again at your next level-up. Starting zones need this: their first
  quests are level 2 to 4.
- **Never more than 2 above**, whatever the window, its stretch, finishing a zone, polishing
  or "Highest quest level" (0 to 2) say: you may carry a quest taken early, but its work waits,
  and a carried quest's mobs more than 2 above you aren't fought on the way either (the
  player: "+4 is a lot even for non-elite mobs. We should prefer -2, neutral 0, hard cap
  +2"). Only a ticked dungeon's block takes its own quests at any level.
- **Left behind:** quests 10 or more levels below you are out: from zones you have left, at
  half XP.
- **Group quests** (elite ones) stay at your level: never from the stretch or from finishing a
  zone, only once the group's lowest character is at the quest's level (or above it by your
  "Highest quest level"). One already in your log, from an older guide, waits there until
  then. The model can't see danger: without this, a pair at 43 were sent to Gorlash, a level
  47 elite giant, for The Captain's Chest. A ticked dungeon's elite quests aren't held.
- **Never offered:** raid quests; dungeon quests unless a ticked dungeon needs them; skipped
  quests; profession quests; elite quests outside a group of 2 or more (`group_quests`); a quest
  that is a step of another, which comes with that one (Witch Doctor Unbagwa's Stranglethorn
  Fever, with Fin Fizracket's); a quest that needs a reputation you don't have, as the route
  never grinds reputation for a quest (Magram Alliance in Desolace wants Friendly with the
  Magram; the player: "This plan wants me to do Magram Alliance, but it requires rep"). The
  planner knows your standing with Timbermaw Hold and Barkskin Burrow (Mount Hyjal's furbolgs),
  who both start out Hostile, and takes every other as Neutral. Their quests that ask for
  Neutral come into a plan once the character you paste in has it.
  One already in your log from an older guide is abandoned at the start, like a skipped one.
  And a quest started by an item any mob may drop at a very low chance (the Pendant of
  Myzrael's Crystal in the Mountains): it can't be farmed, so it is planned only when you
  have one in your bags already.
- **In a group**, a quest is open when anyone can take it within their own window, but not a
  quest someone in the group has handed in already: the others would do it with that one
  tagging along. Characters who start apart meet with different quests done, and a Tauren
  Druid and Orc Rogue meeting at Bloodhoof were sent round the Mulgore quests the druid had
  done alone (the player: "I don't like how that when the rogue and druid meet up, the rogue
  is told to do a bunch of quests that the druid has already done"). Class quests are each
  character's own, and a ticked dungeon's quests are still taken by whoever hasn't done them:
  the group runs the dungeon either way.

**Above your level counts for less, just below for a little more:** ×0.8 per level above
(`above_level_factor`), ×0.64 at two above, so higher quests wait until you have caught up.
Below, half as much a level, up to two: ×1.1 one below, ×1.2 two or more below (the player:
"prefer -2, neutral 0"). The web page's "Prefer quests at your level": None ×1.0 either way,
Mild ×0.8 (default; ×1.1 and ×1.2 below), Strong ×0.6 (×1.2 and ×1.4), Very strong ×0.4
(×1.3 and ×1.6). Above, with the default window it only matters once the window stretches,
when finishing a zone, or when you raise "Highest quest level".

### Class quests, your plan's quests and found quests

**Class quests** (for one class only) always count as worth doing, for the abilities they teach
(`class_quests`): a druid's bear form chain gives only 715 XP for a trip to Moonglade. A class
*breadcrumb* counts that way only once a quest it opens is within the level window. Before this
rule, Journey to the Marsh sent an Undead Paladin and Mage at 31 to Dustwallow Marsh for 285
XP. The player: "is that really worth it? Just to hand in a breadcrumb?". Now it waits until the
route passes by, or until the level 38 to 40 wand quests it leads to are in the window.

**The plan's own quests** are seen through, whatever the trip is worth: a guide never takes a
quest and forgets it. Judging them again by the threshold was faster, but the guides took Break
Sharptusk! and never did it. So a cheap quest carried from right here gets a trip of its own
once nothing better is left, if the route hasn't passed its ender first.

**Quests found in your log** when you start from your character (pasted from the in-game addon;
see [replanning.md](replanning.md)) were never judged, so a trip for one has to beat the
threshold; otherwise they wait until the route passes. Before this rule, an Undead pair at 29
spent an hour on old quests.

A **timed quest** is taken only if accepting, doing and handing it in, with nothing between,
fits its limit. A delivery that spoils counts as one: the Rendered Spores for Apothecary Zamah
last 45 minutes. Some things you **loot** spoil too: the Undamaged Venom Sac is gone after 30
minutes. The guide says so where you loot it, and the plan hands it in before it does anything
that would leave you less than half that time to spare. In a **group**, XP is weighed by what each character still needs: a quest only
one of two characters of the same level takes counts half ([groups.md](groups.md#planner)).

### What you buy at the Auction House

Some quests ask for things you can't count on finding. A mage's Items of Power wants a Jade:
about 200 kinds of mob drop one, once in a hundred kills or less. The planner never farms
those, and never sends you into a dungeon for one because a mob in there may carry it. It buys
them at the Auction House of your faction's cities, and things only a profession makes, like
Frost Oil. Anything you can farm or buy from a vendor, you still do.

Some quests start from an item like that: the OOX distress beacons, which drop all over their
zones, An Old History Book, the Pendant of Myzrael. No guide counts on finding one, and no
dungeon run lists it. If one is in your bags when you copy your character, its quest can be in
the guide.

A visit counts 30 seconds, and 8 more for each kind of item. The planner doesn't know prices,
or whether anyone is selling: if it isn't there or costs too much, skip the quest and plan
again. In a plan file, `auction_house: Never` under `settings:` leaves such quests out, and
`Quicker` also buys what you could farm (meat, cloth) whenever that saves time.

## When nothing is nearby

When a round finds nothing, the planner **moves on**:

```mermaid
flowchart TD
    nothing(["Nothing nearby"]) --> pick{"Pick a target:<br/>best step in the best zone.<br/>Any?"}
    pick -- yes --> left{"Target in another zone,<br/>work left in this one?"}
    left -- yes --> finish["Do the nearest piece of work here<br/>(one step, then a new round)"]
    left -- no --> go["Go to the target.<br/>Its zone becomes the working zone"]
    pick -- no --> widen{"Window less than<br/>2 levels above?"}
    widen -- yes --> wider["Widen it by one level,<br/>new round"]
    widen -- no --> area{"New area:<br/>any quest worth anything?"}
    area -- yes --> goarea["Go to the best one"]
    area -- no --> grind{"A camp to grind at?"}
    grind -- yes --> grindit["Grind to the next level"]
    grind -- no --> stuck(["Stop: nothing to do"])
```

### Finish the zone you're in

The player: "I still feel like we are missing the mark on gathering up quests and doing more in
a zone before moving on to the next". Each of the six 1-60 test routes (106 to 126 hours long)
came back to a zone 108 to 139 times for work it could have done before leaving: 19 to 31
hours of trips. So before moving on to another zone, the planner finishes the one it is working
in (`finish_zone`), one step at a time, nearest first:

- hand in the plan's finished quests that end there;
- do the plan's objectives there, up to one level above the window (`zone_stretch`; never past 2 above): what a
  player does before leaving, rather than come back a level later;
- take the quests there worth doing on their own, up to that level, while the log has room.

The **working zone** is the one the route last moved to on purpose. Errands don't change it: a
Tauren Druid questing in Tirisfal Glades with an Orc Rogue goes home to Mulgore to train, then
back to Tirisfal. A new segment takes the zone of the last one's last quest step.

### Then pick the best zone

Why zones, with the numbers of the planner's own test (illustrative):

- A delivery in one zone: 320 XP over 320 s, 300 s of it the trip. 1.0 XP/s.
- Three quests in another: 320 XP each over 400 s, 250 s of it the trip in. 0.8 XP/s each.

One at a time, the delivery wins. But once there, the three share one trip in: 960 XP ÷ (3 ×
150 s + 250 s) = 1.37 XP/s, more than the delivery's 1.0.

So each zone is judged as a whole (`batch_zones`). Every quest on offer, and every trip for a
quest in the log, belongs to the zone where its first step ends: the giver of a new quest, the
objectives of one in the log, the ender of one to hand in. A zone's score is the XP of
everything worth doing there over the time to do it all **plus one trip in**, the shortest. A
quest counts when its own work, without the trip in, beats the threshold (each of the three:
320 ÷ 150 = 2.1, against a threshold of 1.0); the plan's own quests always count. A zone whose
whole beats the threshold, or holds one of the plan's own quests, competes at that score; from
the other zones, each step worth the trip alone competes at its own. The best wins, the route
goes to the winning zone's step with the most XP per second, and finishing the zone does the
rest.

Before this rule, a Human Warrior's route flew from Ashenvale to Stormwind for one quest, then
to Stonetalon for its item, and hearthed back to hand it in. Finishing zones and moving on by
zones cut the six test routes' returns for work left behind from 745 to 641, and their time by
2.3% ([measurements](planner.md#finishing-a-zone-then-the-best-zone)).

### Widen the window, then a new area

A zone's flight point isn't known before your first visit, so the first run into a new zone is
long, and no single quest there is worth it on its own; the quests after it are close. So when
no zone is worth a trip, the planner first widens the window by a level and looks again, up to
4 above. If even that finds nothing, it makes a **new-area move**: back to the normal window,
and the quest with the most XP per second anywhere, however low, its trip counted. That is how
a Tauren leaves The Barrens for Stonetalon and Ashenvale on the way to 20.

### Grinding, the last resort

The player: "Keep the cutoff and lets plan to use grinding as a fallback if we can't find any
suitable quests". Only when nothing anywhere is left does the route grind, up to the next level,
which opens quests: at the camp of normal mobs (one level above gray to one above you) with the
most XP per second, the trip counted ([grinding](planner.md#grinding-as-the-fallback)). Those
are mobs that attack you, and neutral beasts quests send you to kill, like boars and kodos,
which don't attack first. Critters give no XP and are never ground. Every camp of your level on
the continent is weighed, not only the nearest few: a camp 2,400 yards off can take hours
less to level at. The Orc Rogue 1-60 stopped at 31 before grinding came in (2026-12-03); of
the six 1-60 characters, on 2026-12-20 only the Undead Mage grinds, 8:40 in all. Grinding
usually means quests are missing from the data. With nowhere to grind, the plan stops short,
and the web page says "The plan stops at level N, short of T".

## Zone by zone: the zone sweep

How the route is built since 2026-12-16 (`strategy: ZoneSweep`, the default; the web page has
no setting for it). A plan file with `strategy: Greedy` builds it the way above, as before. The
player: "My target is that you get to a hub, pick up most if not all quests, do an efficient
route through the zone, hand in all the quests, pick up and do followups until there are no
more, then move to the next zone", and "doing a zone twice, early and late in the range is
normal".

It runs the same rounds, with five differences:

1. **Every quest is worth doing.** If the route can take a quest and do it, it does, the walk
   to the giver left out. Only a quest that gives less than a quarter of what grinding would
   for its time (`sweep.least`) is left: hours of kills of mobs far above you.

   **A quest counts what it opens.** A delivery is mostly its walk, worth little by itself.
   But Aid from Moonglade, 620 XP for a flight from Mount Hyjal to Moonglade, opens the
   summit's quests, over 40,000 XP. So when a quest falls short by itself, the planner tries
   it again together with its follow-ups, and theirs, up to 10 of them. A follow-up counts when
   it and what it opens give that same quarter of grinding for their time, the walks between
   them included. Once such a quest is in your log, the trip to hand it in counts its
   follow-ups too, so the route goes back for it. A quest that is on offer already, because
   another quest opened it too, doesn't count for this one. Measured on 2026-12-20 over the
   six 1-60 plans, this saved 1.7% of the time, about 10½ hours over the six, and five of them
   got quicker. The Orc Rogue now does Mount Hyjal's summit.
2. **It stays in its zone.** Work, hand-ins and pick-ups nearby count only on this side of the
   border; quests right next to you are taken wherever you stand. A quest that sends you over
   the border waits until the route goes there anyway. Before leaving, it does everything left
   in the zone, up to 2 levels above the window (`sweep.above`). A dungeon's own quests aren't
   held to the zone: once the route is at the dungeon, it takes the nearest of them wherever it
   is. After Ruins of Lordaeron, whose door is on Undercity's map, you hand in The Wrath of
   Rath'mael at the door, then go down into Undercity for the rest and the bat to the
   Sepulcher. Held to the zone, the route went down first, back up for Rath'mael and down
   again.
3. **Where next.** The zone with the most XP per second for everything there, one trip in
   counted, as [above](#then-pick-the-best-zone) but with every quest. Going back to a zone
   counts 10 minutes more for each time you left it (`sweep.return_seconds`), and a third visit
   an hour more on top (`sweep.third_seconds`). So a zone gets a second visit for its higher
   quests, and a third only for a lot of work. The route goes to the zone's hub: the quest
   giver with the most others around. If even the best zone gives less XP per second than the
   bar for quests (60% of grinding), the route doesn't go: it looks a level higher first, as
   when nothing is left. Without that, late in the game it toured the world for the one quest
   left in each zone.
4. **Cutting.** Every quest is more XP than you need, so the planner looks at what each quest
   gave on the route for the time it took, its walking included, against the route's own XP
   per second around that level. The ones worth least are left out and the route is planned
   again. The new route is kept if it reaches the target sooner, each return to a zone counted
   10 minutes more (`sweep.polish_seconds`). For the Dungeons goal the target is the dungeons
   done. It tries two bars in turn: half and three quarters
   of the route's own rate (`sweep.cut_bars`). A third, nine tenths, never gave a faster route
   on the six 1-60 plans and took a fifth of the planning time, so it was dropped. Class
   quests, dungeon quests and quests already in your log are never cut.
5. **Polishing keeps the stays.** [Polishing](#polishing-the-improvement-pass) counts each
   return to a zone 10 minutes more too (`sweep.polish_seconds`), as it counts going back to a
   camp. It works ten levels at a time and plans the next ten from where it left off, so the
   polished route can come out slower than the one it started from. Then that one is kept.

A **stay** is a stretch of quest work in one zone: objectives, hand-ins, grinding. Taking a
quest, training or flying through don't count, so a trip to Stormwind to train and back
doesn't leave Elwynn Forest.

Why against the route's own rate, not grinding's: most Teldrassil quests give 60-90% of what
grinding would. Measured against grinding, the cut threw out the zone's own work. But once the
route has more XP than it needs, the time a cut quest frees goes to the route's next quest, not
to grinding.

How it compares with the way before, measured on 2026-12-16 over the six 1-60 plans (one
character from each starting area): **6% less time** in all (660 hours against 703), and **43%
fewer stays** (727 against 1281). Five of the six are 3-11% faster; the Orc Rogue is 3%
slower. Travel falls by 12-21% on every plan. The most stays in one zone fall from 16 to 9,
mostly the capitals, where you hand in between zones. Planning took about 1.7 times as long
with the third cut, a fifth less without it. The full numbers are in
[the report](zone-sweep-report.md).

## Travel: how a trip is timed

Every "how long from here to there?" is answered by the travel network. It compares running all
the way with running to a flight master, dock or portal, riding, and running on, and keeps the
fastest.

**Running** goes over a **navigation graph**: a simplified map of where you can walk, built from
the game client's terrain ([pathfinding.md](pathfinding.md)). The web page plans over these
graphs. Without a graph, a run is a straight line made 1.3 times longer for winding, routed
through the exits of hand-made **enclosures** such as Red Cloud Mesa's one ramp. Camp Narache
to Bloodhoof: a bare straight line would predict about 1 min 5 s; straight lines through the
mesa's ramp, 2 min 33 s; the real run took 2 min 40 s.

**Where ground lies over ground** (a cave under a hill, a building's floors), the data doesn't
say which one a quest giver or a quest item is on: it has no height. The route goes to the
lowest floor there that you can walk to and back from: in a cave, the cave's floor. Before
2026-12-20 each patch of 33 yards took one floor for everything in it, the one nearest its
middle. Yarrog Baneshadow, in the Burning Blade Coven in Durotar's Valley of Trials, was looked
for on the hill over the cave, and the run from Thazz'ril's Pick, 62 yards away in the same
cave, went round the hill and over the top: 1,706 yards. Now it goes through the cave, about
220. A few people stand on a higher floor than the lowest, seen in game (Broodmother Valraxx,
level with her brood over a cave). Those are listed by hand ([floors](data-sources.md#floors)).

| Way | Time |
|---|---|
| Running | 7 yards a second; 60% faster mounted, once *everyone* in the group is 40 |
| Plainsrunning (Forever's Tauren racial, on foot, when every character is a Tauren) | +2% every 5 s, up to +60% |
| Flight | 29.7 yards a second (measured), plus 15 s a flight; only flight points everyone knows |
| Boat, zeppelin, airship | 150 s wait, then the crossing: 90 s through a loading screen (between continents or to Zephras Isle, and Grom'gol to Undercity), else the straight line between the docks at 20 yards a second |
| Teleport, portal spell | 25 s, 30 s; a teleport if everyone has it, a portal if anyone does |
| In-world portal | 1 s |

New characters know their home city's flight point (night elves Auberdine's too; Skyborne,
who start on Zephras Isle, Stormwind or, for the Horde, Thunder Bluff and Orgrimmar) and learn
others as the route passes them.

**Timbermaw Hold's tunnels**, between Felwood, Moonglade and Winterspring, are the only way in
on foot, and their furbolgs attack anyone below Unfriendly with Timbermaw Hold. So the route
goes through only once *everyone* in the group is Unfriendly; the hills round the tunnels are
never walked. A new character starts 500 short. Timbermaw Ally in south Felwood, Speak to
Nafien and Deadwood of the North in the north give 505, kills included (5 a furbolg), and are
planned for their XP like any quest. As the player does it ("I usually run the quest in south
felwood, then one in north, then grind if I'm still missing rep"), when the quests leave the
group at most 30 kills short, the route kills Deadwood furbolgs at a camp close by for the
rest ([Timbermaw Hold's standing](planner.md#timbermaw-holds-standing)). Druids teleport to
Moonglade. When you paste your character, the route starts from the standing the game shows:
the addon reads it, so furbolgs you killed beyond the quests count. (Characters copied with an
addon from before 2026-12-07 have it worked out from their quests instead.)

**The hearthstone** is a step: 25 s, then an hour's cooldown. The route hearths when that gets
the next step done at least 3 minutes sooner (`hearth_min_saving_seconds`), or to get out of a
camp of hostile mobs when it is no slower than running. It is set at
[hubs](#building-the-first-route) ([the hearthstone](planner.md#the-hearthstone)).

### The extra weight on changing zones

The player: "If we can cut the number of zone transfers and keep the same time it's still worth
it in my eyes. Staying in a zone for longer feels better even if it's not faster".

So when judging, a step that ends in another zone than it started in counts **2 minutes more**
than it takes (`travel_cost`). It is a penalty used only when choosing: the times in your guide
don't include it.

Back to the worked example: 2.5 XP/s, worth it at level 10. With the hand-in in another zone it
is judged as 900 ÷ (360 + 120) = 1.9 XP/s, and no longer is.

A pretend cost saves real time because it changes which quests look worth it: work across a
zone border looks a little worse, so the route does what is on its side first and crosses less.
On 2026-12-03, over the five 1-60 plans that reached 60 then (the Orc Rogue ran out of quests
at 31, before grinding), it gave 1.1% less time and 10% fewer zone changes
([travel costs](planner.md#travel-costs)).

## Polishing: the improvement pass

The greedy route has local mistakes, like walking to the next village and back for a hand-in
that could have been done before leaving. The improvement pass cleans up afterwards
([improvement pass](planner.md#improvement-pass)). The idea: **try moving a step somewhere else,
replay the whole route in the simulator, and keep the move only if you reach the target level
sooner** (by at least a second).

- **Short moves:** each step, or block of 2 or 3, is tried at every place up to 12 steps earlier
  or later (`improve_window`). The first move that helps is kept.
- **Long moves:** an accept whose walk and talk take 30 s or more can move to an earlier visit
  near its giver, the quest then carried, or to a later run that passes the giver.
- **Up to 3 passes** (`improve_passes`).
- **Then rebuild visits** (`rebuild_passes`, one pass). Moving one step at a time can't take out
  a trip back to a zone: if the route goes back to Westfall for three quests, moving any one of
  them elsewhere still leaves the trip for the other two, so no single move is faster. So for
  each visit to a zone the route comes back to, all the quests worked on it come out of the
  route at once, and each of their steps goes back where it adds the least walking, usually
  into another visit to the same zone. A town the route comes back to counts too
  (`rebuild_towns`): a walk back to Grom'gol to hand in one quest, or out from it to take one,
  comes out the same way, and its quests go into another visit there. RestedXP's guides take
  and hand in what a town has in one visit; ours walked back for each, 48 times to
  Stranglethorn's towns where RestedXP went 29 times. With town visits rebuilt the Orc Rogue
  1-60 is 1.4% faster (101:58:43, against 103:23:29). So does a camp the route comes back to
  (`rebuild_camps`): one quest fetched from the pirates' camp and handed in, then back to the
  same pirates for the next. The walking is counted to where each step's work
  begins: an escort that starts at the abbey and ends at the farm is cheap while you're at
  the abbey, not while you're at the farm. It keeps track of levels as it goes: a hand-in put back
  later brings its XP later, so it can't go past an accept that needed that level. Nor can
  work go past the level a 10-level piece ends at when another piece follows: that one would
  have to come back for it. The simulator replays the result to the end of the route, as a
  quest moved changes when you level from then on, and it is kept only if you reach the
  target sooner; then the moves run once more. Over the six 1-60s this saved 2.8% in all
  (20 hours), with 8% fewer trips back into a zone. Five plans are faster; the Tauren
  Hunter is ahead until 59, then 1% slower in all, as the quests left for its last level are
  slow ones ([rebuilding visits](planner.md#rebuilding-visits)).
- **Going back to a camp counts 2 minutes more** (`revisit_seconds`). Comparing two routes,
  each time one comes back to work at a camp it worked at and left (more than 300 yards
  away) counts 2 minutes more. A route doing a camp's quests in one visit is kept even when
  the simulator finds it up to 2 minutes slower for each trip back it saves; the guide's
  times stay as the simulator has them. The player, of a group's guide: "I was asked to
  kill Halicore and Frizzle, going in and out of this place kills a lot of lizards. A
  couple of steps later I get the quest to kill lizards again for thunder organs. This is
  higly inefficient". The lizards fought on the way out weren't counted then; with them,
  one visit is the faster route on its own. Counting the fights did most of the work
  elsewhere too: the Night Elf Hunter 1-60 came back to a camp 122 times without them,
  114 with them, and 95 with the 2 minutes as well (39 minutes slower in all).
- **Then hand in and pick up when passing**: each hand-in and accept moves to the first earlier
  time the route stood within 60 yards of the NPC and could do it. The one move kept even when
  it costs a little, up to 10 s, because the player asked: "If I will be doing the quest in the
  future and can pick it up, I should", and "You should not go far out of your way to do this".

A move is refused when:

- a step fails, like a hand-in before its work is done;
- training comes before a new rank is due;
- a quest above your level gets worked at a lower level than in the first route;
- other steps come between a timed quest's accept and hand-in;
- something you looted that spoils would be handed in with less than half its time left, unless
  you go straight there;
- training or flight paths end up past the target (they give no XP, so time alone would push
  them there).

The pass **only reorders**: it never adds, drops or swaps a quest. It saves 5 to 12% of the
first route's time on the short plans, and the web page always runs it:

| Plan | Saved |
|---|---|
| Human Warrior 1-10 | 7 min 40 s (5%) |
| Night Elf Priest 1-10 | 13 min 29 s (9%) |
| Tauren Hunter 1-10 | 11 min 28 s (7%) |
| Orc Rogue 1-6 | 5 min 40 s (11%) |
| Tauren Druid 1-6 | 6 min 39 s (12%) |

(Less than before 2026-12-11, when it saved 10 to 18%: with fights on the way counted, the
first route reaches the level with fewer quests, so there is less to reorder.)

**Last, pickups never handed in go.** A quest picked up early for later, when the route
passes its giver or carries it, can be left in the log when the route reaches your target
level before its work. Once the whole route is done, the pickup of each quest it never hands
in is dropped, with any work on it, as long as the route still reaches the target without
it. The player, of a guide to 20 that took Southsea Freebooters at Ratchet: "This guide
picks up quests you never do". If a quest's kills are what get you to the target, its work
stays, and the guide ends before its hand-in.

**Work another quest's kills already did comes right after them.** Some quests' work gets
done by another's: the pirates killed while looting Smuggler's Paradise's goods from them are
all of Unfriendly Competition's kills too. Its step then takes no time, and reordering can
leave it anywhere before its hand-in, even after other hand-ins, where it reads as going back
to the camp. The player: "it's super strange to do one quest in a camp, go hand something
in, then go back to the same camp even though you had the other quest in the log already".
At the very end, such a step moves to right after the step whose kills or loot finished it,
and the RestedXP guide lists its objectives in that step, so you do both before leaving.

## Long routes in 10-level pieces

A long route is planned in **segments** of 10 levels (`segment_levels`): 1-10, 10-20 and so on,
or 13-20 from 13 (in a group, by the lowest character). Each is built and polished on its own,
and the next starts where it ended: same place, quest log, progress, training and flight
points, and as its working zone the zone of the last quest step. At the end, long moves and
hand-in and pick-up moves run once more over the whole route.

Segments give *better* routes, not just quicker planning: each builds on the polished route
before it. Night Elf Hunter 1-60, measured while seasonal event quests (the Lunar Festival's
elders) were still in the dataset:

| Method | Planning time | Time to 60 |
|---|---|---|
| Greedy only, all at once | 25 s | 132 h 4 min |
| Polished, all at once | 8½ min | 119 h 49 min |
| 10-level segments, then long moves | 3 min | 112 h 45 min |

A segment counts only its own time to its last level, not what it leaves the next: a 1-10
could end with quests in the log that suit the 10-20 badly. Ideas for that are in
[the design](planner.md#approach-level-segments-not-zones-milestone-5): technical, and not
built.

## Dungeons and groups, briefly

**Dungeons** ([planner.md](planner.md#dungeons)). The Dungeons goal is a guide for the dungeons
you tick, from where you are: their chains, quests, runs and hand-ins, nothing else. Other
quests already in your log are left alone: nothing is killed on the way for them, and none is
abandoned, even one you skipped (only a skipped quest of the dungeons or their chains is). A chain can
look unrelated: Leaders of the Fang needs Altered Beings and the trip to Thunder Bluff before
it. With several, you
gather everything for all of them first, then run them one after another, lowest first, then
hand it all in: one trip out and one back (a dungeon whose quests start in another's run
goes after that one). Along the way, a dungeon's quests are
picked up as the route passes, and at its level (18 for Wailing Caverns on the Horde side) the
route does a **block**: the dungeon's quests not yet taken and their work outside, then the
run, then the hand-ins. Quests given inside, by someone you meet there or an item that drops
there, are taken on the run and their work inside done on it: Willix the Importer, at the end
of Razorfen Kraul (the player: "It is from inside the dungeon after the last boss"). A run
counts for another quest's item only when it can be expected to give enough of them: a Jade
that a few of Razorfen Downs' mobs may carry isn't a reason to go, or listed on the run. What
calls up a boss, Gahz'rilla's mallet from the Hinterlands, is got when it is the nearest thing
left to do for the run, so a trip there for a quest brings it along (the player: "Why didn't we
do the mallet when we were already in hinterlands?"). It is two steps, one right after the
other: kill Qiaga the Keeper for the Sacred Mallet, then use that at the Altar of Zul. In a
group, each character gets the quests before them it hasn't
done: when one of you has done The Stone Circle and the other hasn't, the other is sent to do
it, and The Sunken Temple before it, before Into the Depths. The planner never asks whether a
dungeon is worth it. The player: "If a
dungeon is ticked, it means the user wants to run it. It should be run even without quests". A
run is an hour by default, with the XP of a full clear shared as a group of five.

To help you choose, the web page lists each dungeon's quests to untick, and the command line
prints XP an hour ([picking quests](planner.md#picking-quests)). A Tauren Hunter at 16 doing
Wailing Caverns alone: the run gives 11,434 XP an hour and Leaders of the Fang's chain 20,372,
against about 18,400 for grinding at 16 and a threshold of about 11,000. The run barely clears
the bar; the chain beats grinding.

**Groups** ([groups.md](groups.md)). Solo is a group of one. The group's level is its lowest
character's; the target and segments go by it. XP only a character who is ahead would get counts
for less, so a Tauren Druid and Orc Rogue from 6 reach 12 together, rather than the druid racing
ahead. One character can go alone on an errand of its own, like a mage teleporting to Orgrimmar
for its class quest. If the group's next stop is that same place anyway, the errand waits and
is done when everyone gets there, rather than the mage going there, coming back and going
there again with the others. Characters that **start apart** level alone first, and the planner picks
when and where they meet ([starting apart](groups.md#starting-apart)). Once they meet, a quest
one of them has done isn't planned for the others.

## Why the route is good but not the best possible

- **Greedy choices.** The first route never reconsiders a pick, and one early pick changes what
  is nearby later.
- **Local polishing.** The improvement pass moves steps a few places, or to nearby visits, keeps
  the first move that helps rather than the best, and can't swap one quest for another. It
  judges real time only, without the zone weight, so it can undo some zone finishing: the Human
  Warrior 1-60's returns for work left behind went from 78 to 118 after the pass. Rebuilding
  visits takes some of those trips out again, but only inside a 10-level piece, and only one
  visit at a time.
- **Small changes move routes.** A tiny change to what counts as on the way moved the Orc Rogue
  1-6 from 43 to 70 minutes. A change that helps one plan can hurt another, so every change is
  measured on many.
- **The model is still being calibrated.** All time estimates but the flight speed need
  checking in game, and many drop rates are guesses. Predictions look plausible, probably on the
  slow side: the Northshire route was predicted at 42 min 26 s (2026-11-28), within the 25 to 45
  minutes players take, and a real Night Elf Priest run in Shadowglen was about as fast as
  predicted ([calibration](simulation.md#reference-route-and-calibration)). A wrong time model
  changes the route as well as its times: every choice is a simulated time.
- **Against RestedXP's own guides.** Followed step by step by the same simulator, RestedXP's
  Forever guides take 7% longer than our routes over six 1-60 characters (3 to 4% for the
  Alliance, 11 to 12% for the Horde; [planner.md](planner.md#restedxps-guides-timed)). That is
  by our stopwatch, which is harder on their route than the game would be: it gives little XP
  for mobs killed on the way, which RestedXP counts on, and some quest drops look rarer in our
  data than they are, and RestedXP's guides do those quests while ours leave them out.
- **Deterministic.** No randomness, and ties go to the lowest quest id, so the same input gives
  the same guide in the browser and the command line.

### What the planner cannot do

- **Look past the level window when moving on**
  ([below](#why-the-human-warrior-sails-to-teldrassil)).
- **Drop a quest it took**, or add one, while polishing.
- **Judge danger.** Higher mobs only take longer: no deaths. Drops come from mobs at most 2
  above you when there's a choice, and the window keeps quests at your level.
- **Count other players in a camp, gold, bags or gear.** You ride at 40.
- **Weigh a dungeon.** Ticked means run, once.
- **Make a long trip for a flight path** (it gets one on the way, right here, or as an errand
  within 60 s), or grind instead of a far-off quest.

More in [known limits](planner.md#known-limits).

### Why the Human Warrior sails to Teldrassil

In the baseline, planned without the navigation graphs, the Human Warrior 1-10 has finished
Elwynn Forest at 9, its quests a level above included. Westfall next door is a level above:
outside the window at 9, so moving on doesn't see it. Teldrassil across the sea still has
quests at 9 and below, worth the trip in, boat and all. Moving on looks at your level across
the whole world before it widens the window, so the route sails to Teldrassil at 9 for its last
quest before 10.

Over the navigation graphs, as the web page plans, the same plan stays in Elwynn Forest and
Stormwind and reaches 10 in 2 h 16 min: real paths change which quests look worth it, and so
the whole route. "Highest quest level" at 1 above you is no cure: it kept the baseline's route
in Elwynn (2 h 24 min), but over the graphs it sailed to Teldrassil at 7 (measured on
2026-12-06). A rule letting moving on look a level past the window kept the baseline's route in
Elwynn (2 h 28 min to 10, not 2 h 42 min), but made the six 1-60s 1.5% slower without the
navigation graphs, so it was left out.

Measured again on 2026-12-21, the baseline's route stays in Elwynn Forest too: 2 h 13 min to
10, and 2 h 21 min (36 quests, not 38) with quests never more than 2 above and those below
preferred a little.

## When a route looks wrong

| What you see | Usually why | What to try |
|---|---|---|
| A quest you'd do is never taken | From where the route stood it never beat the threshold (most often deliveries and far-off quests), or its mobs are above your level (those round its objects or spot too), or it is 10 or more below | "Highest quest level" for quests up to 2 above you; a lower `min_efficiency` in a plan file |
| A quest at your level waits, or comes later than its level says | Its mobs are higher: those it sends you to kill, or those within 20 yards of most of its objects or of its spot | Nothing: that is meant |
| Quests a level or two below you come before ones at your level | Up to 2 below counts a little more (×1.1, ×1.2) | "Prefer quests at your level": None |
| A quest done later than you'd expect | It failed from across the zone and passed once the route came close ([where you stand](#the-yardstick-xp-per-second-against-grinding)) | Nothing: that is meant |
| No quests above your level | The window is at your level until nothing else is left, and never past 2 above | "Highest quest level" (up to 2) |
| The guide leaves a camp and comes back for another quest there | Polishing counts each trip back 2 minutes more, so one stays only when the simulator finds a single visit more than that slower, or the second quest can't be taken yet | Report it with the steps |
| Fewer quests than an older guide to the same level | Mobs you can't go round count for XP: where the ground leaves no room past them, and by the NPC or camp a run goes to; until you ride | Nothing, unless you fight far fewer or far more in game: report that |
| The guide walks back to a town to hand in one quest, then out again | The hand-in was a short walk away (`turn_in_seconds`), and the town visit couldn't be folded into another | `sweep.hold_hand_ins` in a plan file (off for now); report it with the steps |
| The route leaves a zone and comes back | Polishing orders steps for time alone and can undo zone finishing; work more than a level above waits; a trip back stays when doing its quests on another visit isn't faster, or would leave a step short of the level it needs | Expected, unless it is a long trip back for little: report that |
| It crosses to another continent | Moving on looks at your level everywhere before a level up next door ([Teldrassil](#why-the-human-warrior-sails-to-teldrassil)) | Skip the quest that takes it there and plan again; report it |
| A long trip for one quest | The plan's own quests are seen through; class quests always count | Skip it and plan again |
| The way to someone goes over or under where they stand (the hill over a cave, another floor of a building) | The data has no heights: the route takes the lowest floor there that it can walk to and back from ([where ground lies over ground](#travel-how-a-trip-is-timed)) | Send a report with the place and the floor they're on |
| A step to "kill X for the rest", or "If the kills on the way weren't enough" | The plan counts on average luck for drops and on killing the mobs a quest wants as you pass them. When that comes short, this is the nearest place to finish | Nothing: in game the step is skipped when you have them all |
| The hearthstone set somewhere odd | It binds where 2 or more of your unfinished quests end | |
| A quest taken only after killing the mobs it wants | It wasn't on offer yet, its giver is farther off than the fighting it would save, or it isn't worth doing by itself | Report it with the steps |
| A group quest in your log is left out, or comes late | Group quests (elites) wait until the group's lowest character is at their level, and the trip back may not be worth it then | Nothing: that is meant; abandon it or raise "Highest quest level" |
| A group's guide leaves out a quest one character could take | Someone in the group has handed it in already; class quests and a ticked dungeon's are kept | Nothing: that is meant |
| One character goes somewhere alone, then everyone goes there | The errand alone is judged against everyone going there and coming back, and folded into the group's visit only when that visit is the group's next work | Report it with the steps |
| "The plan stops at level N" | No quest left and no camp to grind at: quests are probably missing from the data | Send a report |
| A quest that needs reputation you don't have | The data doesn't say it needs it | Skip it and plan again; send a report |
| Hundreds of kills for a few quest items | The drop chance in the data is too low. Wowhead's counts every kill, also by players not on the quest: the warlocks' Vile Familiar Head was 4.8%, now set to 100% by hand | Send a report with how many kills it took |
| A step to buy something at the Auction House | A quest needs a rare drop, or something a profession makes ([what you buy](#what-you-buy-at-the-auction-house)) | If nobody sells it, or it costs too much, skip the quest and plan again |
| A named mob killed several times, or "on the way" | The data has no drop chance for its item and doesn't see it as a named mob: more than four places, and neither the quest nor the item is named after it. Its item is then taken as a 25% drop from any of a kind of mob | Send a report with the mob's name |
| The Dungeons goal: a quest that isn't the dungeon's | It is on a dungeon quest's chain: Altered Beings, Hamuul Runetotem and Nara Wildmane come before Leaders of the Fang | Nothing: that is meant |
| The Dungeons goal: a run comes before another dungeon's quests are taken | Those quests start in that run, or their chain goes through it, so they wait for it; the other runs keep their order, lowest first | Nothing: that is meant |
| A quest worked at the end but never handed in | Its kills are what take you to your target level, and its hand-in comes after | Hand it in on your way, or plan to a higher level |
| A hand-in right after looting something, with other quests close by | What you looted spoils (the Undamaged Venom Sac, 30 minutes): the guide says so where you loot it | Nothing: that is meant |
| A delivery is never taken, though the route passes its giver | It spoils (the Rendered Spores, 45 minutes), so it has to be taken straight there, and that trip on its own takes too long or isn't worth it | Take it when you are about to go there |
| A dungeon guide sends you for a boss's item before its quest is in your log | Making it needs no quest, and it was the nearest thing to do | Nothing: that is meant |
| A quest from an item you looted isn't in the guide (the OOX distress beacons) | The item drops all over a zone, too rarely to count on, so its quest is planned only for a character who has it | Copy your character again with the item in your bags, and plan again |
| A dungeon guide abandons a quest you skipped | It's one of the ticked dungeons' quests, or on a chain to one; other skipped quests stay in your log | Take it off the skipped list to keep it |
| A step for a flight path you have | The addon hadn't seen it: a flight master's map shows only its own continent's, and older addons missed one taught without its map opening | Open a flight master's map on that continent, then copy your character again |
| The zone sweep tours the world near 49 or 59, a stop or two in each zone | Hand-ins and work over a border wait for a stay in that zone, and zones below your level get none; when the next levels' zones aren't open yet, those leftovers are the best work left ([what they are](zone-sweep-report.md#the-tours-at-the-segment-ends)) | Skip the quests you'd carry out of their zone, or hand them in when you pass |
| The zone sweep goes back to a zone a third time | A lot of work opened there since (its quests' levels), worth more than the hour a third visit counts | A higher `sweep.third_seconds` |
| The zone sweep goes to higher quests while a few are left in other zones | Those zones' quests together, the trip in counted, are worth less than the bar for quests | A lower `min_efficiency` |
| The zone sweep does a quest that walks far | Every quest counts, the walk to its giver left out; the cut leaves out only those the route reaches the target sooner without | Skip it and plan again |
| A long delivery for little XP | It opens follow-ups worth the trip, done after it (Aid from Moonglade opens Mount Hyjal's summit) | Nothing: that is meant |
| Moonglade or Winterspring never visited, or late | The tunnels open only once everyone is Unfriendly with Timbermaw Hold, from the two Felwood quests ([Timbermaw](#travel-how-a-trip-is-timed)) | Paste your character from an up-to-date addon, which reads your standing; report it if the guide still expects another |

The guide doesn't say which rule picked a step. To test a hunch, skip a quest or change a
setting, plan again and compare.

## The knobs

`PlanOptions`, set in a plan file under `options:`; anything left out keeps its default. Six are
on the web page:

| Option | Default | What it changes | Web page |
|---|---|---|---|
| `target_level` | 60 in a plan file | Where the plan stops | "To level": 20, or 10 levels on from your character when higher, at most 60 |
| `max_levels_above` | 0 | How far above your level quests may be, at most 2 | "Highest quest level", 0-2 |
| `above_level_factor` | 0.8 | How much less a quest counts per level above, and more below (half as much a level, up to 2) | "Prefer quests at your level" |
| `group_quests` | by group size | Elite quests (on for 2 or more), each at your level only | "Group quests (elites)" |
| `skip` | none | Quests never to plan | Skipped quests |
| `dungeons` | none | Dungeons, alone (one or several) or along the way | Goal "Dungeons" and its boxes, or the boxes along the way |

The rest only in plan files:

| Option | Default | What it changes |
|---|---|---|
| `min_efficiency` | 0.6 | The threshold, as a share of the grind rate. Lower takes more quests and walks more |
| `carry_efficiency` | 0.3 | The carry bar, as a share of the grind rate |
| `here_seconds` | 20 s | "Right here" |
| `pickup_seconds` | 90 s | "A short walk away" |
| `work_travel_seconds` | 120 s | Travel allowed for work nearby |
| `turn_in_seconds` | 150 s | A hand-in nearby |
| `on_the_way_yards` | 40 yards | How far off the path is on the way |
| `max_unfinished` | 35 | Unfinished quests the guide took before pick-ups stop; the ones you had already don't count |
| `class_quests` | on | Class quests always worth doing |
| `train`, `train_trip_ranks` | on, 2 | Training; new ranks waiting before a trip to a trainer (0: never a trip) |
| `flight_detour_seconds` | 60 s | An errand to a flight master |
| `auction_detour_seconds` | 90 s | An errand to an auctioneer, when a quest needs something bought |
| `hearth_min_saving_seconds` | 180 s | What a hearth must save |
| `bind_hub_quests` | 2 | Quests ending at an inn before binding there |
| `travel_cost` | zone change +120 s | Extra weight on travel when judging. Higher stays in zones longer |
| `finish_zone`, `zone_stretch` | on, 1 | Finish the zone first, up to a level above |
| `batch_zones` | on | Move on by zones, not single steps |
| `segment_levels` | 10 | Levels per segment (0: all at once) |
| `improve_passes`, `improve_window` | 3, 12 | Polishing passes (0: off), how far a short move goes |
| `rebuild_passes` | 1 | Passes rebuilding visits after polishing (0: off) |
| `rebuild_towns` | on | Rebuilding visits takes apart walks back to a town too, not only to a zone |
| `rebuild_camps` | on | And trips back to a camp |
| `revisit_seconds` | 120 s | What each trip back to a camp the route left counts when polishing (0: off) |
| `collect_factor` | 1.0 | Below 1, quests with items still to collect count less |
| `max_steps` | 20,000 | Safety limit on route length |
| `strategy` | `ZoneSweep` | Builds the route [zone by zone](#zone-by-zone-the-zone-sweep); `Greedy` the way before 2026-12-16 |
| `sweep.above` | 2 | The zone sweep: levels above the window a zone's quests are done before leaving |
| `sweep.hold_hand_ins` | off | The zone sweep: a finished quest waits while the next work is nearer than its giver |
| `sweep.return_seconds`, `sweep.third_seconds` | 600 s, 3,600 s | The zone sweep: what going back to a zone counts for each time you left it, and more for each visit past the second |
| `sweep.least` | 0.25 | The zone sweep: the least a quest's work may give, as a share of grinding, the walk to its giver left out |
| `sweep.polish_seconds` | 600 s | The zone sweep: what each return to a zone counts when polishing and when choosing between routes (0: off) |
| `sweep.cut_bars` | 0.5, 0.75 | The zone sweep: the bars for cutting, as shares of the route's own XP per second (none: no cutting) |

For example, a copy of `plans/human-warrior-1-10.ron` with these options:

```ron
options: (
    target_level: 10,
    max_levels_above: 1,
    min_efficiency: 0.5,
    travel_cost: (zone_change: 180.0),
),
```

planned with `cargo run --release -p cli -- plan --dataset out/dataset.ron --plan <file>
--guide out/guide.md` ([plan files and commands](planner.md#plan-files-and-commands)).

## Glossary

- **Breadcrumb:** a quest that only sends you to another NPC for the next quest.
- **Carried:** taken now, done when the route passes its objectives or ender anyway.
- **Carry bar:** 30% of the grind rate, enough for a quest that costs next to nothing to take.
- **Detour:** what a quest costs on top of what the route does anyway.
- **Efficiency:** XP divided by seconds, trip included.
- **Errand:** a step with no XP that pays off later: training, a flight path, binding.
- **Expected value:** the long-run average: a 25% drop costs 4 kills per item.
- **Greedy:** always take the step that looks best now, never go back on it.
- **Grind rate:** XP per second from killing normal mobs of your level; the yardstick.
- **Heuristic:** a rule of thumb that gives a good answer quickly, without proving it best.
- **Hub:** an inn where at least 2 unfinished quests in your log end.
- **Level window:** the quests offered, by difficulty: at or below your level by default.
- **On the way:** within 40 yards of the path about to be run.
- **The plan's own quests:** those the plan took; always seen through.
- **Round:** one pass of pick up right here, work nearby, hand in nearby and a short walk.
- **Stay:** a stretch of quest work in one zone; training trips and taking quests don't count.
- **Step:** one line of the route: accept, do, hand in, travel, train, hearth.
- **Threshold:** 60% of the grind rate; a quest must beat it to be worth doing.
- **Time model:** the simulator's numbers for how long things take.
- **Trial:** a dry run of some steps in the simulator; nothing in the route changes.
- **Working zone:** the zone the route last moved to on purpose, finished before leaving.
- **Zone sweep:** how the route is built: every quest, zone by zone, then the least worth cut.

## For developers

- **Measuring changes:** `plans/baseline.ron` holds the short plans' results, checked by the
  `real_plans` test. The six solo 1-60s in `plans/long/` compare travel weights in the
  `travel_costs` test; finishing zones was measured on the same six plans with the navigation
  graphs ([measurements](planner.md#finishing-a-zone-then-the-best-zone)).
  `plans_never_run_straight` fails on a straight run where a graph is. Real runs in
  `data/reference/` show whether times are plausible.
- **The code:** `crates/planner/src/lib.rs` (options, segments, the round, worth, moving on, the
  level window), `sweep.rs` (the zone sweep), `improve.rs` (polishing), `improve/rebuild.rs`
  (rebuilding visits),
  `travel_cost.rs`, `group.rs`, `dungeon.rs`,
  `journey.rs` (starting apart); `crates/sim/src/simulator.rs`, `time_model.rs`, `xp.rs`;
  `crates/travel/src/lib.rs`.
- **More detail:** [what's built](planner.md#whats-built-the-greedy-planner-milestone-4),
  [filters](planner.md#filters), [class quests](planner.md#class-quests),
  [class training](planner.md#class-training), [flight paths](planner.md#flight-paths),
  [long routes](planner.md#long-routes-segments), [XP rules](simulation.md#xp-rules-simxp).
