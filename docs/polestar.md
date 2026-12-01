# Polestar

Polestar Guides is another guide project for World of Warcraft: Forever, and the closest one to
ours. Looked at on 2026-12-01 (addon 0.4.4.2, forever-db 2026.11.2); nothing here is acted on
yet. The player: "Write it down in docs but don't action anything yet."

- CurseForge: <https://www.curseforge.com/wow/addons/polestar> (1.1 million downloads in its
  first month)
- Source: <https://github.com/fitzforge/polestar> (default branch `next`; GPL-3.0 with extra
  permissions, `LICENSE-EXCEPTION.md`)
- Site: <https://polestar.guide>

## What it is

- **An addon with its own guide window**, not RestedXP guides. Goals tick off when the game
  confirms them, and an arrow walks the real paths between them (Leffe's navigation maps and
  Polestar's own walking grid, with a router that started from Cillian Berragan's Shortest
  Path Forever).
- **"While you're here":** kills, items and hand-ins from other steps show up, and count, when
  the player is near them.
- **One route per faction**, 1 to 60: each race from its own start (Zephras Isle for the
  Skyborne), then one shared Horde route and one shared Alliance route, through the
  Riverglades and Shen'dralas.
- **Far beyond leveling:** class quests, professions, reputations, mounts and pets, dungeons and
  attunements, a lookup for any item, NPC or quest, gear advice, rares, "play together"
  (friends' progress, sharing quests, syncing a step), nine languages, a desktop client that
  installs and updates it, and community guides.
- **Polestar Recorder** (optional, on by default in the client): kill pace, drops, flight times
  and quest runs from players, without character, realm or account names. About 14,000
  sessions from 743 players by mid-November.

## How its routes are made

"Polestar Forge", in Rust (`rust/crates/forge-*`: data, world, nav, sim, route search,
writer, judge, wasm, release), runs from the installed game to checked guides:

1. Reference data from the client's tables, QuestieDB and its own corrections.
2. A world model of every quest a faction can take, with the work each objective takes; elite
   and group quests with a solo way past (grinding instead); quests started by rare drops
   optional.
3. Every walk priced on the terrain.
4. A route search from the order players knew, keeping a change only when every step stays
   possible (quest available, flight path learnt, hearthstone ready, log room, every fix from
   a player's report) and, on the shared route, no race gets slower.
5. The writer: one sweep through each town, training on the way, hearths an hour apart.
6. A route check that plays the written guide for every race and class and refuses a step that
   can't be done as written.

**Since 0.4.0 the routes are tuned by hand**, zone by zone, every edit kept as a record next to
the guide (`data/route-fixes.json`, `data/guide-fixes.json`) so the next build keeps it. A change
is weighed, in order: mobs at the player's level (nothing 2 or more levels above), flow (no
walking back, hand-ins where the route passes), questing over grinding, and time last.

## How WoWGuideMaker differs

Polestar gives everyone one good route and has the players. What it doesn't do is plan for one
character or one group:

| | Polestar | WoWGuideMaker |
|---|---|---|
| The route | One per faction, hand-tuned | Planned for the character from where it is (quests done, the log, hearthstone, flight paths) to the level chosen, and re-planned mid-route |
| Groups | Shows friends' progress, shares quests | One guide for a pair or party, each character's own steps, starts apart that meet, group drop and kill-credit rules |
| Choices | Skip a step, pick a start | Dungeons along the way, skipped quests re-planned around, target level |
| Where | Its own window and arrow | A web planner; guides into RestedXP through our addon |

Ideas worth noting: the danger rule as a gate (mobs 2+ levels above the player around a goal),
the priority order above, and recorded runs checked against the level model.

## What we could use

### forever-db (`forever-db/` in its repository)

An open database of Forever's quests, NPCs, objects, items and spawns, built by Forge from the
client and independent open sources, released as `YYYY.MM.N` (tag `data-v…`, with a zip and a
sqlite file attached), one JSON object per line per table. The tables (`quest*`, `npc`,
`object`, `item`, `item_source`, `spawn`, `ui_map`) are **GPL-3.0**, like this project; its own
layer (`mechanic`, `step`, `note`: how a quest is done, in its words) is **CC BY 4.0**. The
game's own words (names, titles, objective lines) stay Blizzard's.

- **Objective counts** (`quest_objective.jsonl`: quest, n, kind, target, count). We guess ours
  from the quest text (3,425) or default to 1 (437). Theirs agree with what the player's log
  showed (Between a Rock and a Thistlefur: 12 of each) and show a mistake in ours: Cenarius'
  Legacy has three objectives of 4, our data two. Valuable Vantages' three are `event`s, as we
  now read them.
- **Map frames** (`ui_map.jsonl`: each map's frame in world yards, 59 maps): what only our
  in-game dump (`addon/WoWGuideMakerDump`) gives us now.
- **Spawns** with heights where known, and item sources with chances where a designed loot
  table gives one.

### Recorded data (`data/recorded/` in its repository)

The pace data itself is not published (the player asked). The recordings (every kill with its
XP, loot windows, deaths, flights, `/played`) go to Polestar's server, and the maintainer pulls
them into a private archive that "never leaves the maintainer's PC" (`docs/forge/learn.md`);
`data/recordings/` in the repository is empty. Kill pace, drop rates and flight times feed its
level model and route checks there; in public only their result shows (`data/route-levels.json`,
each guide's arrival and exit levels), and the server's `GET /v1/stats` gives totals.

What `forge record learn` publishes from the archive, fact by fact with how many players back
it, is `data/recorded/`:

- `escorts.json`: each escort's time, how often it fails and over how many runs (quest 28:
  255 s, 7% failed, 14 runs), where our escort timing (`TimeModel::escort_*`) is a guess marked
  to verify;
- `quests.json`: where each objective is actually done (a spot with its radius, and how many
  players back it), for the quests Forever added and, with `--scope all`, every quest: better
  places for our camps than spawns alone;
- prerequisites and minimum levels of the quests Forever added.

The repository's licence covers it (GPL-3.0). Its `meta.json` also credits EG Link's Forever
output (<https://github.com/JIVESCORP/eg-link-output-wowf>, Efficient Games, CC BY 4.0): where
players' objectives progressed on the live client, a source we could read directly.

For pace we have our own: the addon's event log (`/played` at each accept, turn-in and level-up)
and `wgm replan --use-pace`, so far from one pair of characters. Polestar's maintainer has
thousands of sessions; asking for aggregated kill times by mob level, drop rates with sample
sizes and flight times is open too.

Using any of it means a new source in the dataset's provenance (`Source::…`), with its version,
and its credit in docs/data-sources.md and the web app's footer.

### Writing Polestar guides

Polestar takes guides from outside, two ways (`docs/PACK_FORMAT.md`, `docs/GUIDE_FORMAT.md`):

- **Import strings**, pasted in game under Settings, Community guides, Import a guide:
  `!PS1!<Adler-32 of the payload, 8 hex digits>!<base64 of the zlib-compressed JSON>`, the JSON
  being `{ format, license, guide, frames }` (`guide` as its `RegisterGuide` takes it). At most
  50,000 characters, 256 KB of payload and **60 steps** a string; the id is `<author>/<name>`;
  `next` must name one of Polestar's guides or one already imported, so a long plan would go
  in parts, imported last part first. Read as data only, every key checked.
- **A community addon** (a pack: `pack.json`, `## X-Polestar-Format` in its TOC, guides
  registered through its API), compiled by `forge guide compile` from `.guide` text files.
  Its licence exception lets guide packs and import strings from its tools be distributed under
  any terms.

So WoWGuideMaker could write its personal and group plans as Polestar guides: the player would
get Polestar's arrow on real paths and its goals ticking off, from a plan made for them.

## Open

Nothing above is done. To decide:

- Import forever-db's objective counts, map frames and the recorded escort times (and which
  release to follow).
- Write Polestar guides as well as, or instead of, RestedXP guides.
