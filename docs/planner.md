# Planner

New to the planner? Start with [how-the-planner-works.md](how-the-planner-works.md), the tour
in plain words. This doc is the detailed record of its rules and their measurements.

## What's built: the greedy planner (milestone 4)

`crates/planner` has a first, deterministic planner. It builds a route the way a human guide
writer would, by repeating cycles of four phases:

1. **Pick up quests right here:** givers within `here_seconds` (20 s).
2. **Work** nearby objectives: active quests whose remaining objectives need at most
   `work_travel_seconds` (120 s) of travel, however long the fighting takes; least travel
   first. Finished quests nearby are turned in along the way. Judging by travel, not total
   time, keeps a long kill quest next to camp (The Battleboars at Camp Narache) from being
   left for a return trip later.
3. **Turn in** finished quests within `turn_in_seconds` (150 s).
4. **Pick up nearby quests:** givers within `pickup_seconds` (90 s).

Local work comes before the farther pick-ups. Otherwise a giver a short walk away pulls the
route off before the camp it is in is finished (Bloodhoof's quests before Chief Sharptusk).

**When a quest is worth picking up**, nearest first:

- **On its own:** doing it alone (accept, complete, turn in, simulated from the current state)
  yields at least `min_efficiency` (0.6) × the **grinding XP rate** at the current level.
  Grinding is the baseline a quest has to beat.
- **As a detour:** the same threshold, but the trip to the giver counts there and back, and
  the turn-in counts as the detour, there and back, from where another quest in the log is
  turned in, or as the real trip when that is shorter. A
  map found in a quilboar camp (Attack on Camp Narache) is turned in next to Break
  Sharptusk!, so its trip back to Camp Narache is almost free.
- **Right here and worth carrying:** within `here_seconds`, at least `carry_efficiency` (0.3) ×
  the grinding rate. Such quests are carried until the route passes their objectives or
  turn-in. This catches breadcrumbs like Rites of the Earthmother.
- **Limit:** pick-up stops at `max_unfinished` (35) unfinished quests the plan took itself, over
  everyone in the group, and when anyone's own log of 40 is full (the others would take a quest
  alone). What the log held when planning began doesn't count (`Planner::room`). Until
  2027-01-01 it did, and the limit was 20: an Undead Paladin and Mage at 47, with 22 old quests
  between them, took new ones only as others got done. See
  [Before the killing](#before-the-killing).

Pick-up for quests right here also runs **after every turn-in** (the follow-up quest from the
same NPC) and **after finishing objectives** (quest starters found in camps).

**On the way:** before every trip, the planner looks at the path it is about to run. Quest
givers at most `on_the_way_yards` (40) off it are accepted on the way when worth it as a detour
(the detour there and back, objectives, and the turn-in as a detour), or worth carrying. A Task
Unfinished, from Antur Fallow at the bottom of the Camp Narache ramp, is picked up this way.
A trip with a flight (or a boat, zeppelin or teleport) has its runs before and after it looked
at the same way. Until 2026-11-30 a trip with a flight had nothing on the way: flying to
Zoram'gar for Naga at the Zoram Strand, Muglash and Karang Amakkar, beside the way from the
flight master up to Marukai, were left for later.

A short walk still counts any giver within 40 yards of it as on the way, even one off to the
side of a 3-yard walk or past its end, so it is fetched before the step: with quests one level
above allowed, Muglash and Karang came before Mitsuwa, 3 yards from Marukai, and the route went
down the stairs and back up. Counting only givers passed before the walk ends (no farther off
the path than the trip still goes) was tried on 2026-11-30 and left out: it moved the
baseline plans both ways by a lot (the Orc Rogue 1-6 from 43 to 70 minutes, the Tauren Druid
and Orc Rogue 1-12 from 8.3 to 6.4 hours), from quests picked up or not as a result.

When a cycle finds nothing nearby, the planner **moves on**. It finishes the zone it is
working in first, then goes to the best step in the zone worth the most (see [Finishing a
zone, then the best zone](#finishing-a-zone-then-the-best-zone)): a new quest, an active
quest's objectives, or a turn-in. Quests with far-away objectives or turn-ins stay in the log
until the route passes them, so batching across zones falls out of the loop.

A trip for a new quest has to beat the same threshold as picking it up. The quests the plan
took on are seen through, whatever the trip is worth, so a guide never has a quest taken and
then left. **Quests found in the log** when planning began are different: they come from
the character's snapshot (`ActiveQuest::found`), and nothing ever judged them. A trip for one
of them has to beat the threshold too (class quests always count as worth it, breadcrumbs
only once what they open is in reach: see [Class quests](#class-quests)). Below it,
they wait until the route passes by. A plan in segments, or a split group's plan from its
meeting, carries the quests it took on unmarked, so they stay seen through.

Until 2026-12-02 found quests needed only to be worth something. An Undead pair re-planned
at level 27 carried quests from levels 11 to 22. At 29, with nothing else worth a trip from
Undercity, they spent an hour on them, among them The Family Crypt (level 13: 460 XP for 12
minutes) and Arugal's Folly (27 minutes for 675 XP). Judged like new ones, they took the
pair to 37 in 27:28 instead of 28:11. The plans from level 1 have no found quests and didn't
change. Judging the plan's own quests the same way was tried. It was faster (the pair in
26:32, the Tauren Hunter 1-10 8 minutes sooner), but the guides took Break Sharptusk! and
never did it.

A turn-in is judged as a trip: it, then the other finished quests a short walk
(`turn_in_seconds`) from there, nearest first, as the next cycle hands them in. Four quests
waiting in Thunder Bluff are worth the flight together, though none is alone.

**A new area:** when nothing is worth doing, even with the level window widened as far as it
goes (see Filters), the planner takes the best quest within the normal window wherever it
is, its trip there counted, rather than stop. A zone's flight point isn't known before the
first visit, so the first trip into a new zone is a long run that no quest is worth on its
own; the quests after it are close. This is what takes a Tauren from The Barrens into
Stonetalon and Ashenvale on the way to 20. The quests found in the log count here too, on
what they are worth like any other, gray ones as well: quest XP on Forever falls to half,
never below ("Gray quests can still be worth some exp"). Leaving out those 10 or more levels
below everyone who has them, as picking up does, made no difference to any plan.

### Before the killing

Before working a quest that kills mobs, the planner takes the quests that want the same mobs
(`Planner::pick_up_for_the_kills`, since 2027-01-01), nearest first. That counts the mobs the
step is for, those killed on the way for other quests, and those that attack. A quest is
fetched first when all of these hold:

- It is worth doing by itself: to the zone sweep, or against grinding.
- Taking it, doing the step and then its own work takes less time than doing the step first.
- Its giver is a short walk away (`pickup_seconds`), or the way round by it costs less than the
  fighting it saves.
- It keeps to the zone, and there is room in the log (`max_unfinished`).

Work nearby comes before a giver more than `here_seconds` away, so that a walk for a quest
doesn't pull the route off its camp. For the same mobs that is backwards. The pair at 47 began
in Steamwheedle Port, 26 s from Haughty Modiste. They killed forty Southsea pirates for
Southsea Shakedown, took Pirate Hats Ahoy! from Modiste on coming back, and went out to kill
the same pirates for 20 hats ("Why am I taking the pirate hats quest after killing a ton of
pirates? Huge waste of time"). Their plan to 52, over the navigation graphs:

| | Time to 52 |
|---|---|
| Before | 16:15:50 |
| Limit 35, old quests not counted, and this rule | 14:31:44 |
| With [camp visits](#rebuilding-visits) rebuilt too | 14:27:33 |

On new characters it is even: the six 1-60s take 626:57 in all with it, 626:36 without, and
627:51 before any of this. Single plans move a lot either way, as an early pick-up changes
everything after it: the Orc Rogue from 106:44 to 102:41, the Night Elf Hunter from 103:59 to
111:03. Only givers a short walk away (627:44 in all), or farther ones only when they save
twice the way round (630:22), were no better. The limit alone (20 or 35) gives the same 1-60
for the Night Elf Hunter to the second.

### Finishing a zone, then the best zone

The player: "I still feel like we are missing the mark on gathering up quests and doing more in
a zone before moving on to the next". Measured on 2026-12-06 over the six 1-60 plans in
`plans/long/`, with the navigation dataset: a route went into a zone 290 to 340 times, and 108
to 139 of those times it came back for work it could have done before it left. That work was
quests done but not handed in, objectives of quests in its log, and quests it could already
take. The trips in and out for those returns took 19 to 31 hours of each route. Moving on
took the single best step anywhere. So one quest a zone away, worth a little more, pulled the
route out of a zone with quests left in it, and a later step brought it back.

**Finishing the zone** (`finish_zone`, on by default). Before moving on to a step in another
zone, the planner finishes the zone it is working in, one step at a time, nearest first:

- hand in the plan's finished quests that end there;
- do the objectives there of the plan's quests in the log, up to `zone_stretch` (1) levels
  above the level window. A level above is what a player does before leaving, rather than
  come back a level later;
- take the quests there that are worth doing (a trial of the whole quest beats the
  threshold), up to the same level, while the log has room (`max_unfinished`).

Quests found in the log (a snapshot's) aren't part of this: they still wait for the route to
pass. The zone the route is working in is the one it last moved on to on purpose: by moving
on, for a dungeon block, a new area or grinding. Errands don't change it. A training trip to
Mulgore, with quests left in Tirisfal Glades, goes back to them. Each segment takes over the
zone the segment before it was working in (where its last quest step was). Without that,
the Tauren Druid and Orc Rogue's 6-12 took 79 minutes longer: the druid's training in Mulgore
ended the 6-10 segment, and the 10-12 segment took Mulgore as its zone instead of Tirisfal
Glades, where the pair's quests were.

**Moving on by zones** (`batch_zones`, on by default). Once a zone was finished, the route
still went to the single best step anywhere. A delivery across the world, worth more per
second than anything nearby, took it there, and the next best step took it somewhere else. A
Human Warrior's route flew from Ashenvale to Stormwind for one quest, then to Stonetalon for
its item, and hearthed back to hand it in. At level 33 it changed zone 11 times in 2½ hours,
for one step at a time.

Now each zone is judged as a whole (`choose_zone`). Every quest on offer and every trip for
a quest in the log counts in the zone where its first step ends: the giver, the objectives or
the ender. A zone's worth is the XP of everything worth doing there, over the time to do it
plus one trip in, from the nearest of them. A step is worth doing there when its own work,
without the trip in, beats the threshold; the plan's own quests always are. The route goes to
the best step in the best zone, and finishing the zone does the rest. A zone whose whole isn't
worth the trip offers the steps that are worth it on their own, as before.

The six 1-60 plans, with the navigation dataset (time to 60, then how often the route went
into a zone, then how often of those it came back for work left from before):

| Plan | Before | Finishing zones | And by zones |
|---|---|---|---|
| Human Warrior | 125:45, 334, 127 | 124:09, 327, 118 | 125:07, 311, 110 |
| Night Elf Hunter | 124:11, 330, 123 | 120:56, 276, 97 | 120:46, 280, 107 |
| Tauren Hunter | 113:01, 287, 123 | 110:46, 272, 115 | 109:14, 264, 101 |
| Orc Rogue | 117:06, 296, 125 | 118:01, 268, 103 | 113:19, 261, 98 |
| Undead Mage | 106:50 (level 59), 338, 139 | 102:51, 297, 110 | 103:20, 316, 125 |
| Dwarf Paladin | 121:04, 301, 108 | 117:20, 273, 89 | 119:42, 279, 100 |
| All six | 707:57, 1886, 745 | 694:03 (−2.0%), 1713 (−9%), 632 (−15%) | 691:28 (−2.3%), 1711 (−9%), 641 (−14%) |

Travel came down 3.8% finishing zones and 5.3% by zones too. Without the navigation dataset
(straight lines), all six reach 60 every way: 725:12 before, 706:38 (−2.6%) finishing zones
and 707:15 (−2.5%) by zones too. The route went into a zone 1989, 1848 (−7%) and 1774 (−11%)
times, and travel came down 5% and 7%. Each plan moved a few percent either way.

The short plans in the baseline move more, as their last steps decide when the target is
reached:

- The Human Warrior 1-10 does Elwynn Forest's quests up to a level above before it leaves.
  It sails to Teldrassil at 9, for its last quest before 10, rather than at 8 for most of a
  level (see Known limits). It reaches 10 in 2:42, 19 minutes later.
- The Night Elf Priest 1-10 finishes Teldrassil, Iverron's Antidote included, before handing
  in Tumors in Darnassus. It reaches 10 13 minutes later; the old route did the antidote after
  10.
- The two-character plans: 1-12 12 minutes sooner, 6-12 4 minutes later. Tauren Hunter 1-10
  is the same; finishing zones alone it was 15 minutes sooner, and by zones it ends on
  Mazzranache's long hunt instead of Wildmane Totem.

### Zone by zone: the zone sweep

The player: "Assume you have to do every single quest available to a character until the
target level. Optimize for zone efficiency. My goal is that you do a zone at most once or
twice", "If you go above the exp target, you can start cutting inefficient quests", and "get
to a hub, pick up most if not all quests, do an efficient route through the zone, hand in all
the quests, pick up and do followups until there are no more, then move to the next zone. A
lot of zones have a big level range, so doing a zone twice, early and late in the range is
normal."

`strategy: ZoneSweep` (`sweep.rs`) builds the route that way, the default since 2026-12-16
(the player: "make it the default without options": the web page has no setting).
`strategy: Greedy` in a plan file builds it as the planner above did before, for comparing.
It runs the same rounds, with five changes:

- **Every quest counts.** A quest the route can take and do is worth doing: picking up,
  finishing a zone and choosing the next one don't hold it to the threshold. Only its own work
  is judged (`sweep_takes`): its XP per second from taking it to handing it in, the trip to
  the giver left out, has to be at least `sweep.least` (a quarter) of grinding's.
  A quest short of that alone is judged with the follow-ups it opens (`sweep_trial`,
  `chain`): from the state its hand-in leaves, each follow-up offered there (`offers`, up to
  `sweep.above` above the window) is simulated whole, then what it opens in turn
  (`opened`), lowest quest first and `CHAIN_QUESTS` (10) at most; a branch is kept when it
  gives `sweep.least` of grinding for its time, the trips between counted, and the quest is
  taken when it and its branches do. A trip for a quest in the log under the threshold counts
  the follow-ups its hand-in opens the same way (`with_chain`), so the route goes back for a
  chain's delivery. Aid from Moonglade (620 XP), a flight from Mount Hyjal to Moonglade,
  opens the summit's quests (over 40,000 XP; RestedXP's guide does them): the sweep took none
  before 2026-12-20. A follow-up already on offer where the route stands (its prerequisites
  any of several, one done) isn't the quest's to count. What the follow-ups give is kept for
  the planning run by quest, window and the group's level (`follow_ups_after`): they begin
  where the quest ends, wherever the route stands; worked out after every step, the six
  1-60s planned a third slower. Over the six (2026-12-20): 616 h 13 min to 605 h 39 min
  (-1.7%), five quicker, the Orc Rogue 10 minutes slower; the Night Elf Hunter -4.2%. One
  zone choice it changes for the worse: a Tauren Hunter at 11 goes to Zephras Isle, where a
  220 XP talk quest (Unnerving Silence) opens the island's hub, and reaches 20 half an hour
  later than through the Barrens (its whole route is still an hour and a half quicker).
- **One zone at a time.** The rounds keep to the working zone (`keeps_to_zone`): work nearby,
  hand-ins nearby and pickups a short walk away count only when they end in it. Quests right
  here (`here_seconds`) are taken wherever the route stands. Work or a hand-in over the border
  waits for a stay there. Before leaving, the zone is finished as with `finish_zone`, every
  quest up to `sweep.above` (2) levels above the window. A [dungeon block](#the-dungeon-block)
  isn't held to the zone: it takes its nearest step wherever it is. Held to it, the hand-ins
  after Ruins of Lordaeron, whose door is on Undercity's map, went down into Undercity first,
  back up to The Wrath of Rath'mael's ender at the door (in Tirisfal Glades) and down again
  for the bat to the Sepulcher (2026-12-20). Over eight Dungeons guides (one dungeon each,
  from the race's start, all flight points known): Ruins of Lordaeron 3:52 quicker with the
  kept-route fix below, Wailing Caverns 2:14, Blackfathom Deeps 3 s, three the same;
  Shadowfang Keep 2:57 longer for Arugal Must Die (3,300 XP), which the guide had left out,
  and Scarlet Monastery's four wings 58 s longer, with Test of Lore's last hand-ins after the
  runs.
- **Hand-ins held** (`sweep.hold_hand_ins`, off for now; `hands_in_now`): a quest finished
  out where the work is stays in the log while the nearest work left in the zone
  (`next_work`) is nearer than its ender and going by the ender first takes more than
  `HOLD_DETOUR_SECONDS` (20 s) longer than going straight to it. It is handed in when the
  route comes by its ender, or when no work is left. Not held: a quest whose hand-in opens
  follow-ups (the next part may be the next work), one whose ender is right here, or any
  during a dungeon block. RestedXP's guides batch their hand-ins this way ([RestedXP's guides
  timed](#restedxps-guides-timed)): in Stranglethorn Vale 74% of its Orc Rogue's hand-ins
  come in visits handing in three or more, ours 55%. Measured 2026-12-21, with the camp fix
  and town visits: Orc Rogue 1-60 101:58:43 → 98:50:39 (-3.1%, 66% batched in
  Stranglethorn), Human Warrior 1-60 103:08:57 → 102:43:14 (-0.4%); before the camp fix,
  the short plans of `plans/` 0.5% faster in all, the pair 1-12 2.3% slower (where its
  members meet). With the +2 cap (merged the same day) the gain is gone: Orc Rogue 104:15:45
  → 104:05:53 (-0.2%), Human Warrior 106:51:41 → 107:03:35 (+0.2%), though Stranglethorn's
  hand-ins still batch more (Orc 38% → 50%, Warrior 61% → 69%). Off.
- **The next zone** (`next_zone`, `choose_zone`): every quest on offer up to the same level
  and every trip for a quest in the log, by the zone each begins in. The zone with the most XP
  per second over all of it wins, one trip in counted, from the nearest. A zone the route has
  worked in before counts `sweep.return_seconds` (10 minutes) more for each time it left, and
  `sweep.third_seconds` (an hour) more for each stay past the second. The route goes to the
  zone's hub: the giver with the most others on offer within `HUB_YARDS` (150), then the
  nearest. A zone has to be worth the trip: when even the best one gives less than the
  threshold (`min_efficiency` of grinding), none is chosen, and the window widens a level as
  when nothing is left in it (up to `MAX_ABOVE`), then `travel_on` and grinding as in the
  greedy planner.
- **Cutting** (`cut`). A route with every quest has more XP than it needs, so it is planned
  again without the quests that give the least for their time on it. What a quest costs:
  its steps' time but their trips, the walking each step adds (its trip and the next step's,
  less the way from the step before to where the next one begins), and a share of each stay's
  way in and out, by its work there. Its **share** is its XP over what the route's own work
  gives in that time, at the route's XP per second at its level (±1). A quest below the bar
  is cut, unless its follow-ups on the route bring its chain above it. The bars are tried in
  turn (`sweep.cut_bars`: 0.5, 0.75), each cutting from the route kept; a round is kept
  when it reaches the target sooner (`sooner`), each return to a zone (a stay past the zone's
  first) counted `sweep.polish_seconds` more. For the Dungeons goal, which has no target
  level, the dungeons done is the target: till 2026-12-20 neither route reached level 60, so
  the polished one was never kept, however much quicker. Quests in the log at the start, class quests and
  dungeon quests (and with dungeons planned, their chains) are never cut. A third bar, 0.9,
  was dropped on 2026-12-16: on the six 1-60s no round of it was kept, and it took about a
  fifth of the planning time.
- **Polishing** (`improve_passes`). The rounds plan without it; the route kept is planned once
  more with it, each return to a zone within the segment polished counted
  `sweep.polish_seconds` (10 minutes) more, as `revisit_seconds` does for camps
  (`Places::zone_returns`). Polishing works a segment at a time and the next segment is
  planned from where the polished one ends, so the result can be slower than the round's
  route, which then stays the route (weighed as above). Trials of whole quests are kept per
  state (`Planner::whole`): finishing a zone and choosing the next judge every quest on offer
  again for each level the window widens.

A **stay** (`work_stays`) is a run of quest work in one zone: objectives, hand-ins and
grinding. Taking a quest, training, learning a flight point or passing through don't make one,
so a training trip to Stormwind and back doesn't leave Elwynn Forest. The going-back weights
count stays, across segments too, and `travel_costs` counts them and lists each route's.

How it got there, on the Human Warrior (with the navigation dataset):

- **Every quest, rounds as before.** The first version kept the greedy rounds as they are.
  With every quest worth taking, work, hand-ins and pickups over every border were "nearby",
  and the 1-60 route went into a zone 302 times, more than today's. Its first round took 151
  hours to 60, 127 after cutting at 40% of the grind rate.
- **The rounds keep to the zone.** Human Warrior 1-30: 25:51, against today's 27:20, and 17
  work stays against 31.
- **Cut against the route's own rate, every bar tried.** Against grinding (the first version's
  yardstick) nearly every Teldrassil quest is below 1 (0.6-0.9): the Night Elf Priest's cut
  took out the zone's own work. But once a route has the XP, the time a cut quest leaves goes
  to its next quest, not to grinding. And stopping at the first bar that didn't help left the
  better ones untried. 1-30: 25:33, but 22 stays: thinner zones leave sooner and come back
  (Duskwood > Stonetalon Mountains for a level > Duskwood, Duskwood's next quests opening at
  23).
- **A third stay weighs an hour.** 1-30: 25:16 (−7.5%) and 12 stays, none a third: Elwynn
  Forest 1-12 > Stormwind City > Loch Modan 12-15 > Westfall 15-18 > Stormwind City > Loch
  Modan > Darkshore 18-21 > Ashenvale > Stonetalon Mountains > Redridge Mountains 23-24 >
  Duskwood 25-27 > Wetlands 27-30.
- **A zone has to be worth the trip.** Over the six 1-60s that version took 697:36 against
  703:26 (−0.8%), 1062 stays against 1281, but most stays past 45 were a quest or two: Swamp
  of Sorrows 50 > Blasted Lands 50 > Swamp of Sorrows 50 > Blasted Lands 50 > Swamp of
  Sorrows 50 on the Human Warrior, a quest or two each the best "zone" left in the window. With the floor, the Human Warrior's route before polishing went from
  127:24 to 116:59 and from 172 stays to 143.
- **Polishing keeps the stays.** Polishing that route gave 118:58 and 139 stays: slower than
  where it started. With each return to a zone counted 10 minutes, 119:04 and 127 stays,
  which, weighed the same way, beats the 116:59 and 143 stays before it.
- **A quest has to be a quest.** Over the six, that version took 669:44 (−4.8%) with 728
  stays, five plans 3-12% faster, but the Undead Mage 21% slower (127:12 against 104:52):
  quests taking hours at 57-59, a few kills of mobs far above (Maerion's Misery 3:56,
  Notation, Notation, Notation 3:55, Eyes of the Watchers 2:36, four more over an hour and a
  half), each about a tenth of grinding. No cut round was kept: each bar cut 77 to 146 quests
  and came out slower. Since then a quest's own work has to give a quarter of grinding
  (`sweep.least`).

**Measured** on 2026-12-16 over the six 1-60s with the navigation dataset (the
[report](zone-sweep-report.md) has the rest):

| Plan | Greedy | Zone sweep | | Travel | Work stays |
|---|---:|---:|---:|---:|---:|
| Dwarf Paladin | 122:27 | 111:24 | −9.0% | 54:22 → 43:39 | 210 → 120 |
| Human Warrior | 122:45 | 109:21 | −10.9% | 54:59 → 45:52 | 226 → 136 |
| Night Elf Hunter | 119:20 | 115:39 | −3.1% | 52:08 → 42:17 | 189 → 111 |
| Orc Rogue | 117:07 | 120:14 | +2.7% | 48:28 → 42:10 | 216 → 120 |
| Tauren Hunter | 116:56 | 104:48 | −10.4% | 44:04 → 38:37 | 211 → 118 |
| Undead Mage | 104:52 | 98:28 | −6.1% | 41:14 → 32:30 | 229 → 122 |
| All six | 703:26 | 659:55 | −6.2% | 295:15 → 245:06 | 1281 → 727 |

Zones worked three times or more fall from 201 to 136, the most stays in one zone from 16 to
9. What is left: the capitals, where quests are handed in between zones (Orgrimmar 9 stays on
the Orc Rogue, Stormwind City 8 on the Dwarf Paladin); zones next to each other, worked in
turn (Swamp of Sorrows and Blasted Lands, Felwood and Winterspring); and tours at the ends of
the 40-50 and 50-60 segments, a short stay in each zone (the Human Warrior at 49: Riverglades
> Stormwind City > Elwynn Forest > Redridge Mountains > Riverglades > The Hinterlands > Loch
Modan > Westfall): the hand-ins, chains and work over borders the stays left behind, collected
at half the route's XP per second; what they are and three fixes tried are in the
[report](zone-sweep-report.md#the-tours-at-the-segment-ends). Planning took 1.7 times as long: 6566 s against 3859 s
for the six, three at a time, with the third cut since dropped. One plan's time moves by up to ten percent with small changes
to the rules (before the quarter-of-grinding bar the Orc Rogue took 105:08, the Night Elf
Hunter 105:18 and the Human Warrior 119:04), so the six are judged together.

### Filters

- A quest's **difficulty** is its level, or that of the mobs fought for it if higher
  (`World::quest_difficulty`; the player: "The level of the quest isn't what is important.
  It is the mobs you will fight in that area"). The top level of the mobs its objectives are
  done on: The Zhevra is level 13, but Zhevra Runners are 13 to 14: 14. For items, the easiest of the
  mobs with at least half the best drop chance count (Makrura eyes drop from level 7 crabs
  as well as level 19 ones); items from vendors or the Auction
  House, or dropped by any mob, need no fighting.
  For objects to loot or use (`Interact`, items looted from objects), a spot to explore and
  someone to talk to, the mobs round them (`mobs_around`): at each place the top level of
  the mobs that attack on sight (`hostile_spawns`, elites not counted, as they are gone
  round) within `AROUND_YARDS` (20, about how far a mob of your level notices you from),
  and of the places the middle one, as the player picks where to go: none when most stand
  clear. An item both dropped and looted takes the easier. The mobs round objects and spots
  count since 2026-12-21: 105 of the 4,238 quests outside dungeons and raids count higher, 41
  of them by 2 or more (Boulderslide Ravine, level 18, its crystals among level 28 Gloomrise
  spiders: 28; How Big a Threat?, 14, its spot in a Blackwood furbolg camp: 18). Mobs below the quest's level don't lower it: tried, 337 quests
  outside dungeons would have come 2 or more levels earlier, most through QuestieDB's levels
  for Forever's own NPCs (level 1: Sickening Lights' Twilight Ritual Circles, a level 40
  quest; Smokey LaRue's Scourge Structures, 58), and the cloth donations (level 60, their
  wool from level 1 mobs) would have opened at 12.
- Quests whose difficulty is above `level + max_levels_above` (0: at or below your level)
  are left out while there's anything else to do. When nothing is left, the window widens
  one level at a time, up to `MAX_ABOVE` (2), and narrows again at the next level-up.
  Starting zones need this: their first quests are level 2 to 4. When nothing is left
  anywhere, the route grinds to the next level
  ([grinding as the fallback](#grinding-as-the-fallback)). Nothing comes from more than
  `MAX_ABOVE` above: not the window, its stretch, finishing a zone (`zone_above`), nor
  `max_levels_above` itself (`PlanOptions::max_above`; the web page offers 0 to 2). Only a
  ticked dungeon's block takes its quests at any level. The player, 2026-12-21: "+4 is a lot
  even for non-elite mobs. We should prefer -2, neutral 0, hard cap +2" (before, `MAX_STRETCH`
  allowed 4 above, and finishing a zone 5). The cap holds past the planner too: polishing
  ([improvement pass](#improvement-pass)), the simulator's kills on the way
  ([simulation.md](simulation.md#killing-on-the-way)) and the passes after planning
  (`over_the_cap`). In the six 1-60s, with all of it, the only work steps shown above 2 have
  nothing left to do: their items dropped on the way from mobs within it (Everything Counts
  In Large Amounts, 55, at 51, its fragment from a Nethergarde Analyst). Measured with the
  mobs round objects and the preference below (2026-12-21, `out/dataset.ron`): the six
  1-60s 4.7% slower (606.3 hours to 634.7; Dwarf Paladin and Undead Mage +2.9%, Orc Rogue
  and Tauren Hunter +6.4%); before, the Dwarf Paladin worked about 50 quests 3 or more above
  (A Donation of Silk, 60, at 50; Banner of the Fallen's Headsplitter, 15 to 17, at 14). The baseline's Human Warrior 1-10 is 8 minutes slower (8474 s, 36 quests, not
  38), the Tauren Druid 1-6 and the Druid/Rogue 6-12 quicker (3108 s and 14569 s, not 3196
  and 15739), and the Druid/Rogue 1-12 meets at 10, not 6 (29105 s, not 23235): no
  meeting is safe in either, and the least dangerous ([groups.md](groups.md#starting-apart)) is now the
  later one.
- Quests whose difficulty is above the character's level count as less worth doing: their
  efficiency is multiplied by `above_level_factor` (0.8) per level above, when picking them
  up and when doing them. So the planner prefers same-level and lower quests and leaves
  higher ones until it has caught up. Those below count for a little more: half as much a
  level, up to `PREFERRED_BELOW` (2) levels (×1.1 at one below, ×1.2 at two or more with
  the default 0.8; nothing either way at 1).
- **Kill quests or collect quests.** The simulation already costs each for a group: kill
  credit is shared, but everyone needs their own items, so a pair finishes 10 kills in about
  half the time and 10 drops no sooner than alone. `collect_factor` (1 by default) weighs a
  quest with items still to collect, dropped or looted (not bought), on top of that, for what
  the simulation can't see: drop rates that are guesses (about 4,300 of them in the current
  import), bad luck, a crowded camp. A quest counts in full once nobody has items left to
  collect for it. It doesn't avoid such quests, though, so the web page doesn't offer it (it
  had "Prefer kill quests", Default / Mild / Strong, for a day). The Night Elf Hunter 1-60
  turned in about 45% quests with items to collect at 1, 0.85 and 0.7 alike, alone and with
  a Warrior: with no grinding planned, the route needs nearly every quest worth doing to
  reach 60, so a lower worth only moves them later. It moved the predicted time a few
  percent either way (alone 132:17, 127:22, 125:57; the pair 164:35 at 1, 168:29 at 0.7):
  the greedy route is sensitive to an early pick. Worth offering again once grinding is
  an alternative to a quest (it is only the fallback so far).
- Quests 10 or more levels below the character are left out: they give half XP on Forever,
  in a zone the character has left behind. Dropping this was compared on 2026-12-02 and
  left out; grinding is the fallback when a route runs dry
  ([grinding as the fallback](#grinding-as-the-fallback)).
- Dungeon quests only for a planned dungeon (see [Dungeons](#dungeons)): its block's quests,
  and before the block its quests and their chains within the level window; raid quests
  never.
- Group quests (elite ones) are planned for groups of 2 or more; `group_quests` turns them
  on alone too (`Some(true)`) or off for a group (`Some(false)`). The web page's "Group
  quests" box follows the group's size until it's clicked. A group quest is only for a group
  whose lowest character is at its level (`group::elite_above`: its difficulty, less
  `max_levels_above`): never through the window's stretch or finishing a zone, and one in the
  log, from an older guide, waits there until then (`Planner::workable`), as moves and
  rebuilt visits do too. A dungeon's elite quests, for a ticked dungeon, aren't held. The model
  can't see danger: a tester's pair at 43 were sent to Gorlash, a level 47 elite giant, for The
  Captain's Chest, taken at 43 through the stretched window (2026-12-20). Re-planned from their
  snapshots to 50, the guide works five group quests 1 to 4 levels above without the rule, none
  with it, and the model has it 25 minutes quicker (18:59:06 against 19:23:45).
- `skip` lists quests never to plan, for re-planning adjustments.

### Travel costs

`travel_cost` (`TravelCost`, `travel_cost.rs`) makes travel count for more than its time when
quests and trips are judged by XP per second, everywhere the planner judges them (picking up,
on the way, moving on). By default a step into another zone counts 2 minutes more, nothing
else (see below); `TravelCost::none()` counts travel as its time alone. Simulated times don't
change: only which quests look worth it, and so which the route takes; the improvement pass
then orders those for the real time.

- `factor`: every second travelled counts as this many.
- `double_at`: long trips count for more than their time. A step's `t` seconds of travel
  count `t × (1 + t / double_at)`, twice their time at `double_at`.
- `zone_change`: a step that ends in another zone counts this many seconds more.
- `ride`: each flight, boat or zeppelin counts this many seconds more.

The player: "My intuition says that we are travelling too much." Compared on 2026-12-03 with
`crates/planner/tests/travel_costs.rs`. It plans the six 1-60 plans in `plans/long/` (a solo
character from each starting area) under each setting, with the navigation dataset, and writes
`out/travel-costs.md` (`WGM_REPORT` for another name; `WGM_PLAN_DIR=plans` for the short plans,
leaving out groups that start apart or after others). Besides time and travel it counts zone
changes, returns to a zone and to a camp, and work stays ([the zone
sweep](#zone-by-zone-the-zone-sweep)), with each variant's stays listed per plan. Findings:

- **The intuition is right about the predictions.** Travel is about half of every route's
  predicted time (47-58%). A route changes zone 320 to 410 times, and nearly 9 in 10 of those
  changes go back into a zone it was in before.
- **Weighing travel more barely changes that.** Over the five plans that reached 60 then, the
  mild settings did best:
  - zone +2 minutes: 1.1% less time, 3.6% less travel, 10% fewer zone changes;
  - long trips twice their time at 10 minutes: 0.4% less time, 6% less travel.

  Each plan moved a few percent either way. A flight or boat at +1 minute, wider "nearby"
  reaches and a lower bar for quests (45% of grinding, not 60%) made no gain.
- **Stronger settings break routes.** Travel ×1.5 or ×2, long trips twice at 5 minutes, and
  zone +5 minutes ran dry around level 30 on two or three plans each. Quests that no longer
  look worth the trip are left, and with no grinding planned nothing else gives XP. Where they
  did reach 60 they were 2-8% slower.
- **Why:** with quests the only XP, a route has to do nearly every quest in its level window
  (850 to 900 of them) to reach 60, so a cost on travel can only reorder them. Travel would
  come down by trading far-off quests for grinding close by. That needs
  [grinding as the fallback](#grinding-as-the-fallback) first (built since, the same day);
  then this comparison is worth running again.
- **The Orc Rogue 1-60 ran dry** then, stopping at level 31 after 38 hours (`NothingToDo`),
  the first case for the grinding fallback (it reaches 60 since). Five of the settings got it
  to 60, in 115 to 123 hours: which quests the route took before 30 decides whether it runs
  dry.

**The default: zone +2 minutes.** The player: "If we can cut the number of zone transfers and
keep the same time it's still worth it in my eyes. Staying in a zone for longer feels better
even if it's not faster". So the zone cost was compared again, at 1 to 4 minutes and with long
trips at 10 minutes. Over the five plans that reach 60 with and without it:

| Zone cost | Time | Zone changes |
|---|---:|---:|
| none | 585:34 | 1755 |
| +1 min | +0.2% | −5% |
| +2 min | −1.1% | −10% |
| +3 min (the Undead Mage ran dry at 31: four plans) | +1.2% | −9% |
| +4 min | +1.9% | −13% |

At +2 minutes every plan reached what it did before (the Orc Rogue still runs dry at 31), and
the route changes zone a tenth less often: Human Warrior 369 → 329 times, Undead Mage 412 →
353. Each plan moved between −2.6% and +0.9% in time. +4 minutes cut a little more but cost
time; adding long trips at 10 minutes to +2 cut zone changes further (−13% on the three plans
it finished) but made two more plans run dry near 30, so it waits for grinding.
Since 2026-12-03 the default is +2 minutes.

### Timed quests

A timed quest is accepted only when a trial of accept, objectives and turn-in, with nothing in
between, fits its limit. After accepting, the planner does exactly that: no other quests, no
training. Guides mark the accept step "(timed: 10 min, go straight there)".

Re-planning from a snapshot can start with a timed quest already in the log. The planner
deals with it first: it finishes the quest if the time left allows, and abandons it
otherwise, so a clock that runs out can't block the rest of the plan.

A delivery whose item spoils is a timed quest too, with the item's time as its limit
([data-sources.md](data-sources.md#items-that-spoil)): Apothecary Zamah's Rendered Spores last
45 minutes. Until 2027-01-01 nothing said so, and Horde 1-60s carried them from the Barrens for
14 to 19 hours.

### Items that spoil

What a quest collects may spoil as well: the Undamaged Venom Sac is gone 30 minutes after it is
looted (the player: "Keep in mind that the venom sac is timed"). Its quest can be accepted and
left for later like any other; the clock starts when the item is looted
(`MemberState::spoiling`, [simulation.md](simulation.md)). From then on, before each step that
isn't about that quest (`Planner::spoils_during`), the planner checks that it could still be
handed in after the step within **half** the item's time (`Spoiling::latest`): fights and trips
take longer in game than planned. If not, the hand-in comes first, straight there, with nothing
picked up on the way; a pickup or an errand passed on the way that would take too long is left.
A hand-in that goes straight there may take all the item's time. When even that is too late the
quest is abandoned, so its clock can't block the plan.

### Steps of a quest

A step of another quest (`Quest::parent`: Witch Doctor Unbagwa's Stranglethorn Fever, whose
Gorilla Fangs summon Mokk the Savage for Fin Fizracket's) is never offered on its own, nor as an
errand. Working the quest it is a step of takes, works and hands in each step not handed in
yet, then works the quest (`Planner::steps_first`): when the planner applies `Complete`, and in
every trial that judges the quest, so it is weighed with its steps' time. Guides show the steps
as quests of their own, before the quest's work.

The improvement pass doesn't know they belong together: it can't drop a quest without its
steps, nor a step without its quest, as either leaves a step the simulator refuses.

### Professions

Professions aren't planned (the player, 2026-11-30: "they add barely any exp and can be
completed as a side-thing that doesn't need a plan"). A quest that needs one (QuestieDB's
skill requirement, as every Camping 101 quest but Cooking's has) is never taken, and the
route never visits a profession trainer. The planner once learned chosen professions
at trainers, picked starter books (A Humble Task's Mining for Dummies) and raised skills for
Camping 101 recipes; that went in one change.

### Quests asking for a standing

A quest that asks for a standing (`Requirements::min_standing`, `max_standing`, or a
reputation objective, `reach_standing`) is taken only when the character has it already: the
planner earns reputation only to open a way (Timbermaw Hold's tunnels, `Step::Earn`), never for
a quest. The simulator knows the standing with the factions followed (`Dataset::reputations`:
Timbermaw Hold and Barkskin Burrow, both Hostile at the start); any other counts as Neutral, and
the import names quests that gets wrong
([data-sources.md](data-sources.md#reputation)). So Magram Alliance and Gelkis Alliance in Desolace (Friendly with
the Magram or the Gelkis, a grind of centaur kills) and the quests after them are never planned
(the player, 2026-12-07: "This plan wants me to do Magram Alliance, but it requires rep"), nor
Timbermaw Hold's Runecloth (Friendly). Before, the reputation objective was lost at import, and
an Undead Paladin and Mage at 32 were sent to Warug and on to Broken Tears.

One already in the log, short of the standing it asks to reach, is abandoned at the start,
as skipped quests are, when nothing in the data gives that faction's standing. The same
pair, still carrying Magram Alliance from that older guide, got a plan to 37 of 20,000 steps
of doing it, each taking no time (the player, 2026-12-08: "Something is very wrong with the
8081 instance"): `Complete` had no objectives to work and succeeded doing nothing. It now
fails, and so does any `Complete` that leaves its quest undone.

### Class quests

`class_quests` (on by default) makes class quests, those for one class only, always worth
doing, for the abilities they teach rather than their XP: a druid's bear form chain gives 715
XP for a trip to Moonglade. RestedXP's guides do them too. It costs the Night Elf Priest 1-10
eleven minutes (two more quests), and starts the bear form chain in the Tauren Druid and Orc
Rogue's 6-12. Off, class quests are judged on XP like any other.

A breadcrumb, a class quest with nothing to do and no item to give, is worth what it opens:
always worth doing only once one of the quests it opens (`World::follow_ups`) is within the
level window of someone of its class. Until then it is judged on its XP. Journey to the
Marsh, from a mage's trainer at 30, only sends the mage to Dustwallow Marsh for the level 38
to 40 Mage's Wand quests. An Undead Paladin and Mage at 31 were sent there for its 285 XP
(the player: "is that really worth it? Just to hand in a breadcrumb?"); it now waits until
the route passes Tabetha or the wand's quests are in reach.

### Class training

Training gives no XP, so it can't win on XP per second; the simulator models what it is for
instead, and the planner trains by rule:

- New ranks unlock at the time model's `first_rank_level` (4) and every `rank_every` (2)
  levels after, as in Classic **(verify for Forever)**.
- **Untrained is slower** (`TimeModel::untrained_per_rank`): a character's kill time grows by
  5% for each rank it has reached but not trained, counting at most 4 **(verify)**. So a route
  that trains late pays for it.
- **On the way:** before every trip, if ranks are due and the run passes a class trainer for
  that character's class and faction (at most `on_the_way_yards`, 40, off the path), the
  planner trains there on the way.
- **Right here:** after every step, if ranks are due and such a trainer is within
  `here_seconds` (20 s), it trains there; in a group, each class at its own trainer when that
  is right here too. Until 2026-11-28 only the nearest trainer counted: an Undead Mage trained
  with Cain Firesong in Brill while the Paladin, due too, left Shari Stilwell 40 yards away
  and trained 12 minutes later at the Bulwark.
- **Starting areas' trainers stop at 6** (`Npc::trains_up_to`, from
  `data/forever/trainers.ron`; see [data-sources.md](data-sources.md#trainers-that-stop-at-a-level)):
  training there teaches the spells up to 6, and the planner stops at one, here or on the way,
  only for ranks it teaches. Until 2026-12-16 every trainer taught every level: an Orc Hunter
  1-20 flew from the Crossroads to Ratchet at 16 and ran to Jen'shan in the Valley of
  Trials; it now flies to Orgrimmar and trains with Xor'juul, and gets to 20 in 10:39:49
  instead of 10:56:41 (QuestieDB 1.1.13 both; on 1.1.15 it trains with Thotar in Razor
  Hill). The short plans in `plans/` train in towns already: unchanged.
- **A trip when overdue** (`train_trip_ranks`, 2): once someone has two ranks due, the route
  hasn't passed a trainer of their class for a whole rank. Once local work is done, it goes
  to the nearest one that teaches them those ranks, hearthing first when that saves at least 3 minutes
  (`hearth_min_saving_seconds`). 0 turns trips off. Until
  2026-11-28 training was never a trip; a Tauren Druid levelling in Durotar with an Orc Rogue
  never trained.
- **Effect:** the 1-10 plans move by a minute or two and train as ranks come due;
  the Night Elf Hunter 1-60: 113:23 becomes 114:38 (+1%), training 20 times instead of 14, at least every 4 levels (the longest trip 10½ minutes).
- `train: false` turns it off.

### Flight paths

When the character learns flight points as it goes (`flights: Known([...])` in the settings,
the default for plans and the web app; a new character knows its home city's), the planner gets a flight path (`Step::FlightPath`)
the way it trains, and as an errand too, since a flight path pays off later:

- **On the way:** a flight master at most `on_the_way_yards` off the path about to be run.
- **Right here:** after every step, a flight master within `here_seconds`.
- **Errand:** once local work is done, a flight master within `flight_detour_seconds` (60 s).

Errands on the way (training, flight paths and binding the hearthstone at hubs) are done in
the order the path passes them, including the runs before and after a flight.
The improvement pass keeps the flight paths got before the target, as it keeps training.
`flights: All` (every flight point known from the start) and `None` are still there.

Trainers are filtered by faction using QuestieDB's `friendlyToFaction`, stored on each NPC as
`friendly_to`.

### The Auction House

What quests in the log need from the Auction House (`Simulator::to_buy`;
[what is bought there](simulation.md#the-auction-house)) is an errand (`Step::Auction`), as a
flight path is:

- **On the way:** an auctioneer at most `on_the_way_yards` off the path about to be run.
- **Right here:** after every step, an auctioneer within `here_seconds`.
- **Errand:** once local work is done, one within `auction_detour_seconds` (90 s, about across
  a city).

Further away there is no trip for it alone: buying is part of the quest's own work, and the
quest is judged with it. Visits with nothing left to buy, or only for quests the route never
hands in, are dropped at the end (`drop_unused_purchases`).

Over the six 1-60s (`plans/long`, 2026-12-30, without navigation graphs), against `Never`:

| Setting | Time to 60 | Purchase steps |
|---|---|---|
| `Rare` | 0.0% on average (-1.5% to +2.3%, within one plan's luck) | 1 to 3 a route |
| `Quicker` | -1.4% on average over three (Human Warrior, Night Elf Hunter, Orc Rogue) | 5 to 10 a route |

`Rare` is the default: it opens quests rather than saving time. `Quicker` looks better than it
is, since some of the quests it buys for have a count of 1 where their text gives no number (the
cloth donations), and it spends gold the planner doesn't count.

### Properties

- **Starts from any `State`:** re-planning from a snapshot is the same call.
- **Valid routes:** every planned route replays exactly in the simulator.
- **Speed:** a 1–10 route plans in 2 to 4 s natively, most of it the improvement pass; 1-60
  in about 3 minutes.
- **Quality** is recorded in `plans/baseline.ron` and checked by
  `crates/planner/tests/real_plans.rs` (see CLAUDE.md). The baseline on 2026-12-03 (on the
  dataset without navigation graphs):
  - Human Warrior 1-10: 2:18:30 with 35 quests, training at 4, 6 and 8.
  - Tauren Hunter 1-10: 2:55:52 with 29 quests, training at 4, 6 and 9.
  - Night Elf Priest 1-10: 2:24:06 with 34 quests, training at 4, 7 and 8.
  - Orc Rogue 1-6 and Tauren Druid 1-6: 43:22 and 47:13.
  - The Tauren Druid and Orc Rogue together: 6-12 in 4:58:56, and 1-12 starting apart in
    8:05:41 (see [groups.md](groups.md)).
  - All are slower than players manage (the Northshire reference route is too); the time
    model's defaults are still **(verify)**.

### Improvement pass

The greedy planner never revisits a choice, and small changes to its thresholds fix one spot
and break another. So the finished route gets an improvement pass (`improve.rs`, the "trip
move" operator from the design below):

- Move each step, or block of up to 3 steps, up to `improve_window` (12) places earlier or
  later.
- **Long moves:** an accept whose step takes 30 s or more is tried at the route's earlier
  visits to its giver (within `here_seconds` of running), the three earliest beyond the short
  moves' window. The quest is then carried until the route does its objectives where it did.
  Failing that, it is tried later, beyond the window: at the first twelve steps that start near
  the giver or whose run passes it (around a town, many runs pass the same giver before the one
  the accept belongs on) (at most `on_the_way_yards` off), along the route the
  simulator takes: out of a mesa by its ramp, which a straight line between the two ends can
  miss by hundreds of yards. A giver further off than the route could reach (its travel time at
  the fastest running speed) is ruled out without asking for the route; not twice the straight
  line, which ruled out Antur Fallow: down Camp Narache's ramp to Bloodhoof is 2.6 times as
  long. Without that, an accept
  that an earlier move pulled back onto a detour stayed there once later moves made the
  original spot better again (found on real terrain: A Task Unfinished pulled off the run from
  Camp Narache to Bloodhoof, 21 s worse).
- Replay the changed route in the simulator. Keep the move if the route reaches the target
  level at least a second sooner. Routes that fail a step, train before a new rank, put
  anything between a timed quest's accept and turn-in (other than abandoning it), hand in
  something that spoils past half its time with other steps since it was looted, or do a
  quest's objectives above the level window at a lower level than the planner accepted it at,
  or ever more than `MAX_ABOVE` (2) above, are rejected. Accepting early is allowed: the quest
  is only carried (the quest log's 40 slots on Forever still apply). The cap is needed on its
  own: an accept moved earlier is the level the next pass counts it accepted at, so pass by
  pass the work followed it down (in the Dwarf Paladin 1-60, A Donation of Silk, level 60,
  was worked at 50 and A Revenge So Sweet, 58, at 55).
- **Returns to a camp** (`improve/revisits.rs`, since 2026-12-11): judging a move or a
  rebuild, each time the route comes back to work at a camp it worked at and left counts
  `revisit_seconds` (120 s) more. The times in the guide don't change. A step's work
  within 150 yards of a camp worked before is a return when a step since ended more than
  300 yards from it; the steps after it there are the same visit. A route coming back
  fewer times is kept up to 120 s slower for each return fewer, and one coming back more
  must be that much faster. The count comes before the replay, from where each step
  ended and which camps it worked on the current route (a hearth ends at the bind, a step
  alone leaves the group where it was). The player, of the five Orc Warlocks' guide: "I
  was asked to kill Halicore and Frizzle, going in and out of this place kills a lot of
  lizards. A couple of steps later I get the quest to kill lizards again for thunder
  organs. This is higly inefficient". There the visit merged was 7 minutes slower in the
  simulator, which didn't count the lizards fought on the way
  ([simulation.md](simulation.md#fights-on-the-way)); with them counted it is faster by
  itself: the guide does the organs with Fizzle on the way, once, and reaches 20 in
  14:30:31, not 14:42:38. `planner::camp_returns` counts a route's returns from its
  reports; `wgm plan` prints it. On the Night Elf Hunter 1-60 (2026-12-11): 122 returns
  with neither fights nor the weight, 114 with fights, 95 with both, 39 minutes slower
  than fights alone (0.6%). The weight is a preference the size of one more fight or
  two; the fights are what make a single visit faster. Its candidates may also stay
  that much behind the current route before the replay's cut-offs drop them. A move is
  kept only when the route's score (its time, and 120 s for each return) goes down
  counted again on the route as replayed: a moved step can end somewhere else, so the
  count before the replay can be off, and moves kept on such counts undid each other
  for ever (the Night Elf Priest 1-10 never finished planning until that check).
- **Hand in and pick up when passing, last** (`hand_in_early`, then `pick_up_early`), as the
  player does: "If I will be doing the quest in the future and can pick it up, I should", as
  long as the log has room, and "You should not go far out of your way to do this". Each
  hand-in of a finished quest goes back to the first of the route's earlier stays within 60
  yards of its ender (the three earliest) where everyone handing it in has it done. Then each
  accept goes back to the first earlier stay within 60 yards of its giver where everyone who
  takes it could already accept it, with room in their logs (40 on Forever) at every step to
  where it was. A move stays when the route is still valid and reaches the target at most
  10 s later: these seldom save time, they save a trip back or a chance missed. Hand-ins go
  first, so a follow-up they put on offer is picked up right there. The Undead pair's guide
  took The Decrepit Ferry at 16 from High Executor Hadrec, though it was on offer at 14 when
  they handed The Dead Fields in to him, and held Dalar's Analysis 23 minutes though Dalar
  stood a few yards from its giver. A replay back on the route (its quests in any order) is
  done there: the rest plays out the same. Within a stay, the step goes where the route is
  fastest: before any of the stay's steps, or before the step that arrives, so the way in
  passes the NPC first. Until 2026-11-30 it always went before the stay's first step, so
  several moved to one stay came in the reverse of the order they were moved in, whatever the
  walking: flying to Zoram'gar for Naga at the Zoram Strand, the pair's guide went to Marukai on
  the platform, down the stairs to Karang Amakkar (passed on the way up), and back up to
  Mitsuwa.
- **Errands stay before the target.** Training, flight paths and abandoning give no XP, so
  the time to the target alone would always push them past it, where they are cut. Moves that
  leave one behind the target, or reach the target having trained or got fewer flight paths
  than the current route, are rejected. Training done right at the level-up that reaches the target
  stays with the route.
- After the moved steps, a candidate is dropped as soon as it is 30 s behind the current
  route at the same step, or as soon as it is back on the current route without being ahead:
  the same place, level, XP, quests and progress, training and flight points,
  whatever the time. The rest would play out the same, shifted. Killed spawns aren't compared,
  so this is an estimate, and it only ever rejects: a move that looks better replays to the
  end. Candidates replay about 15 steps on average. Inside the moved steps only the route's
  total time is checked.
- After each kept move the steps past the target are cut, so the route always replays to the
  end. The target counts once everyone is together: a route that reaches it on an errand alone
  waits for the way back, one that ends with someone away is refused, and the cut keeps the way
  back ([groups.md](groups.md#errands-alone)). `Plan::improved_by` says how much the pass saved; `None` means it was off, or (a bug)
  its route didn't replay and the greedy route was kept. `wgm plan` prints it.
- Repeat for up to `improve_passes` (3) passes.
- **Errands alone where the group goes next are done together**, once the whole route is
  done (`fold_errands_alone`, before the pickups below): a character's hand-ins, pick-ups,
  training and flight paths on a run of steps alone, within `DETOUR_YARDS` of where the
  group's next work begins, move to right before that work, and the way back goes when
  nothing else was done away. Kept when the route replays, ends no later and reaches the
  target if it did. See [groups.md](groups.md#errands-alone).
- **Pickups never handed in are dropped**, once the whole route is done
  (`drop_unused_accepts`, with `drop_unused_binds`): the accept of a quest the route doesn't
  hand in before it ends, with that quest's work and abandoning after it. Pickups moved early
  and quests carried for later leave such accepts when the route reaches the target before
  their work. The player, of five Orc Warlocks' guide to 20 that took Southsea Freebooters at
  Ratchet: "This guide picks up quests you never do" (1:02:15 without it, not 1:02:43).
  All of them go at once when the route still replays and reaches the target; else one
  quest at a time, each kept when it doesn't. An accept a later step needs stays (a quest
  whose steps are offered only while it is in the log), and so does work whose kills the
  route needs for the target: the guide then works a quest it doesn't hand in. On the
  baseline (2026-12-12) six plans lost one to six such steps: a few seconds each, 2:17 on
  the Druid/Rogue 1-12, and the Orc Rogue 1-6 5 s slower without its one. The Tauren
  Druid 1-6 no longer takes Attack on Camp Narache (46:11, not 46:48), and the Druid/Rogue
  6-12, starting from that 1-6 without it in the log, plans another way from its first
  steps: 4:24:24, not 5:05:27, with 148 mobs fought on the way instead of 263.
- **Never over the cap after planning:** the planner never works a quest more than
  `MAX_ABOVE` above, but the three passes above and the one below replay the route, and the
  XP they change moves the level a later step comes at. Each keeps no change that adds a step
  working a quest more than 2 above by the replay's levels (`over_the_cap`; steps with nothing
  left don't count). In a Dwarf Paladin 1-60, What the Flux? (level 50), planned at 48, came
  at 47 (99%) after one.
- **Work done by an earlier step comes right after it**, last of all (`move_done_work`): a
  quest's work step with nothing left to do (no time, camp or kills on the way: earlier
  steps' kills and loot did it all, `MemberReport::finished`) moves to right after the step
  that finished the last of its objectives. Costing nothing anywhere, the improvement pass
  can leave it anywhere before its hand-in. Kept when the route replays, ends no later and
  reaches no lower a level. The player, of Unfriendly Competition's Eastsea pirates, all
  killed while looting Smuggler's Paradise's goods from them, its step after the hand-ins:
  "it's super strange to do one quest in a camp, go hand something in, then go back to the
  same camp even though you had the other quest in the log already". The RestedXP guide
  lists such objectives in the step that finishes them (see [Output](#output)).

It fixes things like walking to the next village and back for turn-ins that could have been
done before leaving. It saves about 8 to 14 minutes on the 1–10 routes (the baseline's
`improved_by`), and 15¼ hours on the Night Elf Hunter 1-60. Kept moves replay only from the
moved step on. (Before fights on the way counted, 2026-12-11, it saved 18 to 26 minutes on
the 1-10s: their first routes needed more quests.)

**Late pickups, measured (Night Elf Hunter 1-60):** of the accepts the route could have taken
at an earlier visit to the giver, 54 cost a trip of over a minute. Only 4 of those (10
minutes) are real detours out to the giver and back; 17 are on the way to what comes next,
and 33 are the first stop in a new zone, where the route goes for the objectives anyway. So
picking quests up earlier has little left to gain on this route.

### Rebuilding visits

Moves change a step, or a block of up to three, at a time. A trip back to a zone for work left
there survives them: taking any one of its quests elsewhere still leaves the others needing the
trip, so no single move is faster. Rebuilding visits (`improve/rebuild.rs`, `rebuild_passes`,
one pass by default since 2026-12-08) is the first piece of the large neighbourhood search
planned below ([ALNS](#improvement-alns-adaptive-large-neighbourhood-search)): take a part of
the route out (destroy), put it back another way (repair), keep it if the replay is faster.

- **Visits:** runs of consecutive steps that end in one zone, with quest work in them. Every
  such run in a zone the segment works in on two or more of them is rebuilt in turn, earliest
  first; after a kept rebuild the visits are counted again.
- **Town visits** (`rebuild_towns`, on by default since 2026-12-21): within one zone too, runs
  of consecutive accepts and hand-ins each ending within 150 yards of where the run's first
  ends, at a town the route stands at again on another such run, having gone more than 300
  yards away in between. Rebuilt like a zone's visit, earliest first among them: what the
  visit takes and hands in comes out with all its steps, and the repair can put it into the
  other visit. A route that walks back to Razor Hill for one hand-in, or out from it for one
  quest, makes the trip each time; RestedXP's guides take and hand in what a town has in one
  visit and come back once the work around it is done (see
  [RestedXP's guides timed](#restedxps-guides-timed)). Measured with the simulator's camp fix
  of the same day: the Orc Rogue 1-60 reaches 60 in 101:58:43 against 103:23:29 without town
  visits (1.4% faster), with 37 visits to Stranglethorn's towns against 39 and 55% of its
  hand-ins there in visits of three or more against 45%; the short plans of `plans/` were
  0.9% faster in all before the camp fix. Orc 1-12: 3:44:40 → 3:41:38.
- **Camp visits** (`rebuild_camps`, on by default since 2027-01-01): runs of consecutive
  objectives steps working within 150 yards of each other, at a camp the route works at again
  on another such run, having gone more than 300 yards away in between (the returns
  `revisit_seconds` weighs). One quest's work moved to the other visit alone leaves its
  hand-in, and the walk for it, where it was, so no move finds it: Stoley's Shipment, in the
  Southsea pirates' camp, was fetched and handed in first, then the route went back for the
  pirates' hats. Four minutes of the pair's plan to 52 (see [Before the
  killing](#before-the-killing)); the six 1-60s are as fast with it as without (626:57 in all
  against 626:39).
- **Destroy:** every step of every quest accepted, worked or handed in on the visit comes out,
  wherever in the route it is. Not quests done alone or abandoned, timed quests, quests done in
  a dungeon run, or a quest's steps offered only while another is in the log
  ([`Quest::parent`](../crates/model/src/quest.rs)). Other steps (training, flight paths,
  hearths) stay.
- **Repair, by cheapest insertion:** the quests go back one at a time, in the order the route
  first had them. Each step goes into a gap between two steps: next to a step that ends in its
  own zone or within 500 yards of where it ends, or where the visit was. Of all the ways that
  keep a quest's steps in order, the one whose detours add up to the least travel: from where
  the step before the gap ends to where this one's work begins, and on from where it ends to
  where the next one's begins, less the way between those two (a hearth after the gap goes
  from anywhere; a step after another of its quest's in the same gap goes on from where that
  one ends). A small dynamic programme over the gaps finds it. A step may always go back
  where it was, near anything or not: Halikor's Hoof, handed in at Orgrimmar with the two
  quests taken out with it, had nothing left near it there and went back at the start
  (until 2026-12-11), with its kill. It is an estimate: the work's
  own walking, and where it begins, are what the current route had there
  (`StepReport::began`). Measured from where steps ended, as before 2026-12-08, a quest's
  work looked free wherever the route stood where it ends: Fizzwick's escort, from the abbey
  to the farm, went in while at the farm, with the walk back to the abbey for it unseen. Steps keep to what the route allows: the accept after the hand-ins
  it needs, at the quest's minimum level, with room in the log for the longer carry; the
  objectives within the level window as moves are (not at a lower level than the planner took
  them on when above it, never more than `MAX_ABOVE` above); the hand-in before any accept that needs it, with room in the log;
  nothing while someone is away alone or a timed quest is running; and where another segment
  follows, nothing past where the route reaches the segment's target (cut there, the next
  segment would have to come back for it). At the end of the route, work past the target isn't
  needed, and leaving it out is fine.
- **Levels follow the XP:** a quest taken out takes its XP from every step after it, and put
  back it gives it there. Levels at a gap are the current route's, with the quests put back
  already where they now are and the one going back taken out. A step that brings XP (the
  objectives' kills, the hand-in) goes no later past a step that needs it: an accept its
  quest's minimum level, objectives the level window, training a level reached.
- **Chains and shared work:** a hand-in goes before the first accept that needs it, down a chain
  of the quests taken out (put back late, a quest would leave its follow-up no place). A quest
  whose work another step did (another quest's kills, or ones on the way) is accepted before
  that step and handed in after it.
- **Hearths:** taking work out between two hearths brings the second one sooner, maybe before
  the stone is ready. Such a hearth is dropped, and the route walks.
- **Accept:** the rebuilt route replays in the simulator like a move, with the same checks,
  and is kept when it reaches the target at least a second sooner. Unlike a move, it
  replays to the end: a move's replay stops once it is more than 30 s behind the current
  route past the steps that changed, but a rebuild moves XP and levels, which play out over
  the rest of the route. Of the rebuilds that cut-off dropped over three 1-60s, one in eleven
  (31 of 343) reached the target sooner after all, 69 minutes in all. When a hearth was
  dropped, the replay is a step shorter: it is compared with the current route step for
  step from there on (before 2026-12-08 it was compared one step off, and 7 of those 31 were
  dropped for that alone).
- After a pass that kept a rebuild, the short and long moves run once more, over the steps put
  back: the Night Elf Priest 1-10 is 2¼ minutes faster for it (3½ minutes in all, not 1½). Progress
  reports it all as one more improving pass.
- It runs inside each segment only: a trip back across a segment's end stays.

Measured on 2026-12-08 over the six 1-60s with the navigation graphs (`travel_costs`, the
"no rebuild" and "rebuild x2" variants; the reports are kept as
`out/rebuild-visits-2026-12-08.md` and `out/rebuild-levels-2026-12-08.md`, local). The first
slice had the rules above except the levels, chains, shared work, hearths and the target:

| | Time | Zone changes | Back to a zone | Trips of 5 min or more | Rides |
|---|---:|---:|---:|---:|---:|
| No rebuild | 707:26 | 1721 | 1493 | 953 | 1440 |
| First slice, one pass | 695:56 (-1.6%) | 1644 | 1416 | 897 | 1346 |
| First slice, two passes | 694:54 (-1.8%) | 1617 | 1391 | 891 | 1334 |
| One pass, cut off when behind | 691:04 (-2.3%) | 1629 | 1401 | 871 | 1333 |
| One pass, replayed to the end | 688:20 (-2.7%) | 1598 | 1371 | 849 | 1288 |
| One pass, travel to where work begins (default) | 687:47 (-2.8%) | 1594 | 1367 | 832 | 1302 |

With the cut-off, every plan is faster than without rebuilding: the Tauren Hunter by 47
minutes (0.7%), the Night Elf Hunter by 6 h 58 min (5.4%). Against the first slice, the Dwarf Paladin is a minute
slower and the others 18 minutes to 2 h 36 min faster. Replayed to the end, every plan is
still faster than without rebuilding, the Undead Mage by 41 minutes (0.7%), the Night Elf
Hunter by 8 h 22 min (6.5%). Against the cut-off, five plans are 12 minutes (Orc Rogue) to
1 h 24 min (Night Elf Hunter) faster and the Undead Mage 1 h 4 min slower (a faster segment
can leave the next a worse start, as with a second pass below).

With travel measured to where each step's work begins: 33 minutes faster in all, with 3 h 18
min less travel. Four plans are 4 minutes (Dwarf Paladin) to 2 h 6 min (Undead Mage) faster,
the Night Elf Hunter 39 minutes and the Tauren Hunter 2 h 44 min slower. The Tauren Hunter is
ahead at every level to 59 (33 minutes at 59), then takes 8 h 28 min to 60 against 5 h 11
min: the quests the route before still had at 59 were done sooner, and what is left is slow
(Siphoned Ephemeral Essence, 1 h 46 min for 7,260 XP). It is now 1% slower than without
rebuilding; the other five are 2.4% to 6.0% faster.

Most of the first slice's rebuilds failed on levels. Over three of the plans (the Night Elf
Hunter, Orc Rogue and Undead Mage) it kept 59 of 718 tried; 195 failed because XP moved later
left a step short of a level it needed (an accept too low, objectives below the window,
training not due), and 70 on a hearth not ready. With the levels and the hearths, 95 of 1,064
are kept and 37 fail on levels, one on a hearth (more are tried as the routes get faster).
Work put past the target made the Undead Mage 1-60 1 h 7 min slower than the first slice
(each segment starts where the one before ended: work cut from one is left to the next); kept
before it where another segment follows, the plan is 23 minutes faster. A second try for a visit that put work back where
the visit was, with that place shut, was kept once in 346 and left out.

A second pass made the first slice's Tauren Hunter 17 minutes slower than without rebuilding
(a faster segment can leave the next a worse start), so the default is one. Of the short
plans, only the Night Elf Priest 1-10 changes, as with the first slice: 2:37:47 to 2:34:10, one
quest fewer, left past level 10. With work kept before the target there too, it lost that.

Planning takes longer: the Night Elf Hunter 1-60 alone, in a fresh process, 8 min 27 s
without rebuilding and 10 min 11 s to 11 min 25 s with, over four runs (the same plan varies
that much from run to run). Timed inside, the rebuilding took 15 s (half of it replaying up
to the hearths that might come too soon) and the moves run again after it 33 s. Replayed to
the end, it took 13 min 9 s (one run), and the six 1-60s 4,458 s on three threads against 3,633
s and 3,949 s in two runs with the cut-off. With travel to where work begins, 4,042 s.

### Known limits

- Grinding only as the fallback, where no quest is left anywhere
  ([grinding as the fallback](#grinding-as-the-fallback)), never instead of a far-off
  quest, and one mob's camps at a time, not a camp of mixed mobs. The hearthstone
  is used for trips back to a hub (see [The hearthstone](#the-hearthstone)).
- Flight paths are only got when the route passes or nears a flight master, never as a
  long trip of their own, even when one would pay off later.
- The improvement pass only reorders: moves, and rebuilding visits. Removing or swapping
  quests, beam search and the rest of ALNS (milestone 5) come later.
- The improvement pass orders steps for time alone. Moving an accept or a hand-in to where the
  route is fastest can leave work in a zone for a later visit. Finishing zones, the Human
  Warrior 1-60's greedy route came back to a zone for work left 78 times; after the pass it
  was 118, mostly for hand-ins and for objectives a level above. Rebuilding visits takes some
  back out: over the six 1-60s, trips back into a zone went from 1,493 to 1,401 (2026-12-08).
- Moving on sees only the level window until nothing in it is worth a trip from anywhere. So
  a zone of quests at the character's level across the sea beats one a level above next door:
  the Human Warrior 1-10 sails to Teldrassil at 9 rather than go to Westfall, in the baseline
  (without the navigation graphs; over them it stays in Elwynn Forest). Letting moving
  on by zones see quests up to `zone_stretch` above the window too, judged with
  `above_level_factor`, was tried on 2026-12-06 and left out. It kept the Human Warrior in
  Elwynn Forest (2:28 to 10) and made the baseline's short plans 4% faster than without it.
  But the six 1-60s took 1.5% longer without the navigation dataset, with 6% more zone
  changes.

### Loopholes the planner found

The planner is good at finding data errors that make quests look free. Two came up on the
first real run, and both are fixed:

- **"Speak with" objectives:** Questie stores them as creature targets, so the simulator was
  killing quest givers. They are now `Talk` objectives. That went too far at first: Questie
  marks some hostile mobs friendly, so Cutting Teeth's ten Mottled Boars became a chat. Now
  the text decides (see [data-sources.md](data-sources.md#what-questie-lacks-and-how-we-fill-it)).
- **"Use an item on" objectives:** Taming the Beast was a kill, so the guide said "Kill Swoop"
  and counted kill XP. Creature targets Questie marks as interactions are now `UseOn`
  objectives (24: the taming quests, Lazy Peons, Curing the Sick and a few more).
- **Item-started quests:** these were accepted for nothing. Accepting one now obtains the
  starting item first.

Expect more of these. Check any quest that looks too good.

### Plan files and commands

A plan file (`plans/*.ron`) gives the name, the simulator `Settings` (the characters, the main
first, where they start, and how dungeons are run: `dungeon_runs`, minutes at a dungeon) and
`PlanOptions`:

```ron
settings: (
    members: [
        (race: Tauren, class: Hunter, flights: Known([]), start_level: 1),
    ],
    start: (map: 1, x: -2917.58, y: -257.98),
),
```

Every plan and route file is read by a test (`crates/planner/tests/plan_files.rs`), so they
can't fall behind the format. A group's plan can start each character where its own solo plan
ends (`after: ["tauren-druid-1-6.ron", "orc-rogue-1-6.ron"]`, next to it), meeting at the
settings' start; see [groups.md](groups.md#starting-conditions). Or each can start in its own
starting area and the planner picks where and when they meet (`split: Some((starts: [...],
levels: [...]))`); see [groups.md](groups.md#starting-apart).

```
cargo run --release -p cli -- plan --dataset out/dataset.ron --plan plans/human-warrior-1-10.ron --out out/route.ron --guide out/guide.md --restedxp out/WoWGuideMaker_Guide
```

- `--out` writes a route that `wgm simulate` replays.
- `--guide` writes a Markdown guide.
- `--restedxp` writes a RestedXP guide addon; see [Output](#output).
- `--compare data/reference/<run>.ron` prints, for every level, when a reference run reached
  it and when the plan does, and the ratio (see [Reference runs](#reference-runs)).

### Long routes: segments

`segment_levels` in the plan options plans in segments (10 by default: 1-10, 10-20, ...;
0 plans at once). Each segment is planned and improved on its own, starting from the state
the last one ended in, so quests done stay done and quests in the log carry over. Then long
moves run over the whole route, so an accept can go back to a giver passed in an earlier
segment. The result is one route.

Segments plan better routes, not just faster ones: each segment's greedy planning starts from
the improved route before it, so later choices build on better earlier ones. Night Elf Hunter
1-60, measured while event quests were still in the dataset (without them, segments reach
60 in 115:21, and 113:24 with the hearthstone):

| | Planning | To 60 |
|---|---|---|
| Greedy only, at once | 25 s | 132:04 |
| Improved at once | 8½ min | 119:49 |
| 10-level segments, then long moves | 3 min | 112:45 |

`plans/long/` holds such plans, out of the baseline test's way.

**Stopping short:** a plan can end below its target (`Plan::stop`: `NothingToDo`, or
`StepLimit` at `max_steps`). `wgm plan` prints the reason; the web page says "The plan stops at
level N, short of T" with why, and asks for a report when nothing more was found to do
(`web::planning::stopped_short`).

**Progress:** `plan_with_progress` tells a callback how far it has got (`Progress`): the
levels being planned (the segment's), the level the route has reached, the stage (planning,
improving pass N of `improve_passes`, long moves over the whole route) and an estimate of the
whole, 0 to 1. The estimate weights segments by levels, gives greedy planning 10% of a
segment and long moves 5% of the whole; the improvement pass reports each 1% of the route it
has scanned. The web app shows it; `plan` is the same without reports. Reports don't change
the plan.

### Reference runs

`data/reference/` holds real runs' level times (`planner::reference::Reference`: seconds of
/played when each level was reached, with the source and how it was played). They show
whether planned times are plausible, not what they should be:

- `classic-era-ssf-nightelf-hunter.ron`: a Classic Era solo self-found 1-60 speedrun by a good,
  not top, speedrunner (85:21:35), transcribed from the run's split overlay. A floor: a normal
  player is slower. Normal players' times, and our own from Forever, are still wanted.
- `kungen-nightelf-warrior.ron`: KungenTV's Night Elf Warrior, 111 hours to 60 with RestedXP
  and dungeons. Only the total so far: a sane time to aim for.

The planned Night Elf Hunter 1-60 (`plans/long/nightelf-hunter-1-60.ron`) reached 60 in
113:24 before training trips (114:38 with them), 1.33 times the speedrun: 1.5 to 1.8 times it through the 10s and 20s, about 1.4 in
the 50s. The first levels in Shadowglen are 3 to 4 times slower (level 4 at about 30
minutes, the speedrun at 9), though a real Night Elf Priest test run, at a normal pace, was
about as fast as predicted there. It plans in 3 to 5 minutes, with 2,490 steps and 925
quests. (Before event quests were left out it reached 60 in 112:45: the Lunar Festival
elders and Midsummer's fires were cheap XP the real game only has during the events.)

On 2026-12-11, with QuestieDB 1.1.12 and the mobs fought on the way counted
([simulation.md](simulation.md#fights-on-the-way)), it reaches 60 in 117:52, 1.38 times the
speedrun (125:45 the same day without the fights): 1.5 to 1.7 times through the 10s and 20s,
1.45 at 40, 1.34 at 50. Level 4 comes at 21 minutes. It plans in under 4 minutes, with 2,166
steps and 782 quests.

### RestedXP's guides timed

`wgm rxp` (`crates/cli/src/rxp.rs` reads the guides, `rxp_run.rs` follows them) plays
RestedXP's own Forever guides through the simulator for a plan file's character, and prints
how long they take by our model: when each level comes, where the XP came from, the slowest
quests, and what it couldn't follow. `--route` replays our route for the same plan beside it.
`--reports` writes every step's report (time, travel, where it ended, the way run), as `wgm
simulate --reports` does for our route, to set the two side by side step by step or draw them
on a map. Local only: the guides are RestedXP's (the RXPGuides addon's `Guides/forever` for 1-22,
RestedXP's Forever guides for 22-60), read where they are and never committed.

It follows them as the addon does for a fresh character playing alone on Forever:

- **Which guides:** the one the addon picks for the character (`#defaultfor`), then `#next`,
  the first choice that's for the character. `#include` follows the guide, or the part between
  two labels, it names (the Hyjal guide, Riverglades).
- **Which steps:** those whose gates hold (`<< Orc Rogue`), whose tags fit Forever (`#phase`
  up to 5, `#season 0`; not `#som` or `#hardcore`; XP rate 1), and whose conditions hold right
  then (`.xp <N` and `>N`, `.maxlevel`, `.isOnQuest`, `.isQuestTurnedIn`, `.isQuestComplete`,
  `.itemcount`, counting what a quest in the log has collected). `.group` and dungeon steps are
  left out, as the addon leaves them out unless asked.
- **What a step does:** `.accept`, `.turnin`, `.complete` and `.collect` (only the objectives
  named: `Simulator::complete_objectives`, as a step may do one objective and a later step the
  rest), `.home`, `.hs`, `.fp`, `.train`, and `.xp N` (grinding to it). A `#completewith`
  step's work is done along the way: by the time the step it names comes up, or before
  grinding.
- **Where the guide leaves it to the player:** a quest handed in or worked with no accept line
  (an item started it) is accepted first; a hand-in whose work isn't done by our model gets it
  done first ("objectives a hand-in still lacked"); a quest above the character's level is
  ground up to; a timed quest that runs out is dropped, and so is the quest held longest when
  the log is full (the guides leave a few behind). Grinding is the planner's: a level at a
  time, the quickest of the simulator's three best camps and the three nearest the guide's
  waypoint.

Measured 2026-12-20 (QuestieDB 1.1.15) against our six 1-60s, in 1-2 seconds each, with
neutral beasts ground and every camp weighed (see [grinding](#grinding-as-the-fallback)):

| Character | RestedXP | Ours | | Quests | Grinding |
|---|---|---|---|---|---|
| Orc Rogue | 113:46 | 101:16 | +12.3% | 910 / 839 | 4:38 / 0 |
| Human Warrior | 105:59 | 103:14 | +2.7% | 1006 / 907 | 6:46 / 0 |
| Dwarf Paladin | 105:54 | 102:52 | +2.9% | 996 / 915 | 6:56 / 0 |
| Night Elf Hunter | 108:03 | 103:47 | +4.1% | 955 / 968 | 10:47 / 0 |
| Tauren Hunter | 109:05 | 98:22 | +10.9% | 880 / 817 | 5:26 / 0 |
| Undead Mage | 107:37 | 96:48 | +11.2% | 904 / 779 | 4:33 / 8:40 |
| All six | 650:23 | 606:21 | +7.3% | | |

Before that the same day RestedXP's took 654:36 (+8.1%): grinding left neutral beasts out (a
Night Elf grinding to 3 in Shadowglen went to the Back-alley Muggers in Orgrimmar for 42
minutes; it now grinds Grell there for 6), and weighed only the 12 nearest camps. Ours didn't
grind in five of the six and stayed the same; the Undead Mage, at 33, found a quicker camp
than before further off (Slitherblade Tide Priestesses in Desolace), and the route that
followed ran dry more often: 96:07 before.

By our model RestedXP's route is 3 to 4% slower for the Alliance and 11 to 12% for the Horde,
whose gap opens from 30 to 50 (the Orc Rogue reaches 40 at 55:08, ours at 48:50). It turns in
more quests, but its quests' kills give less XP (1.23 to 1.47 million against our 1.50 to
1.64), its character falls about two levels behind what the guides' names say from the mid-40s
on, and it grinds 160,000 to 450,000 XP. Part of that is our model, not the guides:

- **Fights on the way** give little XP in our model: mobs are fought only where there's no way
  round ([simulation.md](simulation.md#fights-on-the-way)). RestedXP counts on the kills a
  player makes getting about.
- **Diluted drop rates.** Wowhead's rate is drops over all kills
  ([data-sources.md](data-sources.md)), so an item only those on the quest loot looks rare:
  Aged Gorilla Sinew at 1.6% makes Mok'thardin's Enchantment take 2:57, Jadefire Felbind at
  0.4 to 5.5% Flute of Xavaric 1:20. Our planner leaves such quests out; RestedXP's guides do
  them. The summary's slowest quests are the drop rates to check.
- **Not followed:** trainers other than the class's (`.trainer` at weapon trainers and the
  like), 22 to 25 quests whose work the data doesn't list (`UnknownWork`), a few not in the
  dataset or out of reach on our graphs, vendors and items used (`.vendor`, `.use`), and
  RestedXP's own ways between steps: our travel picks its own.

### The hearthstone

Leveling guides set the hearth at the hub they'll come back to, quest out, and hearth back to
hand everything in. The simulator has it (`Step::Hearth`: 25 s, then 60 minutes of cooldown;
`Step::SetHearth` at an innkeeper). A new character's hearthstone is set to where it starts;
a re-plan takes the cooldown, and where it's set (once set with the addon running), from the
snapshot.

- **Hearthing back** (`Planner::hearth_first`): when the planner moves on to a step elsewhere,
  it also simulates hearthing first, and does so when the hearthstone is ready and that gets
  the step done at least `hearth_min_saving_seconds` (180) sooner. Smaller savings aren't
  worth it: a hearth used now may not be ready for a bigger one later.
- **Hearthing out of a camp or a cave** (`Planner::on_hostile_ground`): "It's good for getting
  out of caves and elite areas", said of a second visit to Pyrewood Village. Among 8 or more
  spawns of hostile mobs (friendly to no faction, no services) within 60 yards, no more than 2
  levels below the group's lowest character, or near a hostile elite, the group hearths
  whenever that is no slower than running: running times don't count fighting through what
  respawned **(verify the numbers)**. Caves count when they hold such a camp; the terrain
  doesn't say yet which places are underground.
- **Errands before hearthing:** right before it hearths, a character with a teleport of its
  own (a druid's Moonglade, a mage's cities) does what it has there first, alone, and hearths
  with the others; with such errands waiting, the group hearths even when that costs the next
  step up to a minute. See [groups.md](groups.md#going-alone-before-a-hearth).
- **Errands alone:** a step only one character takes part in, some way off, is done by it
  alone when its own way there and back beats everyone going and coming back: a mage
  teleports to Orgrimmar for its class quest and flies back. See
  [groups.md](groups.md#errands-alone).
- **Setting it** (`Planner::hub_innkeepers`): at an inn where at least `bind_hub_quests` (2)
  unfinished quests in the log are turned in (within 150 yards), when it isn't set within 300
  yards already and more of them are turned in there than where it's set: a hub the route
  will come back to. Brill's two took the Undead pair's bind from the Sepulcher, where more
  were headed, and they ran back down from Bandarion Keep. Like flight paths: on the way, or right
  here (`here_seconds`), never as a trip of its own. Once the route is done, a bind it never
  hearths to before the next bind or the end is dropped (`drop_unused_binds`): "Hearthstone
  should only be set if we plan to use it to that place in the future".
- **Guides:** "Hearth to Innkeeper Boorand Plainswind (The Barrens). On cooldown? Run there
  instead (about 4 min)": where to, and what getting there without it takes
  (`StepReport::run_instead_seconds`, the simulator's route time). RestedXP gets it as
  `.hs >>...`. RestedXP has a `.cooldown item,6948,...` condition that could show the second
  way only when it's needed, but none of its guides was found using it with `.hs`: verify
  before relying on it.
- **Effect:** none on the 1-10 routes (no trip in a starting area saves 3 minutes). Tauren
  Hunter 1-20: 11:44:25 instead of 11:52:05, setting it at Bloodhoof, the Crossroads, Razor Hill
  and the Crossroads again, and hearthing to the Crossroads three times. Night Elf Hunter
  1-60: 113:24 instead of 115:21, with 31 hearths and the hearthstone set 21 times.

Not yet: improvement moves that add or drop a hearth (it moves like any step), choosing among
the next trips with hearthing counted (only the chosen trip is tried with it), and grinding
while it comes off cooldown (some guides say so), which grinding steps could now do.

## Dungeons

Dungeons are chosen in one of two ways. The player: "I want a "NOW" mode that
is just the guide for the dungeon and one mode that picks them up and does the instance along
the way at a level appropriate time".

- **Alone** (the Dungeons goal): a guide for those dungeons alone, one or several, from where
  the group is: every quest for them, every pre-quest chain first, then the runs and every hand-in, and no other
  quest; the guide ends there, whatever the target level. The player's words: "I want a guide
  for all the dungeon quests, including doing the pre-quest chains", "a guide for nothing but
  Wailing Caverns. It should ignore all other quests", and later "Lets add the ability to plan
  multiple dungeons in one go in the dungeon planner" (see [Several at once](#several-at-once)).
  The page and the guides don't call it "now" (the player: "Remove now from the texts, it's a
  vibe not a descriptor"). Quests already in the log that are neither the dungeons' nor on
  their chains are set aside (`planner::plan_start`, `State::aside`): nothing is killed on the
  way for them. A tester's Wailing Caverns guide once killed plainstriders and centaurs on the
  way for Plainstrider Menace and Centaur Bracers, which it never hands in (the player: "Why is
  the Wailing Caverns guide telling me to do unrelated quests?"). A shared guide replays from
  the same start. Skipped ones among them stay in the log too: such a guide abandons only
  skipped quests of the dungeons or their chains (`Planner::drop_unwanted`; the player:
  "Should not abandon unrelated skipped quests").
- **Along the way**: inside a leveling guide, the dungeon's quests and the chains leading to
  them are picked up when the route passes them ("pick up quests while we do other stuff"),
  within the usual level window, and carried. The run comes at the level of the dungeon's
  quests, or the one the player sets; what is still missing then is done first, as a block,
  then the run and the hand-ins, then on with leveling to the target.

### The dungeon block

`PlanOptions::dungeons` lists `DungeonPlan`s: a dungeon, the level the block starts at (the
lowest in the group), and `alone` for the Dungeons goal. By default the block's level is that of the
dungeon's own quests the group can take, those started inside left out: their middle level,
so most are at the group's level and none grey, kept within the lower half of the group
finder's levels (later, its mobs give little), and at least the highest level any can be taken
at. Wailing Caverns for the Horde (quests of levels 16 to 22): 18. Scarlet Monastery's Armory
for an Undead, whose only quest is Into the Scarlet Monastery (42): 40, half way up its 36 to
44.

A quest that can't be finished with the dungeons planned is left out of the block, and of the
list to pick from: one with an objective left that only a dungeon not planned does (Into the
Scarlet Monastery, with the Cathedral planned alone, still needs the Armory's Herod), or whose
chain has such a quest (Hearts of Zeal, after Razorfen Kraul's Going, Going, Guano!). Objectives
already done (in the log, from a snapshot) don't count.

With dungeons alone, only those are planned: from the start, whatever the level, in one
segment with no target level, without class training ("Skip training spells in these as
well"), and the plan stops when they are done (`StopReason::DungeonsDone`). Its guide is named
for them (`export::dungeons_name`): "Paladin & Mage: Wailing Caverns", "Wailing Caverns and
Razorfen Kraul", or for wings of one "Scarlet Monastery: Graveyard, Library and Armory". In
RestedXP's header the plan's name has one line, about 32 characters (`HEADER_LINE`), so when the
list makes it longer, several dungeons are counted there instead: "Paladin & Mage: 6 dungeons"
(`#subgroup`; the player, of six listed over five lines: "Name is too long"). A solo
dungeon guide's header, like a group's, is whose it is and its dungeons, without the "(from
level 19)" of a re-planned one: the part's levels are on the line above. The parts' `#name`s
keep the list: RestedXP keeps its progress by name. The
web page's goal is Level up or Dungeons (no target level); both show the same list of dungeons in level
bands, a box each, "Dungeons along the way" or "Dungeons", and each goal keeps its own
ticks (the player: "Reuse the leveling view"). The Dungeons goal starts with the one at the
character's level ticked; with none ticked, Plan waits. The block (`planner::dungeon`) takes
over once the level is reached:

1. **Before the run:** every one of its quests goes in the log, each after its chain (every
   `all_of`; of `any_of`, for each character who has done none, the first it can take). Each
   character's chain is its own: one who has done The Stone Circle leaves the other still to
   do The Sunken Temple and The Stone Circle before Into the Depths, and the Horde's The
   Sunken Temple, listed first, opens it for no one in an Alliance group (a tester's group,
   2026-12-07: "One has The Stone Circle and the other is not told to do the chain").
   Wailing Caverns for a Horde pair at 19: The
   Forgotten Pools, The Stagnant Oasis, Altered Beings, Hamuul Runetotem and Nara Wildmane
   before Leaders of the Fang; Raptor Horns before Smart Drinks; Serpentbloom, Trouble at the
   Docks, Deviate Hides and Deviate Eradication. Objectives done inside aren't worked outside,
   even those that can be (the Deviate creatures of the outer cave): the run does them. An item
   of another quest counts only when the run is expected to drop enough of it
   (`World::done_inside`): until 2026-12-30 a pair at 43 had to loot a Jade in Razorfen Downs
   for the mage's Items of Power, since a few mobs and chests there may hold one. Others
   are done when near (Mad Magglish is in the outer cave). A quest whose chain goes through the
   run itself waits for it (In Nightmares).
2. **A summoning item** (`Step::Fetch`), when a quest in the log has work on a boss called up
   with an item (`model::Summon`) and nobody has one: Gahz'rilla's Mallet of Zul'Farrak, from
   the Sacred Mallet Qiaga the Keeper drops in Jintha'Alor, used at the Altar of Zul (the
   player: "you need it to summon Gahz'rilla"). That is two steps, a `Fetch` of each item: the
   kill, and then the altar, straight after (`Planner::make`), each with its own place and
   arrow. It was one until 2027-01-01, its arrow at the altar and Qiaga only in its text (the
   player: "This should be two steps"). While the run's quests are still being
   gathered, it is one of the places to go next, the nearest first, whether its quest is in the
   log yet or not (`Block::summons_ahead`): making it needs no quest. If nobody has it once they
   are all gathered, the group goes for it right before the run. Until 2027-01-01 it always
   waited for that, and a pair at 46 with a quest in the Hinterlands went back there from
   Tanaris for the mallet (the player: "Why didn't we do the mallet when we were already in
   hinterlands?"); their Zul'Farrak guide takes 2:57:51 now, 11 minutes less. Along the way,
   that is from the dungeon's level on. The main keeps it, as one is enough and the summoning
   doesn't use it up ("Only one person in the party needs to have it. And you keep it after
   use"). Without one, the run doesn't do the
   boss's work, and isn't run again for it. On the page, the quest's row says "needs the Mallet
   of Zul'Farrak", and both steps' time is the quest's. A character that has one already, in the bags or
   the bank (the snapshot's), isn't sent: the row's hint goes, and no Fetch is planned. One
   that has the Sacred Mallet only goes to the altar.
3. **The run** (`Step::Dungeon`), at the entrance: the plan's minutes at a dungeon
   (`Settings::dungeon_runs`, an hour unless a plan file sets it; the web page doesn't ask:
   "If the exp you get differs from the plan we can just replan. The exp you get for a dungeon
   is low enough to be noise"), and the kills of a full clear. The guide says "Find a group of
   five and run **Wailing Caverns** all the way (about 60 minutes)". It comes once nothing is left to take, with quests for it or not:
   "If a dungeon is ticked, it means the user wants to run it. It should be run even without
   quests". Once: each character's state records the dungeons run (`MemberState::ran`), so a
   plan in segments doesn't run it again. A snapshot doesn't say, so a route re-planned from
   one reads it off the quests (`run_shown`): one of the dungeon's quests is in the log, and it
   was started inside or has an objective only the run does finished, or one like
   that has been handed in (In Nightmares in the log, The Glowing Shard handed in). With its
   quests all handed in nothing shows it, and a dungeon ticked again is run again. A second run
   only while something in the log still has objectives inside. The quests started inside are
   taken on it, before its work, so theirs is done too: by its drops (The Glowing Shard), or by
   an NPC or object found only there (`sim::World::dungeon_starts`: Willix the Importer, after
   Razorfen Kraul's last boss, whose escort ends at the door; the player, given it to take
   before the run: "It is from inside the dungeon after the last boss"). The guide's run step
   says "accept **Willix the Importer** (Help Willix the Importer escape from Razorfen
   Kraul)", and it is handed in after the run. A spot or an escort's end within its radius of
   the entrance is reached by the run (`model::Dungeon::reaches`), where spots inside are
   placed: Jail Break!'s, Willix's. A dungeon with no quest for the group runs at the
   lowest level of the group finder's.
4. **After it:** everything of the dungeon's in the log is finished and handed in, and the
   quests that follow straight on from its quests are taken and done too (In Nightmares, after
   The Glowing Shard, a Barrens quest).

**Before the block's level (along the way):** the quests the block would gather
(`Block::gather`: each of its quests someone is missing, and the chain before it) are taken
whenever their giver is nearby or next to the path, elite or dungeon-tagged as they may be, as
long as they are within the level window. Those with objectives inside are carried: they don't
count among the unfinished quests that stop pick-ups, and nothing is done for them outside.
Chain quests are worked and handed in when near, or when worth a trip on their own XP; the
block does the rest. On the test world, from level 6 with the run at 8: the Warden's Word at the
abbey with the first quests there, Ghoul Dust and Into the Barrow when near at 7, the run at 8.

**From the block's level:** the block's quests count as worth doing whatever their XP, level or
tags (elite, dungeon). The planner takes the block's nearest step each time (accept, objectives or
hand-in), with the hearthstone rules as usual; class training and errands (flight paths, training
trips, right here or on the way) still happen; nothing else is picked up, even on the way.
Nearest is the shortest trip to where a step's work begins (`StepReport::approach_seconds`: to
the giver or ender, or to a quest's first place), not the step's whole time: every step is done
before the run, so the work takes as long in any order, and only the trips change. By the whole
time, a quest just taken with its work right there lost to the block's next pickup a ride off,
and the route came back for it later (a tester, 2026-12-06: "they are told to take Strange
Pylons which is out of their way, then go do other quests before coming back to do Strange
Pylons together with other quests in the area": Shen'dralas's chain, Maraudon's, put off for
Desolace's other givers and Theramore). The tester's pair (a Skyborne Hunter and a Night Elf
Druid from 51 and 49, seven dungeons ticked) went from 55:20:55 to 54:44:41. Three solo 1-60s
with six dungeons ticked moved a few minutes either way: the Orc Rogue 3:47 quicker in
Maraudon's block, the Night Elf Hunter and Human Warrior 3:54 and 5:26 slower in Uldaman's,
where Badlands Reagent Run's first camp is the nearest start but the quest ends far to the
west. A block carries on past the target level, so a run that ends a
segment still gets its hand-ins (the next segment's planner takes over from the state). What
comes next is worked out from the state every time, so re-planning from a snapshot halfway
carries on where it was. Quests nothing can be done for from where the block is (out of reach,
a level too high) are left out, and the block goes on without them.

The improvement pass keeps every quest the run was planned with in the log at the run: a move
may not leave one out, since its hand-in may come after the target level, where moves aren't
checked. While leveling, it may still bring other quests' steps into the block when that is
quicker overall; dungeons alone have no other quests to bring. When the plan reaches its target before
the block is done (a run late in a segment), the block is finished from where the route ends.

For the Undead pair from 19, Wailing Caverns alone was 34 steps, about 2:57 (over the terrain),
one guide for both, when a run took 70 minutes (before the player's run time setting).
Too low for its chains (the Dungeons goal at level 1), nothing can be done: the web page says so, naming
each dungeon with no run ("No run of Wailing Caverns or Razorfen Kraul planned from here").

### Several at once

Asked how several dungeons alone should go, the player chose "Gather all, run back to back":
one trip for everything, not one dungeon after the other (`Planner::next_together`, when
more than one dungeon is planned alone).

1. **Gather:** every quest of every dungeon and every chain before them, as one block would
   for one (`Block::gather_before`), the nearest step each time across all of them. A chain
   that goes through another dungeon's run (a quest given or started inside it, or one only
   its run finishes) stops there: the rest waits for that run. On the test world, Down to the
   Crypt follows Into the Barrow, handed in after the Hollow Barrow's run.
2. **Run them back to back,** lowest first (the page's order: by the group finder's lowest
   level), each with its summoning item fetched first. One whose missing quests wait for
   another's run (`Block::waits_for`) goes after it: the run that opens them, then their
   accepts and work, then the run. A run with nothing left to gather comes straight after
   the one before.
3. **Hand in** everything of all of them, and take and do what follows straight on, as after
   one run. A quest needed on several runs (Into the Scarlet Monastery) is handed in after
   the last.

An Undead Warrior at 40 in Undercity with all four Scarlet Monastery wings: Into the
Scarlet Monastery and Test of Lore's chain (Thousand Needles, Stonetalon and Ashenvale) and
Vorrel's Revenge first, then the Graveyard, Library, Armory and Cathedral one after another,
then a hearth to Undercity for the hand-ins: 34 steps, 5:14:16. Each wing in turn, as before,
was 35 steps and 5:20:09, with the Library last and a hearth between runs.

### Picking quests

The player: "It should be possible to select which quests to do, preferably with a sum of the
exp you'd gain for the chain, maybe even expected exp/time". `dungeon::choices` lists each
planned dungeon's quests the group can still do, from where it is: each with its chain (the
quests before it still to do, earliest first), the quests that follow straight on from it, and
the main's XP for all of it, at its own level for the Dungeons goal and the run's along the way. A quest in
another's chain is listed with that one (Hamuul Runetotem and Nara Wildmane, sorted under
Wailing Caverns too, are on the way to Leaders of the Fang). A quest not wanted goes in the
plan's `skip`, like any other: the block leaves it and its chain out, and the list still shows
it. After planning, `dungeon::times` adds what the route spent on each chain (its accepts,
objectives and hand-ins with the way to each; a step two chains share counts for both) and on
the run, as XP an hour, and the dungeon as a whole. A quest done inside costs only its accept
and hand-in: the run happens anyway.

`wgm plan` and `wgm replan` print it after the summary; a Tauren Hunter at 16, Wailing Caverns
alone:

```
Wailing Caverns (quest XP at level 16):
  the run: 12000 XP, 1:02:58, 11434 XP/h
  Leaders of the Fang, after The Forgotten Pools, ..., Nara Wildmane: 5585 XP; planned 6892 XP in 20:18, 20372 XP/h
  Smart Drinks, after Raptor Horns: 2700 XP; planned 5221 XP in 15:57, 19636 XP/h
  ...
  all of it: 35425 XP in 1:57:53, 18030 XP/h
```

The web page shows the list under the dungeon choices ("Wailing Caverns quests", folded), a
box each, ticked unless skipped; unticking one skips it without re-planning. A quest's chain
and follow-ups say "chain first" and "follow-ups", their names on hover. For the Dungeons goal it
warns about quests far from the main's level, "For now it should ignore level, but warn if some quests
are high/low": 3 or more levels above ("3 levels above you"), or low enough to give less XP
("80% XP"), in the list (its chain's and follow-ups' once, "chain far from your level",
each on hover) and in the guide's summary. The page's worker works the list out
(a request asking only for them, `Ask::Choices`) whenever the dungeons or the characters
change.

### Scarlet Monastery, a wing at a time

The player: "Scarlet monastery is a special case, as they are very spread out it level range but
have quests that span all wings". Dire Maul (East, West, North), Blackrock Spire (Lower, Upper)
and Stratholme (Living, Undead) are split the same way. Each wing is a dungeon of its own (see
[data-sources.md](data-sources.md#dungeons)), chosen, planned and run on its own, alone or along
the way: Graveyard, Library, Armory and Cathedral. A quest done on several wings (Into the
Scarlet Monastery: Houndmaster Loksey in the Library, Herod in the Armory, Mograine and
Whitemane in the Cathedral) is in each of their blocks. It is carried from run to run: after a
run, a block hands in only what no other planned run still has objectives for
(`View::elsewhere`), so the quest is handed in after the last wing it needs. Hearts of Zeal,
dropped all over, is done on the first.

An Undead Mage from 30 to 42 with all four along the way: the Graveyard at 33, with Vorrel's
Revenge (given inside, taken at the door), Into the Scarlet Monastery taken at 36, the Library
at 36, the Armory at 40, the Cathedral at 42, then the hand-in. Hearts of Zeal is left out: its
chain goes through Razorfen Kraul, not planned.

Quests given inside a dungeon are taken at the entrance, as nothing says where inside they are
("Quests inside is fine, we have no map access inside").

## Grinding as the fallback

Agreed with the player on 2026-12-02 ("Keep the cutoff and lets plan to use grinding as a
fallback if we can't find any suitable quests"); built 2026-12-03.

**Why.** With the cutoff for quests 10 or more levels below (see Filters), the Orc Rogue 1-60
ran out of quests at level 31 and stopped (`StopReason::NothingToDo`, 38 hours in). Dropping
the cutoff was tried on 2026-12-02: the Orc Rogue then reached 60 (115:10), but it was no
answer. The other routes moved both ways, the two real re-plans got slower and planning took
25–50% longer.

**When.** Only where the planner gave up before: nothing in the level window, even widened to
`MAX_ABOVE`, and nothing anywhere for the new-area move (`Planner::travel_on`). Routes that
never run dry don't change. Grinding doesn't compete with the new-area move: that move judges
one quest with the whole trip charged to it, so the first trip into a new zone would always
lose to grinding, though it opens a dozen quests nearby.

**Where** (`Simulator::grind_candidates`, then `Planner::grind`). Normal (not elite) mobs
offering no services, hostile to both factions or neutral beasts quests fight (`Npc::neutral`:
boars, plainstriders, kodos; see [data-sources.md](data-sources.md)), from one level above
gray to one above the group's lowest character, with a camp of 3 or more spawns on this map.
Neutral beasts were left out until 2026-12-20. Every such mob is first weighed as the crow
flies (`crow_estimate`: the same camps, respawns and fights as `kill_estimate`, every trip a
straight line), and the 12 quickest are estimated over the travel network (`kill_estimate`,
the trip there counted); the 3 quickest of those are simulated, and the one with the most XP
per second (the travel cost counted, as for quests) is chosen. Ties go to the lowest NPC id.
Until 2026-12-20 the mobs with the 12 nearest camps were estimated, and a better camp a little
further off was missed: a Human Warrior at 59 by Blackrock Mountain lost Plio, 2,400 yards
away and about 4 hours to 60, once a neutral beast's camp came nearer, and ground the
Blackrock Soldiers for 6:15.

**How long.** Until the lowest character reaches the next level, then the planner looks again:
each level opens quests (min levels, the window).

**Simulator.** `Step::Grind(mob, level)` kills at that mob's camps until everyone is at the
level. It reuses what kill objectives have: the camp plan with waits for respawns
(`camp_plan`, `fight_many`), rested XP, XP shared by level, credit for kill objectives in the
log, and the camps as work areas and targets for guides. The kills come in rounds worked out
from the XP still to go, as XP per kill falls with each level. A grind with nothing to do (the
group is at the level) takes no time; one at a mob that gives someone no XP fails (`NoXp`).
The improvement pass may move it; grinds that moves leave with nothing to do are dropped
(`improve::drop_idle_steps`).

**Guides.**

- **Web Steps & map and the Markdown guide:** "Grind to level 32: **Torn Fin Muckdweller** —
  Hillsbrad Foothills 28.2, 71.8", with the camp on the map and the step's time.
- **RestedXP:** as its own Forever guides write it (`Alliance-1-13_Human.lua`): the camp's
  `.goto` (a loop when the kills roam between camps), then `.xp 32 >>Grind to level 32` and
  `.mob Torn Fin Muckdweller`.

**Flagged.** `wgm plan` and `replan` warn with the level ("warning: no quests left at 31"):
it usually means quests are missing from the data.

**Result** (when built, 2026-12-03). The Orc Rogue 1-60 then reached 60 in 116:16 (nav
dataset, zone cost +2 minutes). It ground once, at 31: Torn Fin Muckdwellers in Hillsbrad
Foothills to 32, about 10 minutes. That level was the case to look into for missing quests.
The other plans didn't run dry and didn't change. On 2026-12-20 only the Undead Mage of the
six 1-60s grinds, 8:40 in all.

## Timbermaw Hold's standing

Built 2026-12-07 (the player: "A non-druid should not be told to run into moonglade before
getting some Timermaw rep so they are no longer hostile with mobs in the tunnels").

**The gate.** Timbermaw Hold's tunnels, the only way on foot into Moonglade and Winterspring,
are walled at their three mouths and open only to a group whose every character is
Unfriendly or better with Timbermaw Hold (docs/pathfinding.md, "Timbermaw Hold's tunnels and
closed borders"). Until then the travel network has no way in on foot: quests there aren't
reachable and aren't planned, and a flight there needs its flight point, learned only there.
Druids teleport to Moonglade as before.

**Quests first.** The planner doesn't go out of its way for the standing: Timbermaw Ally,
Speak to Nafien and Deadwood of the North are planned for their XP like any other, and their
kills and hand-ins add to the standing as they go (5 a kill, 150 and 25 a hand-in). Both give
505 of the 500 a new character needs.

**Then the last of it** (`Planner::earn_standing`, after each step, with training, flight
paths and the hearth). The player: "I usually run the quest in south felwood, then one in
north, then grind if I'm still missing rep". When a followed faction's walls are still shut
to the group, it is at most `MAX_EARN_KILLS` (30) kills short, no quest in anyone's log still
gives that faction reputation, and a camp of its kills is within `EARN_APPROACH_SECONDS`
(90 s) of the trip there (only mobs with a spawn within `EARN_YARDS`, 700 yards in a straight
line, are simulated), the route kills at the quickest such camp until everyone has it:
`Step::Earn(npc, faction)`. Further short (only one of the quests done), it doesn't: the
tunnels stay shut until the other quest. Not while a dungeon block is on or a timed quest
runs. The improvement pass may move it; an Earn that moves leave with nothing to do is dropped
with idle grinds (`improve::drop_idle_steps`).

**Guides.** "Kill **Deadwood Den Watcher** until Unfriendly with **Timbermaw Hold** (about 4),
to go through its tunnels", with the camp on the map. RestedXP: `.reputation 576,unfriendly`,
which ticks itself when the standing is reached, then `.mob Deadwood Den Watcher`.

**Measured** (2026-12-07, `plans/long/nightelf-hunter-1-60.ron` and `orc-rogue-1-60.ron` over
the graphs): both do Timbermaw Ally, then Deadwood of the North, then go through, with no Earn
step (505 is enough). Planned again with the standing already Unfriendly from the start, the
guides come out the same, step for step: the gate costs these two routes nothing.

## Approach: level segments, not zones (milestone 5)

Built so far: plain segments ([Long routes: segments](#long-routes-segments)), with the
improvement pass's long moves over the whole route instead of the handoff mechanisms below,
and the [grinding fallback](#grinding-as-the-fallback). The rest of this section and "Inside a
segment" are design, not built.

Forever quests send you all over the world, so planning zone by zone fails. Instead the route is
split into **level segments**, e.g. 1–6, 6–10, 10–14 and so on. Shorter segments go where quests
are dense.

- Each segment is planned over the **whole world**.
- Segments are connected by the full simulator [`State`](simulation.md#state): position, bind
  point, quest log with progress, completed quests, training, flight paths.
- A segment ends when its target level is reached.

### Handoff between segments

The quest log is not empty at a breakpoint. These mechanisms keep segments from undercutting each other:

1. **Boundary value.** A segment is scored as `time − V(end state)`. V rewards:
   - quests carried in the log that are cheap to finish;
   - partly done objectives;
   - ending near the next segment's likely hubs;
   - leaving good quests in the pool.

   Start with a hand-written estimate and improve it later.
2. **Overlapping windows.** Plan through the next level as well (e.g. 10–16), but commit only up
   to the segment's level (14). The next window starts from the committed state.
3. **Accept-only actions.** Inside a segment, the planner may pick up quests meant for later
   segments, for example while passing a city. Their value comes in through V. This keeps
   cross-world batching possible.
4. **Beam over boundary states.** Keep the K best end states per segment, chosen to differ (end
   location, quest log contents). Plan the next segment from each of them.
5. **Improvement passes.** After a full route exists, re-plan segment k with its start fixed.
   Score it on its own time plus a re-simulation of segment k+1. Repeat for 2–3 passes.

## Inside a segment

### Building a first route

Use regret insertion:

1. **Candidates:** quests that can be accepted in the segment's level range (plus margins),
   carried quests, dungeons and class quests the settings allow.
2. **Insert:** repeatedly add the candidate with the best `XP / marginal time`. Marginal time is
   the detour from the current route. A turn-in in a city the route already visits costs almost
   nothing.
3. **Treat chains as one unit.** A chain is inserted or removed as a whole.
4. **Fallback:** if no quest is available at the current level, insert a `Grind` step at the area
   with the best XP per minute. This should be rare in Forever. When it happens, flag it in the
   validation output: it usually means data is missing.

### Improvement: ALNS (adaptive large neighbourhood search)

Each operator destroys part of the route and repairs it. Accept the result based on simulated time.

| Operator | What it does |
|---|---|
| Chain remove/insert | Take out or add a whole quest chain |
| Turn-in batching | Move a turn-in to a later visit of the same hub |
| Trip move | Move a contiguous segment of the route (a trip) earlier or later |
| Hearth edit | Change the bind point, or add or remove a hearth |
| Area swap | Swap the order of two areas with overlapping levels |
| Random removal | Remove k random quests, then re-insert by regret |

Operator weights adapt to how often each operator succeeds, as in standard ALNS. Moves could
be evaluated in parallel on native.

Built so far: one destroy operator (a zone visit's quests) with a cheapest-insertion repair
that follows the levels as XP moves and measures travel to where each step's work begins,
tried for every visit in turn rather than at random, keeping only what replays faster
([rebuilding visits](#rebuilding-visits)). Of the rebuilds replayed slower over three
1-60s, 198 of 251 lost on travel, the replay's travel a median 30 s over the estimate and a
quarter of them over 4 minutes, measured from where steps ended (before 2026-12-08). Next
candidates: take out a whole zone's quests, or a quest without putting it back (charged its
XP at the grind rate, as a route ending short is); repair by regret; random choices from a
seeded generator with simulated annealing.

## Output

The planner returns a `Plan`: the steps, and the simulator's report for each one (time, level,
XP and position after the step). `crates/export` turns that into guides. Positions become zone
percentages using the dataset's zone maps, e.g. Deputy Willem at Elwynn Forest 48.17, 42.94,
the same spot RestedXP's own guides use.

**Map** (`Guide::map`, `export::GuideMap`): every step's way there as legs (run, fly, sail,
hearth), the areas it worked, and where it ends, plus the rectangles of the zone maps on the
continents the route visits (those with steps marked `has_steps`), all in world yards. The web app draws it beside the steps, for checking a
guide without the game.

**Markdown guide** (`Guide::markdown`):

- numbered steps in sections per level;
- "On the way, kill …" under steps whose travel kills quest mobs;
- each step says what to do (with objective counts), where, and the predicted time.

**RestedXP guide** (`Guide::restedxp` and `restedxp_toc`): a small addon folder with a `.toc`
(`## Dependencies: RXPGuides`) and `Guide.lua`. The syntax follows RestedXP's own guide files
(github.com/RestedXP/RXPGuides):

- one `RXPGuides.RegisterGuide([=[ ... ]=])` call per part, after a faction check;
- **parts** (`Guide::parts`): a guide of more than `PART_STEPS` (250) steps goes to RestedXP as
  a chain of guides, each ending at a level-up once it has 150 steps (at 250 at the most),
  named "<guide>, part 3/11 (14-17)" and pointing to the next with `#next`. A 2,328-step
  guide crashed the game when RestedXP loaded it, and pasting its 88 KB guide string froze
  the game for 10 to 20 seconds; RestedXP's own guides are a few hundred steps each. Each
  part has its own guide string (`Guide::game_strings`); `wgm plan` writes
  `guide-string-1.txt`, ... for them (or `guide-string.txt` for a guide in one part). A group
  gets one guide when RestedXP can tell its characters apart, else a guide and strings each
  (`guide-string-rogue.txt`); see [groups.md](groups.md#guides);
- headers `#classic`, `#forever`, `<< Alliance` or `<< Horde`, `#group WoWGuideMaker`,
  `#subgroup` (the plan: "Paladin & Mage 27-37", or "Paladin & Mage: 6 dungeons" when listing
  them doesn't fit the header's line, so RestedXP lists its parts in a submenu of
  their own and shows the plan as the guide window's title; the parts' `#name`s keep the
  version tag, as RestedXP tells guides apart by group and name only), `#name`,
  `#displayname` (what RestedXP shows: the part's levels, tag and number, "27-31 5ce1b3a
  (1/3)", in its header over the plan and in the plan's submenu, as RestedXP's own guides
  have "1-6 Coldridge Valley"; the whole `#name` over the plan made three lines), `#next`
  (parts), `#version`;
- one `step` per route step, with `.goto` and then `.accept id`, `.complete id,index`
  (one per objective), `.turnin id`, `.home`, `.hs`, `.trainer`, `.fp Crossroads` (a flight
  path, named without its zone) or `.abandon id`; a dungeon run says how to run it (`>>Find a
  group of five and run …`) with the `.complete` lines the run does;
- work steps one after another on the same ground are one step (`Guide::worked_with`): a
  quest's work joins the step before when one of its camps or spots and one of that step's
  have either's middle within the other (a camp's radius reaches its farthest spawn), and
  nothing is said on the way between (no ride, elevator, door, zone border or kills on the
  way). Each of the short plans' guides (`plans/*.ron`) has up to three such steps, Human
  Warrior 1-10's none: Cactus Apples with Abandoned Training Weapons, Minshina's Skull with
  the Hexed Trolls, Venture Co. Workers with Stalker and Cougar Claws (the cats' camps begin
  at the Venture Co. camp, then a `#loop` goes on to theirs). The step
  has every quest's `.complete` lines, one arrow (or a `#loop` round their spots, those
  within 50 yards of one before left out) and the prediction once all are done; in a group,
  its `#wgmstep` runs to the last one's end. The player, of A Message in Blood's 12
  Meadowsbrook Farmhands and Food for the Taking's 6 Feed Satchels, each satchel within 17
  yards of a farmhand, as two steps: "Feed Satchels and kills should be the same step. They
  are in the exact same area". The route keeps both steps (the Markdown guide and the web
  app's list too, a row each), and the simulator times them one after the other, so the
  walking they share counts twice (there, the satchels' 2½ minutes come after the farmhands,
  not while killing them);
- a quest whose parts are done at different places is a step for each, with its own arrow and
  only the `.complete` lines done there (`Guide::stops`, from `StepReport::work`, which says
  where each objective was worked): Voodoo Dues' two mobs stand 420 yards apart, and the one
  arrow was where the work ended. Parts on the same ground, or within 100 yards
  (`APART_YARDS`), stay one step. What the work needs first (The Sacred Flame's phial, from
  dryads) counts as a part. Before 2026-12-30 about 47 of a 1-60's 165 quests with several
  parts had one more than 150 yards from every arrow;
- a part that kills on the way were expected to finish gets a step too, the quest's last, at
  the nearest camp of its mobs, for when they didn't (`ObjectiveWork::spare`): `>>Kill Shore
  Crawler or Mature Paletusk for the rest`, with a reminder (`#sticky`, `#completewith
  wgmNr`) until there. RestedXP skips it when the part is done. The player, of It Takes
  Guts' 15 Beast Entrails: "gets stuck in the mushroom cave if you have not gathered 15
  entrails on the way. There are only mushrooms in that cave, no beasts". The simulator picks
  the camp from where the step's work ends, or says the mobs are on ground the step works,
  and then they stay with that part. It adds no time to the plan. Parts done before the guide
  starts (a pasted character's) get none: the game has counted them;
- a step's work that finishes objectives of the character's other quests too lists them
  (`Guide::finished_too`, from `MemberReport::finished`): their `.complete` lines and the
  mobs it killed for them, after its own (at the place whose work killed them). Not one
  finished by a fight on the way there (Zalazane, met on the way to a raptor's eggs). A later step for such a quest, with every
  objective listed so and nothing left to do (no camp, spot, ride or kills on the way), is
  left out (`Guide::done_before`); one with work left stays, and lists them all. Not the
  objectives kills on the way finished: those have a reminder or a step on the walk, and a
  later step with nothing left doesn't count as coming back for them (`nothing_left`), so
  they get the step on the walk and that later step is left out too (Unchecked Expansion's
  8 Eastsea Raiders and 8 Bombardiers, killed on the way to A Blast Ye Scurvy Dogs!'s
  powder kegs, had a reminder there and then a step of their own that did nothing). The
  player, of Smuggler's Paradise's 8 Smuggled Goods and Unfriendly Competition's 10 Eastsea
  Buccaneers and 10 Musketeers, the goods dropping from the pirates (two characters looting
  8 each at 25% kill 64), the kills a step of their own five steps on, after the hand-ins:
  "Why isn't Smuggled Goods and Eastsea kills on the same step? Didn't we already fix
  this?" (that fix joins only steps that both work, on the same ground). The route keeps
  both steps, as above;
- a point is given as RestedXP's own Forever guides give one: the zone's map number and the
  continent, then world coordinates, y before x (`.goto 1439/1,533.43,6399.55` is Laird in
  Auberdine), and `.zone` takes the map number. Not the zone's name: RestedXP looks names up in
  a table of its own, which lacks Forever's Riverglades (2548), Mount Hyjal (2482) and
  Shen'dralas (2652); a step there it couldn't place was skipped (the player: "Step 20 was to
  go to riverglades, but restedxp skipped it");
- the mobs to kill fill RestedXP's list beside the guide, as in its own guides: under each
  `.complete` line, `.mob +Hillsbrad Farmhand` per mob, or `.unitscan +Farmer Ray` for a
  named one (the one to kill, the one carrying the one item at least half the time, rare, or
  at most two spawns), which also calls out when it is near. The `+` ties it to the objective, so it leaves the list once that is done. A kill
  objective's own mobs (of a choice, those the route killed, else the first five); an
  item's, the mobs the route killed for it (`StepReport::hunted` for the step's own work,
  the simulator's chosen source, and kills on the way). Hidden markers the game counts by
  ("Credit", "[DNT] …") stay out. The player: "I'm used to seeing a box with the mobs you
  need to kill in a step in official RestedXP guides … It helps a lot when looking for named
  mobs";
- an item-started quest (a dropped map, a letter) says where the item comes from: `.collect
  item,1,quest >>Get Dirt-stained Map (from …)`, `.use item`, then `.accept`. The Markdown
  guide says "Get **Dirt-stained Map** (from …) and use it to accept …";
- a quest whose work needs an item first (`Quest::needs`) says so on its step, before the
  objectives: `.collect 5867,1,1195,1,4 >>Get Etched Phial (dropped by Laughing Sister)
  first` with the mobs it was hunted from, tied to the quest's objectives (flag 4) so it stays
  ticked once the moonwell has used the phial. The Markdown guide says "Do **The Sacred
  Flame**: Get **Etched Phial** (dropped by Laughing Sister) first; Collect Filled Etched
  Phial";
- a book only handed in (`QuestTag::HandIn`, see data-sources.md) has nothing to accept: its
  accept step is `.collect item,1 >>Pick up The Lessons of Ta'zo (from Mural of Ta'zo) to hand
  in`, and the map marks it as work, not as a quest to accept;
- flights and boat or zeppelin rides on the way (`StepReport::rides`; connecting flights are
  one) become steps before it: `.goto` the flight master and `.fly Thunder Bluff >>Fly from
  Crossroads to Thunder Bluff`, or `.goto` the dock and `.zone 1411 >>Take the zeppelin
  …` (Durotar's map number). Markdown and the web page show "Getting there: …" under the step;
- a walk gets steps of its own before the step or ride it leads to where it passes from one
  place to another, each done on arrival: `.goto …,8 >>Take the elevator` where one is
  boarded (`StepReport::elevators`, from `travel::Network::ride`), `.goto …,8 >>Open the door
  with the Key to Searing Gorge` at a locked door gone through with its key
  (`StepReport::doors`), and `.goto …,20 >>Out of Undercity into Tirisfal Glades` where it
  crosses into another zone (a city's gate, a pass) and stays there for 60 yards, as
  `Dataset::zone_at` tells zones (the client's terrain areas where the import read them, else
  spawns) every 10 yards along the trail (a way along a border wavers). A border within 40
  yards of the walk's ends or of an elevator or door gets none. Before a flight only the
  elevators and doors: "Flying with flight master already has one" (the flight's own
  `.goto`). For a step at a camp, only the way there.
  The arrow alone points straight at the step, through walls: "I landed in undercity and was
  supposed to run to Brill, but since I just get an arrow … I didn't understand I should
  leave undercity". Not every turn: "We were a bit overzealous with the travel waypoints. It
  would be enough with "take elevator", "take zeppelin", "enter city", "exit city", "enter
  cave", "exit cave" etc." (a step at each of a winding walk's main turns was too many). Caves
  and buildings aren't told yet: the navigation graph doesn't know what is indoors;
- kills on the way (`StepReport::en_route`, each kill's spawn and run in `spots`) go one of
  three ways, by the objectives they count for:
  - the step's own quest's: the quest's steps always list every objective, those killed on
    the way too, each where it can be done (see above): Battle of Hillsbrad's farmhands on
    the way to its farmers;
  - those a later step does, its quest's own or more kills on the way: a reminder before it,
    as in RestedXP's own guides: `#sticky`, `#completewith wgmN` (the step's `#label`),
    `>>Kill Plainstrider (x7) en route` and the `.complete` lines they count for;
  - those these kills finish, counted from the quest's accept, with nothing later coming
    back for them (no step of their quest before its turn-in): a step of their own on the
    walk, after its elevators and zone borders, before the ride or step it leads to, with
    an arrow at where they were (a `#loop` when more than 30 yards apart) and
    `>>Kill Rowdy Rose and Terrible Tulip`. The player, of the reminder that used to stay
    up instead: "Why is this not its own step if we're not coming back?" When some were on
    an earlier run, before a ride, a reminder from the walk's start ends with that step
    (`#label wgmNk`);
- a `-- predicted: level, time` comment on each step;
- in a group's guide, `#wgmstep N M` on each step: the seconds of the plan done together before
  it and once it's done, steps someone does alone taking none, so a character waiting for
  another's errand is where the plan has it (`export::STEP_TAG`). RestedXP keeps the tag on the step; the addon tells the
  party where each character is from it and warns when they drift apart (see
  `addon/WoWGuideMaker/README.md`, "Playing together");
- `.xp N >>Reach level N first` on an accept the route reaches only just in time (the quest's
  minimum level equals the predicted level). Predicted levels drift from real ones, so the
  step waits until the player really is that level. The Markdown guide says "(needs level N)".

**Not tested in game yet.** Objective indexes follow our import order. That may differ from the
game's quest log order for quests with several objective types. A step completes when all of
its objectives are done either way, so only the text shown next to each objective could be off.

Still to come:

- notes like "you should be level 23 here", so the player can see whether they're ahead of
  or behind the plan.

## Re-planning

The planner must start from any state, not just level 1: re-planning mid-route from a real
character snapshot, with adjustments such as skipped quests or slow camps, is a core goal.
The level-segment design already plans from a handoff state; re-planning feeds it the
snapshot. See [replanning.md](replanning.md).
