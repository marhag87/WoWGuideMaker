# Zone sweep: measured against today's planner

Written 2026-12-16 for the player's request (quoted in
[planner.md](planner.md#zone-by-zone-the-zone-sweep)): every quest, zone by zone, a zone at
most once or twice, the least efficient quests cut when there is XP to spare. The zone sweep is
`strategy: ZoneSweep`, the default since 2026-12-16, with the 0.9 cut dropped (the player's
decisions on reading this report); "Today" below is the greedy planner, `strategy: Greedy`
since. How it works: [planner.md](planner.md#zone-by-zone-the-zone-sweep) and, in plain words,
[how-the-planner-works.md](how-the-planner-works.md#zone-by-zone-the-zone-sweep).

## How it was measured

`crates/planner/tests/travel_costs.rs` with the variants `today` and `zone sweep`, over
`out/dataset-nav.ron` (QuestieDB 1.1.13, the navigation graphs of 2026-12-15), on this branch
(base 95e6b94). Times are the simulator's predictions.

- **Work stays:** runs of quest work (objectives, hand-ins, grinding) in one zone. Training
  trips, taking quests and flying through don't make one. "Back to work a zone" counts stays
  in a zone worked before; "Zones worked 3+ times" and "Most stays in one" say how often the
  player's "at most once or twice" is broken.
- **Zone changes** and **Back to a zone** are the older counts: every step ending in another
  zone than the one before, training trips included.

## The six 1-60s

| Plan | Today | Zone sweep | | Travel | Work stays | Zones worked 3+ times | Most stays in one | Quests | Planning |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Dwarf Paladin | 122:27 | 111:24 | −9.0% | 54:22 → 43:39 | 210 → 120 | 36 → 22 | 12 → 8 | 823 → 836 | 793 s → 1206 s |
| Human Warrior | 122:45 | 109:21 | −10.9% | 54:59 → 45:52 | 226 → 136 | 37 → 28 | 12 → 8 | 900 → 909 | 780 s → 1332 s |
| Night Elf Hunter | 119:20 | 115:39 | −3.1% | 52:08 → 42:17 | 189 → 111 | 36 → 23 | 10 → 6 | 860 → 808 | 471 s → 1439 s |
| Orc Rogue | 117:07 | 120:14 | +2.7% | 48:28 → 42:10 | 216 → 120 | 30 → 23 | 14 → 9 | 791 → 762 | 767 s → 1000 s |
| Tauren Hunter | 116:56 | 104:48 | −10.4% | 44:04 → 38:37 | 211 → 118 | 30 → 21 | 16 → 7 | 757 → 769 | 615 s → 950 s |
| Undead Mage | 104:52 | 98:28 | −6.1% | 41:14 → 32:30 | 229 → 122 | 32 → 19 | 15 → 9 | 811 → 731 | 433 s → 640 s |
| All six | 703:26 | 659:55 | −6.2% | 295:15 → 245:06 | 1281 → 727 | 201 → 136 | 16 → 9 | 4942 → 4815 | 3859 s → 6566 s |

Every plan reaches 60. Planning ran three plans at a time.

Time to each level, the six added up:

| | Level 20 | Level 30 | Level 40 | Level 50 | Level 60 |
|---|---:|---:|---:|---:|---:|
| Today | 72:32 | 163:46 | 298:52 | 459:08 | 703:26 |
| Zone sweep | 70:19 (−3.1%) | 158:05 (−3.5%) | 284:54 (−4.7%) | 438:44 (−4.4%) | 659:55 (−6.2%) |

The Human Warrior's stays, as an example (`travel_costs` lists every plan's):

> Elwynn Forest 1-12 > Stormwind City 12 > Loch Modan 12-15 > Westfall 15-18 > Dun Morogh 18 >
> Ironforge 18 > Loch Modan 18-19 > Elwynn Forest 19 > Redridge Mountains 19-21 > Stormwind
> City 21 > Elwynn Forest 21 > Darkshore 21-23 > Ashenvale 23-24 > Stonetalon Mountains 24-25 >
> Darnassus 25 > Duskwood 25-29 > Wetlands 29-31 > Hillsbrad Foothills 31 > Stormwind City
> 31-32 > Desolace 32 > The Barrens 32 > Thousand Needles 32-33 > Feralas 33 > Dustwallow
> Marsh 33-34 > Stranglethorn Vale 34-36 > Badlands 36 > Swamp of Sorrows 36-37 > Riverglades
> 37-40 > Badlands 40-41 > Arathi Highlands 41 > Stranglethorn Vale 41-43 > ...

## The short plans

`WGM_PLAN_DIR=plans` (groups that start apart or after others left out):

| Plan | Today | Zone sweep | | Quests | Work stays |
|---|---:|---:|---:|---:|---:|
| Human Warrior 1-10 | 2:35 | 2:14 | −13.4% | 30 → 33 | 3 → 1 |
| Night Elf Priest 1-10 | 2:18 | 2:36 | +13.0% | 27 → 36 | 1 → 1 |
| Orc Rogue 1-6 | 0:48 | 0:48 | +1.1% | 15 → 11 | 1 → 1 |
| Tauren Druid 1-6 | 0:46 | 0:48 | +2.9% | 11 → 14 | 1 → 1 |
| Tauren Hunter 1-10 | 2:33 | 2:29 | −2.8% | 26 → 28 | 1 → 1 |
| All five | 8:59 | 8:54 | −1.0% | 109 → 122 | 7 → 5 |

The Human Warrior stays in Elwynn Forest to 10 (today it goes to Westfall and back). The
Night Elf Priest does every Teldrassil quest, the deliveries across the island included, and
travels 0:55 against 0:36: in one zone there's no going back to save, and the cut finds no
round faster.

## How it got there

Each step on the Human Warrior first, then the six; the details are in
[planner.md](planner.md#zone-by-zone-the-zone-sweep).

| Version | Human Warrior | All six | Work stays (six) |
|---|---:|---:|---:|
| Today | 1-30 27:20, 1-60 122:45 | 703:26 | 1281 |
| Every quest, the rounds as they were | 1-60 151 h, 127 h with a cut (neither polished) | | 302 (the Human Warrior alone) |
| The rounds keep to the zone | 1-30 25:51 | | |
| The cut against the route's own rate | 1-30 25:33 | | |
| A third stay weighs an hour | 1-30 25:16 | 697:36 (−0.8%) | 1062 |
| A zone has to be worth the trip; polishing keeps the stays | 1-60 119:04 | 669:44 (−4.8%; the Undead Mage +21%) | 728 |
| A quest has to give a quarter of grinding | 1-60 109:21 | 659:55 (−6.2%) | 727 |

## Known limits

- **One plan's time is not a verdict.** Small changes to the rules move a plan by up to ten
  percent either way (before the last change the Orc Rogue took 105:08, the Night Elf Hunter
  105:18 and the Human Warrior 119:04). The cut and the polishing are searches: a different
  route early on leads to different zones later.
- **Zones still worked three times or more** (136 over the six, from 201): the capitals, where
  quests are handed in between zones (Orgrimmar 9 stays on the Orc Rogue, Stormwind City 8 on
  the Dwarf Paladin); zones next to each other worked in turn (Swamp of Sorrows and Blasted
  Lands, Felwood and Winterspring); and tours at the ends of the 40-50 and 50-60 segments, a
  short stay in each zone (the Human Warrior at 49: Riverglades > Stormwind City > Elwynn
  Forest > Redridge Mountains > Riverglades > The Hinterlands > Loch Modan > Westfall). What
  the tours are, and three fixes tried: [below](#the-tours-at-the-segment-ends).
- **The cut rarely pays now.** Half the route's rate was kept on five of the six, three
  quarters on one (the Undead Mage), nine tenths on none: with the slowest quests left out
  from the start, cutting more takes out work the route needs. Each round costs a full plan
  without polishing; leaving out 0.9 would save about a fifth of the planning time and change
  none of these six routes.
- **Planning takes 1.7 times as long** (6566 s against 3859 s for the six): four plans
  without polishing, then one with it. Whole-quest trials are kept while the route stands
  still (`Planner::whole`), which doesn't change a route.
- **One zone at a time costs where there's one zone.** The Night Elf Priest 1-10 is 13%
  slower: every Teldrassil quest, the deliveries included.
- **No setting.** The default since 2026-12-16; the web page has no setting for it (the
  player: "without options"), and `strategy: Greedy` in a plan file plans as before.

## The tours at the segment ends

Looked into on 2026-12-16, on the Human Warrior 1-60 with the zone sweep the default
(109:21:19, over `out/dataset-nav.ron`). At 49 the route spends about 2:50 (steps 1731 to
1786) in 16 stays in 13 zones, and at 58-59 makes over 30 stays. What it does there is what the
sweep leaves behind on purpose, the work a stay in one zone doesn't do:

- **Hand-ins over a border**, some carried for twenty levels and more: Pridewings of Stonetalon
  (done at 25, handed in at Astranaar), A Watchful Eye (taken at 21), The Defias Brotherhood
  (19), The Legend of Stalvan (26), Packaged Pristine Pelts (33).
- **Books** picked up in Swamp of Sorrows, Blasted Lands, Azshara and Searing Gorge and handed
  in at Stormwind City: Sanguine Sorcery, Conjurer's Codex, Everyday Etiquette, A Mind of
  Metal.
- **Chains across zones:** In Search of The Temple, Mazen's Behest, Delivering Closure, Wound
  Dressings, Cortello's Riddle.
- **Work in another zone than the giver's:** Proof of Profit (from Riverglades, its objective in
  Redridge Mountains), Sprinkle's Secret Ingredient (Tanaris, in The Hinterlands), Ledger from
  Tanaris (in Swamp of Sorrows).
- **Quests above the window** when their zone was worked: What the Flux? (Searing Gorge).

A hand-in or work over a border waits for a stay in that zone (the rounds keep to the zone),
and a zone below the level never gets one. At 49 the zones of the 50s aren't open yet (their
quests above the level count less), and at 59 nothing is left above, so these leftovers are
the best work in reach, each zone's a little over the threshold, and the route collects them
zone by zone. That is slow: 25,900 XP an hour over the tour at 49, against 40,000 to 51,000 at
levels 44 to 48; level 49 averages 31,600 and level 59 42,900 (57 and 58: 56,600 and 61,300).
About two to three hours of the Human Warrior's 109.

Tried and not kept, on the same plan (work stays counted from the guide as `work_stays` counts
them):

| Change | Time | Work stays | Of 1-2 steps | What happened |
|---|---:|---:|---:|---|
| None (e32333c) | 109:21:19 | 138 | 47 | |
| Leaving a zone or going to train, hand in what is over a border on the way: at most 5 minutes more, worth the threshold | 114:49:28 (+5.0%) | 126 | 41 | A Watchful Eye handed in at 31; the tour moved to 47-48, the chains through Stormwind City, Swamp of Sorrows and Blasted Lands; 58-59 as before |
| The next zone has to give 75% of the route's own XP per second so far in the segment, or the window widens first | 112:53:19 (+3.2%) | 128 | 50 | Level 49 at 46,500 XP an hour, but a tour at 53, and at 59 no zone passed: the fallback took the best single quest anywhere, Maerion's Misery, 3:56 of kills |
| The same, only while the window can still widen | 111:09:39 (+1.6%) | 142 | 61 | Longer tours at 48-49 and 58-59 |

Not tried yet: planning the leftovers as one loop (the tour at 49 zigzags: Riverglades,
Westfall and The Hinterlands twice each); cutting a quest the route carries out of its zone
when it will need a trip of its own (the player: "If you go above the exp target, you can
start cutting inefficient quests"); or counting neighbouring zones that share chains
(Stormwind City, Swamp of Sorrows and Blasted Lands) as one stay.
