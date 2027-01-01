//! Precomputed facts about the dataset the simulator needs often: where each NPC and object
//! is found in useful numbers (hotspots), and quest XP with estimates for missing values.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Dataset;
use model::DropChance;
use model::DungeonId;
use model::Endpoint;
use model::FactionId;
use model::ItemId;
use model::ItemSource;
use model::MapId;
use model::NAMED_SPAWNS;
use model::NpcId;
use model::ObjectId;
use model::Objective;
use model::Pass;
use model::Position;
use model::Quest;
use model::QuestId;
use model::Reputation;
use model::Source;
use model::Standing;

/// Spawns within this many yards of a cluster's center belong to it.
pub const CLUSTER_RADIUS: f32 = 200.0;

/// A mob counts as dropping an item when it drops it at no less than this share of the item's
/// best dropper's chance ([`World::fair_drop`]): Elder Mottled Boars drop Fizzle's Claw once
/// in 40,000 kills (1% as [`expected_chance`] has it), Fizzle Darkstorm 88 times in 100.
/// Those boars were killed on the way for it, and fought at for the rest of an expected
/// claw.
pub const FAIR_DROP_SHARE: f32 = 0.1;

/// The cells [`World::hostile_near`] files hostile spawns in, in yards.
const HOSTILE_CELL: f32 = 50.0;

/// A group of spawns close enough to work through in one visit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hotspot {
    /// The middle of its spawns: the area a guide map shows.
    pub center: Position,
    /// The spawn nearest the middle, where walks there end. The middle itself may be off the
    /// spawns' ground: Stolen Freewind Supplies lie on the floors of Roguefeather Den, but
    /// their middle is on the cliff over it, which the graph reaches only from the Feralas rim
    /// (the player, of a 4.7 km way there: "look at this path, it is insane").
    pub at: Position,
    pub count: u16,
    /// Average distance from a spawn to its nearest neighbour in the cluster, in yards.
    pub spacing: f32,
    /// Distance from the center to the farthest spawn, in yards (at least `MIN_RADIUS`): the
    /// area a guide map shows.
    pub radius: f32,
}

/// Smallest radius of a hotspot: a single spawn still covers a little ground.
const MIN_RADIUS: f32 = 15.0;

/// A dropper's camps where other kinds of mob drop the same item too, worked together (Satyr
/// Horns: four kinds of satyr at Bleakheart Hollow; the player: "they drop from many
/// different satyrs"): each of its hotspots, counting every kind there worth killing (its drop
/// chance at least half the best there), with each kind's spawns there and its chance.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DropCamps {
    pub spots: Vec<Hotspot>,
    /// For each of `spots`: (kind, its spawns there, its expected drop chance).
    pub kinds: Vec<Vec<(NpcId, u16, f32)>>,
}

impl DropCamps {
    /// The kinds worked at a spot of these camps.
    pub fn kinds_at(&self, spot: &Hotspot) -> &[(NpcId, u16, f32)] {
        self.spots
            .iter()
            .position(|other| other.center == spot.center)
            .map_or(&[], |index| &self.kinds[index])
    }

    /// These camps with only the kinds `keep` takes: each spot counts their spawns, spaced
    /// wider to match, and spots left with none are dropped.
    pub fn keeping(&self, keep: impl Fn(NpcId) -> bool) -> DropCamps {
        let mut camps = DropCamps::default();
        for (spot, kinds) in self.spots.iter().zip(&self.kinds) {
            let kept: Vec<(NpcId, u16, f32)> = kinds
                .iter()
                .copied()
                .filter(|&(npc, _, _)| keep(npc))
                .collect();
            let count: u16 = kept.iter().map(|&(_, count, _)| count).sum();
            if count == 0 {
                continue;
            }
            let spacing = spot.spacing * (f32::from(spot.count) / f32::from(count)).sqrt();
            camps.spots.push(Hotspot {
                count,
                spacing,
                ..*spot
            });
            camps.kinds.push(kept);
        }
        camps
    }
}

/// The dataset plus derived lookups. Build once and share.
#[derive(Debug)]
pub struct World<'a> {
    pub data: &'a Dataset,
    npc_hotspots: BTreeMap<NpcId, Vec<Hotspot>>,
    object_hotspots: BTreeMap<ObjectId, Vec<Hotspot>>,
    /// Items quests ask for or start from that several kinds of mob drop: each dropper's
    /// camps, where some other kind stands too.
    item_camps: BTreeMap<(ItemId, NpcId), DropCamps>,
    quest_xp: BTreeMap<QuestId, (u32, bool)>,
    /// Items each NPC drops, with the chance per kill.
    npc_drops: BTreeMap<NpcId, Vec<(ItemId, f32)>>,
    /// Each dropped item's best chance per kill, of any NPC.
    best_drop: BTreeMap<ItemId, f32>,
    /// Items each object gives, with the chance per use.
    object_drops: BTreeMap<ObjectId, Vec<(ItemId, f32)>>,
    /// See [`World::quest_difficulty`].
    quest_difficulty: BTreeMap<QuestId, u8>,
    /// Where each NPC found inside a dungeon has its spawns placed (the dungeon's entrances):
    /// those spawns stand for ones inside, which only a run reaches.
    inside_npcs: BTreeMap<NpcId, Vec<Position>>,
    /// How many of an item a run of a dungeon can be counted on for ([`dungeon_yields`]).
    dungeon_yields: BTreeMap<(DungeonId, ItemId), f32>,
    /// Quests started inside each dungeon ([`World::dungeon_starts`]): taken during the run.
    dungeon_starts: BTreeMap<DungeonId, Vec<QuestId>>,
    /// Named mobs roaming between a few spawn points, one alive at a time: where to look for
    /// each (see [`World::roaming`]).
    roaming: BTreeMap<NpcId, Vec<Position>>,
    /// The quests that are steps of each quest ([`model::Quest::parent`]), in id order.
    children: BTreeMap<QuestId, Vec<QuestId>>,
    /// See [`World::follow_ups`].
    follow_ups: BTreeMap<QuestId, Vec<QuestId>>,
    /// See [`World::sure_starters`].
    sure_starters: BTreeMap<NpcId, Vec<ItemId>>,
    /// See [`World::auctioneers`].
    auctioneers: Vec<NpcId>,
    /// See [`World::door_keys`].
    door_keys: BTreeSet<ItemId>,
    /// See [`World::door_passes`].
    door_passes: BTreeSet<Pass>,
    /// What a kill of each mob gives, by faction ([`model::Reputation::killed`]).
    kill_reputation: BTreeMap<NpcId, Vec<(FactionId, f32)>>,
    /// See [`World::hostile_near`]: spawns by `HOSTILE_CELL` cell.
    hostile: HostileCells,
    /// See [`World::no_way_round`].
    no_way_round: BTreeSet<(NpcId, usize)>,
}

impl<'a> World<'a> {
    pub fn new(data: &'a Dataset) -> Self {
        let mut inside_npcs: BTreeMap<NpcId, Vec<Position>> = BTreeMap::new();
        let mut inside_objects: BTreeMap<ObjectId, Vec<Position>> = BTreeMap::new();
        for dungeon in data.dungeons.values() {
            for npc in &dungeon.npcs {
                inside_npcs
                    .entry(*npc)
                    .or_default()
                    .extend(&dungeon.entrances);
            }
            for object in &dungeon.objects {
                inside_objects
                    .entry(*object)
                    .or_default()
                    .extend(&dungeon.entrances);
            }
        }
        // Hotspots are for work outside: spawns standing for ones inside a dungeon are left out.
        let outside = |spawns: &[Position], inside: Option<&Vec<Position>>| -> Vec<Position> {
            spawns
                .iter()
                .filter(|spawn| inside.is_none_or(|inside| !inside.contains(spawn)))
                .copied()
                .collect()
        };
        let npc_hotspots: BTreeMap<NpcId, Vec<Hotspot>> = data
            .npcs
            .values()
            .map(|npc| {
                let spawns = outside(&npc.spawns, inside_npcs.get(&npc.id));
                (npc.id, clusters(&spawns))
            })
            .collect();
        let roaming = roaming_npcs(data)
            .into_iter()
            .filter_map(|npc| {
                let spots = apart(&outside(&data.npc(npc)?.spawns, inside_npcs.get(&npc)));
                (spots.len() > 1).then_some((npc, spots))
            })
            .collect();
        let object_hotspots: BTreeMap<ObjectId, Vec<Hotspot>> = data
            .objects
            .values()
            .map(|object| {
                let spawns = outside(&object.spawns, inside_objects.get(&object.id));
                (object.id, clusters(&spawns))
            })
            .collect();
        let quest_items: BTreeSet<ItemId> = data
            .quests
            .values()
            .flat_map(|quest| {
                let collected = quest
                    .objectives
                    .iter()
                    .filter_map(|objective| match objective {
                        Objective::Collect { item, .. } => Some(*item),
                        _ => None,
                    });
                let starters = quest.starts.iter().filter_map(|start| match start {
                    Endpoint::Item(item) => Some(*item),
                    _ => None,
                });
                collected.chain(starters).collect::<Vec<_>>()
            })
            .collect();
        let best_drop: BTreeMap<ItemId, f32> = data
            .items
            .values()
            .filter_map(|item| {
                let best = item
                    .sources
                    .iter()
                    .filter_map(|source| match source {
                        ItemSource::Drop { chance, .. } => Some(expected_chance(&chance.value)),
                        _ => None,
                    })
                    .fold(None, |best: Option<f32>, chance| {
                        Some(best.map_or(chance, |best| best.max(chance)))
                    })?;
                Some((item.id, best))
            })
            .collect();
        let fair = |item: ItemId, chance: f32| {
            chance >= FAIR_DROP_SHARE * best_drop.get(&item).copied().unwrap_or(0.0)
        };
        let mut item_camps = BTreeMap::new();
        for id in quest_items {
            let Some(item) = data.item(id) else {
                continue;
            };
            let droppers: Vec<(NpcId, f32, Vec<Position>)> = item
                .sources
                .iter()
                .filter_map(|source| match source {
                    ItemSource::Drop { npc, chance }
                        if fair(id, expected_chance(&chance.value)) =>
                    {
                        let found = data.npc(*npc)?;
                        let spawns = distinct(&outside(&found.spawns, inside_npcs.get(npc)));
                        Some((*npc, expected_chance(&chance.value), spawns))
                    }
                    _ => None,
                })
                .collect();
            if droppers.len() < 2 {
                continue;
            }
            for (npc, _, _) in &droppers {
                let hotspots = npc_hotspots.get(npc).map_or(&[][..], Vec::as_slice);
                if let Some(camps) = drop_camps(*npc, hotspots, &droppers) {
                    item_camps.insert((id, *npc), camps);
                }
            }
        }
        let mut children: BTreeMap<QuestId, Vec<QuestId>> = BTreeMap::new();
        let mut follow_ups: BTreeMap<QuestId, Vec<QuestId>> = BTreeMap::new();
        for quest in data.quests.values() {
            if let Some(parent) = quest.parent {
                children.entry(parent).or_default().push(quest.id);
            }
            let before = &quest.prerequisites;
            let mut opened_by: Vec<QuestId> = before
                .all_of
                .iter()
                .chain(&before.any_of)
                .copied()
                .collect();
            opened_by.sort_unstable();
            opened_by.dedup();
            for earlier in opened_by {
                follow_ups.entry(earlier).or_default().push(quest.id);
            }
        }
        let mut npc_drops: BTreeMap<NpcId, Vec<(ItemId, f32)>> = BTreeMap::new();
        let mut object_drops: BTreeMap<ObjectId, Vec<(ItemId, f32)>> = BTreeMap::new();
        for item in data.items.values() {
            for source in &item.sources {
                match source {
                    // Kills of a kind that hardly drops it don't count towards it.
                    ItemSource::Drop { npc, chance }
                        if fair(item.id, expected_chance(&chance.value)) =>
                    {
                        npc_drops
                            .entry(*npc)
                            .or_default()
                            .push((item.id, expected_chance(&chance.value)));
                    }
                    ItemSource::Drop { .. } => {}
                    ItemSource::Object { object, chance } => {
                        object_drops
                            .entry(*object)
                            .or_default()
                            .push((item.id, expected_chance(&chance.value)));
                    }
                    ItemSource::Vendor { .. }
                    | ItemSource::WorldDrop { .. }
                    | ItemSource::Auction { .. } => {}
                }
            }
        }
        let mut sure_starters: BTreeMap<NpcId, Vec<ItemId>> = BTreeMap::new();
        for quest in data.quests.values() {
            for start in &quest.starts {
                let Endpoint::Item(id) = start else {
                    continue;
                };
                let Some(item) = data.item(*id).filter(|item| sure_drop(item)) else {
                    continue;
                };
                for source in &item.sources {
                    if let ItemSource::Drop { npc, .. } = source {
                        let items = sure_starters.entry(*npc).or_default();
                        if !items.contains(id) {
                            items.push(*id);
                        }
                    }
                }
            }
        }
        let hostile = hostile_spawns(data, &inside_npcs, &roaming);
        let no_way_round = hostile
            .values()
            .flatten()
            .filter(|(npc, index)| {
                data.npc(*npc)
                    .and_then(|npc| npc.spawns.get(*index))
                    .is_some_and(|spawn| {
                        data.navigation
                            .iter()
                            .any(|graph| graph.map == spawn.map && graph.blocks(spawn.x, spawn.y))
                    })
            })
            .copied()
            .collect();
        let found_outside = |item: &model::Item| {
            item.sources.iter().any(|source| match source {
                ItemSource::Drop { npc, chance } => {
                    fair(item.id, expected_chance(&chance.value))
                        && npc_hotspots.get(npc).is_some_and(|camps| !camps.is_empty())
                }
                ItemSource::Object { object, .. } => object_hotspots
                    .get(object)
                    .is_some_and(|camps| !camps.is_empty()),
                ItemSource::Vendor { npc } => {
                    data.npc(*npc).is_some_and(|npc| !npc.spawns.is_empty())
                }
                ItemSource::WorldDrop { .. } | ItemSource::Auction { .. } => false,
            })
        };
        let dungeon_yields = dungeon_yields(data, &found_outside);
        let mut dungeon_starts: BTreeMap<DungeonId, Vec<QuestId>> = BTreeMap::new();
        for dungeon in data.dungeons.values() {
            let drops_inside = |item: &ItemId| {
                dungeon_yields
                    .get(&(dungeon.id, *item))
                    .is_some_and(|found| *found >= 1.0)
            };
            // Found here, and every spawn of it stands for one inside.
            let only_here =
                |spawns: &[Position]| spawns.iter().all(|spawn| dungeon.is_inside(spawn));
            let given_inside = |npc: &NpcId| {
                dungeon.npcs.contains(npc)
                    && data.npc(*npc).is_some_and(|npc| only_here(&npc.spawns))
            };
            let found_inside = |object: &ObjectId| {
                dungeon.objects.contains(object)
                    && data
                        .object(*object)
                        .is_some_and(|object| only_here(&object.spawns))
            };
            let starts: Vec<QuestId> = data
                .quests
                .values()
                .filter(|quest| {
                    quest.starts.iter().any(|start| match start {
                        Endpoint::Item(item) => drops_inside(item),
                        Endpoint::Npc(npc) => given_inside(npc),
                        Endpoint::Object(object) => found_inside(object),
                    })
                })
                .map(|quest| quest.id)
                .collect();
            if !starts.is_empty() {
                dungeon_starts.insert(dungeon.id, starts);
            }
        }
        Self {
            data,
            npc_hotspots,
            object_hotspots,
            item_camps,
            quest_xp: estimate_quest_xp(data),
            npc_drops,
            best_drop,
            object_drops,
            quest_difficulty: data
                .quests
                .values()
                .map(|quest| (quest.id, difficulty(data, &hostile, quest)))
                .collect(),
            inside_npcs,
            dungeon_yields,
            dungeon_starts,
            roaming,
            hostile,
            no_way_round,
            children,
            follow_ups,
            sure_starters,
            auctioneers: data
                .npcs
                .values()
                .filter(|npc| npc.services.contains(&model::Service::Auctioneer))
                .filter(|npc| !npc.spawns.is_empty())
                .map(|npc| npc.id)
                .collect(),
            door_keys: data
                .navigation
                .iter()
                .flat_map(|graph| graph.door_keys())
                .collect(),
            door_passes: data
                .navigation
                .iter()
                .flat_map(|graph| graph.door_passes())
                .collect(),
            kill_reputation: {
                let mut kills: BTreeMap<NpcId, Vec<(FactionId, f32)>> = BTreeMap::new();
                for reputation in &data.reputations {
                    for npc in &reputation.killed {
                        kills
                            .entry(*npc)
                            .or_default()
                            .push((reputation.faction, reputation.kill.value as f32));
                    }
                }
                kills
            },
        }
    }

    /// What lets one through walls on the navigation graphs: keys (the Key to Searing Gorge,
    /// whoever holds it opening the gate for the group) and standings (Timbermaw Hold's
    /// tunnels, which everyone in the group needs).
    pub fn door_passes(&self) -> &BTreeSet<Pass> {
        &self.door_passes
    }

    /// The faction, when its standing opens a way ([`model::Reputation`]).
    pub fn reputation(&self, faction: FactionId) -> Option<&Reputation> {
        self.data
            .reputations
            .iter()
            .find(|reputation| reputation.faction == faction)
    }

    /// The standing that lets one through the faction's walls: the lowest any of them needs
    /// (Unfriendly, for Timbermaw Hold's tunnels).
    pub fn gate(&self, faction: FactionId) -> Option<Standing> {
        self.door_passes
            .iter()
            .filter_map(|pass| match pass {
                Pass::Standing(of, standing) if *of == faction => Some(*standing),
                _ => None,
            })
            .min()
    }

    /// What one kill of `npc` gives, by faction: Felwood's Deadwood furbolgs, Timbermaw Hold.
    pub fn kill_reputation(&self, npc: NpcId) -> &[(FactionId, f32)] {
        self.kill_reputation.get(&npc).map_or(&[], Vec::as_slice)
    }

    /// The keys that open locked doors on the navigation graphs (the Key to Searing Gorge): a
    /// group with one among them goes through ([`crate::Simulator`]'s travel networks).
    pub fn door_keys(&self) -> &BTreeSet<ItemId> {
        &self.door_keys
    }

    /// Items starting a quest that every kill of `npc` gives everyone ([`sure_drop`]): a
    /// named mob's, such as Broodmother Valraxx's Bloody Parchment.
    pub fn sure_starters(&self, npc: NpcId) -> &[ItemId] {
        self.sure_starters.get(&npc).map_or(&[], Vec::as_slice)
    }

    /// The quests that are steps of `quest` ([`model::Quest::parent`]), in id order.
    pub fn children(&self, quest: QuestId) -> &[QuestId] {
        self.children.get(&quest).map_or(&[], Vec::as_slice)
    }

    /// The quests `quest` opens: those it is a prerequisite of (all of or any of), in id order.
    /// Journey to the Marsh opens Items of Power and Hidden Secrets.
    pub fn follow_ups(&self, quest: QuestId) -> &[QuestId] {
        self.follow_ups.get(&quest).map_or(&[], Vec::as_slice)
    }

    /// Whether the work of `quest` waits for a step of it not among `completed`: Mokk the
    /// Savage comes only once Witch Doctor Unbagwa has the fangs.
    pub fn waits(&self, completed: &BTreeSet<QuestId>, quest: QuestId) -> bool {
        self.children(quest)
            .iter()
            .any(|child| !completed.contains(child))
    }

    /// Where to look for a named mob roaming between a few spawn points, one alive at a time
    /// (Owatanka; the player: "Owatanka can spawn in many places"): its spots, more than one,
    /// when it is one (see `roaming_npcs`).
    pub fn roaming(&self, npc: NpcId) -> Option<&[Position]> {
        self.roaming.get(&npc).map(Vec::as_slice)
    }

    /// Spawns of mobs that attack on sight in the cells within `reach` yards of the line from
    /// `from` to `to` (on its map), as NPC and spawn index, some further off: the caller
    /// measures. Mobs friendly to no faction, with no services, that no quest starts at,
    /// ends at or sends you to (a quest giver isn't fought), not elite (gone round), not
    /// roaming, outside dungeons; QuestieDB has neutral beasts, which attack only when
    /// attacked, friendly to both factions. In cell order, each cell's in spawn order.
    pub fn hostile_near(&self, from: &Position, to: &Position, reach: f32) -> Vec<(NpcId, usize)> {
        if from.map != to.map {
            return Vec::new();
        }
        let cell = |value: f32| (value / HOSTILE_CELL).floor() as i32;
        let (x0, x1) = (
            cell(from.x.min(to.x) - reach),
            cell(from.x.max(to.x) + reach),
        );
        let (y0, y1) = (
            cell(from.y.min(to.y) - reach),
            cell(from.y.max(to.y) + reach),
        );
        // A cell whose centre is further from the leg than this holds no spawn in reach.
        let beyond = reach + HOSTILE_CELL * std::f32::consts::FRAC_1_SQRT_2;
        let mut found = Vec::new();
        for x in x0..=x1 {
            for (&(map, x, y), spawns) in self.hostile.range((from.map, x, y0)..=(from.map, x, y1))
            {
                let centre = Position::new(
                    map,
                    (x as f32 + 0.5) * HOSTILE_CELL,
                    (y as f32 + 0.5) * HOSTILE_CELL,
                );
                if crate::simulator::offset_from_segment(from, to, &centre)
                    .is_some_and(|offset| offset <= beyond)
                {
                    found.extend(spawns);
                }
            }
        }
        found
    }

    /// Whether a mob that attacks on sight stands where the ground leaves no way round it
    /// (its graph's [`NavGraph::blocks`](model::navigation::NavGraph::blocks), from `wgm
    /// terrain docks`): a run past it fights it, where one past any other goes round.
    pub fn no_way_round(&self, npc: NpcId, spawn: usize) -> bool {
        self.no_way_round.contains(&(npc, spawn))
    }

    /// Where the mobs [`World::hostile_near`] finds stand on `map`, each place once, in
    /// order: for `wgm terrain docks` to find those with no way round.
    pub fn hostile_places(&self, map: MapId) -> Vec<Position> {
        let mut places: Vec<Position> = self
            .hostile
            .range((map, i32::MIN, i32::MIN)..=(map, i32::MAX, i32::MAX))
            .flat_map(|(_, spawns)| spawns)
            .filter_map(|(npc, index)| self.data.npc(*npc)?.spawns.get(*index).copied())
            .collect();
        places.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        places.dedup();
        places
    }

    /// Whether this spawn of an NPC stands for one inside a dungeon (placed at its entrance).
    pub fn inside_spawn(&self, npc: NpcId, spawn: &Position) -> bool {
        self.inside_npcs
            .get(&npc)
            .is_some_and(|inside| inside.contains(spawn))
    }

    /// Whether an NPC is found only inside dungeons: every spawn stands for one inside.
    pub fn only_inside(&self, npc: NpcId) -> bool {
        self.inside_npcs.contains_key(&npc)
            && self.data.npc(npc).is_some_and(|found| {
                found
                    .spawns
                    .iter()
                    .all(|spawn| self.inside_spawn(npc, spawn))
            })
    }

    /// Quests started inside this dungeon, in id order: by an item that drops there, or by an
    /// NPC or object found only there (Willix the Importer, at the end of Razorfen Kraul; the
    /// player: "It is from inside the dungeon after the last boss").
    pub fn dungeon_starts(&self, dungeon: DungeonId) -> &[QuestId] {
        self.dungeon_starts.get(&dungeon).map_or(&[], Vec::as_slice)
    }

    /// Whether a run of this dungeon does the objective: its kill, object, word or use is found
    /// inside, its items drop there often enough to count on ([`dungeon_yields`]), or its spot
    /// or escort's end is one the run reaches ([`model::Dungeon::reaches`]).
    pub fn done_inside(&self, dungeon: &model::Dungeon, objective: &Objective) -> bool {
        let npc = |npc: &NpcId| dungeon.npcs.binary_search(npc).is_ok();
        let object = |object: &ObjectId| dungeon.objects.binary_search(object).is_ok();
        match objective {
            Objective::Kill { npc: id, .. }
            | Objective::Talk { npc: id }
            | Objective::UseOn { npc: id, .. } => npc(id),
            Objective::KillAny { npcs, .. } => npcs.iter().any(npc),
            Objective::Interact { object: id, .. } => object(id),
            Objective::Collect { item, count } => self
                .dungeon_yields
                .get(&(dungeon.id, *item))
                .is_some_and(|found| *found >= f32::from(count.value)),
            Objective::Explore {
                position: spot,
                radius,
                ..
            }
            | Objective::Escort {
                to: spot, radius, ..
            } => dungeon.reaches(spot, *radius),
            Objective::Cast { .. } => false,
        }
    }

    /// The boss a run must summon for the objective ([`model::Summon`]), when all it is done
    /// on is that one: Gahz'rilla's Electrified Scale, which only Gahz'rilla drops.
    pub fn summoned<'d>(
        &self,
        dungeon: &'d model::Dungeon,
        objective: &Objective,
    ) -> Option<&'d model::Summon> {
        if dungeon.summons.is_empty() {
            return None;
        }
        let mut on: Vec<NpcId> = Vec::new();
        match objective {
            Objective::Kill { npc, .. }
            | Objective::Talk { npc }
            | Objective::UseOn { npc, .. } => on.push(*npc),
            Objective::KillAny { npcs, .. } => on.extend(npcs),
            Objective::Collect { item, .. } => {
                for source in &self.data.item(*item)?.sources {
                    match source {
                        ItemSource::Drop { npc, .. } => on.push(*npc),
                        ItemSource::Object { .. }
                        | ItemSource::Vendor { .. }
                        | ItemSource::WorldDrop { .. }
                        | ItemSource::Auction { .. } => return None,
                    }
                }
            }
            Objective::Interact { .. }
            | Objective::Explore { .. }
            | Objective::Escort { .. }
            | Objective::Cast { .. } => return None,
        }
        let summon = dungeon.summon(*on.first()?)?;
        on.iter().all(|npc| *npc == summon.npc).then_some(summon)
    }

    /// The summoning a boss is summoned with this item for, in any dungeon.
    pub fn summon_by(&self, item: ItemId) -> Option<&'a model::Summon> {
        self.data
            .dungeons
            .values()
            .flat_map(|dungeon| &dungeon.summons)
            .find(|summon| summon.item == item)
    }

    /// The summoning whose item is made from this one: the Sacred Mallet, for Gahz'rilla's.
    pub fn summon_from(&self, item: ItemId) -> Option<&'a model::Summon> {
        self.data
            .dungeons
            .values()
            .flat_map(|dungeon| &dungeon.summons)
            .find(|summon| summon.from == item)
    }

    /// The items a plan counts on having in the bags ([`crate::MemberState::held`]): those
    /// starting a quest, those a quest's work needs first ([`model::Quest::needs`]), those a
    /// boss is summoned with and what they are made from ([`model::Summon`]), and the keys of
    /// locked doors ([`World::door_keys`]). A character's snapshot starts it holding the ones
    /// it has.
    pub fn bag_items(&self) -> BTreeSet<ItemId> {
        let quests = self.data.quests.values().flat_map(|quest| {
            let starters = quest.starts.iter().filter_map(|start| match start {
                Endpoint::Item(item) => Some(*item),
                _ => None,
            });
            starters.chain(quest.needs.iter().copied())
        });
        let summons = self
            .data
            .dungeons
            .values()
            .flat_map(|dungeon| &dungeon.summons)
            .flat_map(|summon| [summon.item, summon.from]);
        quests
            .chain(summons)
            .chain(self.door_keys.iter().copied())
            .collect()
    }

    /// The level a quest really asks for: its own level, or that of the mobs you fight for it,
    /// if higher (the player: "The level of the quest isn't what is important. It is the mobs
    /// you will fight in that area"). The top level of the mobs its objectives are done on: The
    /// Zhevra is level 13, but its Zhevra Runners are 13 to 14: 14. For items, the easiest mobs
    /// with at least half the best drop chance. Round places it sends you to without a fight
    /// (objects to loot or use, a spot to explore, someone to talk to), the mobs there
    /// ([`mobs_around`]). Mobs below the quest's level don't lower it: QuestieDB has many of
    /// Forever's at level 1 (Sickening Lights' Twilight Ritual Circles, level 40's).
    pub fn quest_difficulty(&self, id: QuestId) -> u8 {
        self.quest_difficulty
            .get(&id)
            .copied()
            .unwrap_or_else(|| self.data.quest(id).map_or(0, |quest| quest.level))
    }

    /// Whether a mob dropping `item` at `chance` a kill (as [`expected_chance`] has it)
    /// counts as dropping it: at least [`FAIR_DROP_SHARE`] of the item's best dropper's
    /// chance. The others aren't killed for it, on the way or at their camps, and their
    /// kills don't count towards it ([`World::npc_drops`] leaves them out).
    pub fn fair_drop(&self, item: ItemId, chance: f32) -> bool {
        chance > 0.0
            && chance >= FAIR_DROP_SHARE * self.best_drop.get(&item).copied().unwrap_or(0.0)
    }

    /// The items an NPC drops ([`World::fair_drop`]), with the expected chance a kill.
    pub fn npc_drops(&self, npc: NpcId) -> &[(ItemId, f32)] {
        self.npc_drops.get(&npc).map_or(&[], Vec::as_slice)
    }

    /// Whether killing any of `mobs` counts towards an objective of `quest`: one it asks to
    /// kill, or that drops an item it asks for ([`World::npc_drops`]).
    pub fn wants_any(&self, quest: &Quest, mobs: &BTreeSet<NpcId>) -> bool {
        quest.objectives.iter().any(|objective| match objective {
            Objective::Kill { npc, .. } => mobs.contains(npc),
            Objective::KillAny { npcs, .. } => npcs.iter().any(|npc| mobs.contains(npc)),
            Objective::Collect { item, .. } => mobs
                .iter()
                .any(|npc| self.npc_drops(*npc).iter().any(|(drop, _)| drop == item)),
            _ => false,
        })
    }

    /// Items an object gives, with the expected chance per use.
    pub fn object_drops(&self, object: ObjectId) -> &[(ItemId, f32)] {
        self.object_drops.get(&object).map_or(&[], Vec::as_slice)
    }

    pub fn npc_hotspots(&self, npc: NpcId) -> &[Hotspot] {
        self.npc_hotspots.get(&npc).map_or(&[], Vec::as_slice)
    }

    pub fn object_hotspots(&self, object: ObjectId) -> &[Hotspot] {
        self.object_hotspots.get(&object).map_or(&[], Vec::as_slice)
    }

    /// A dropper's camps where other kinds drop the item too; `None` where it stands alone.
    pub fn item_camps(&self, item: ItemId, npc: NpcId) -> Option<&DropCamps> {
        self.item_camps.get(&(item, npc))
    }

    /// Auction Houses' auctioneers, either faction's, in id order.
    pub fn auctioneers(&self) -> &[NpcId] {
        &self.auctioneers
    }

    /// Full-value quest XP, and whether it is an estimate (the data had none).
    pub fn quest_xp(&self, quest: QuestId) -> (u32, bool) {
        self.quest_xp.get(&quest).copied().unwrap_or((0, true))
    }
}

/// How many of each item quests ask for or start from a run of each dungeon can be counted on
/// for. As many as it takes when the item is found nowhere else, or a quest of the dungeon's
/// own asks for it: a full run gets them all (the group helps, and the player goes on until it
/// is done). An item found outside as well (`found_outside`) counts only for what the run's
/// kills are expected to drop: a mob or two inside that also carry Corrupted Kor Gems, once in
/// a thousand kills, don't make Blackfathom Deeps the place to get one (the player, of a run
/// for a Jade: "Jade is not something you can count on to drop").
fn dungeon_yields(
    data: &Dataset,
    found_outside: &dyn Fn(&model::Item) -> bool,
) -> BTreeMap<(DungeonId, ItemId), f32> {
    let items = |quest: &model::Quest| -> Vec<ItemId> {
        let started = quest.starts.iter().filter_map(|start| match start {
            Endpoint::Item(item) => Some(*item),
            _ => None,
        });
        let collected = quest
            .objectives
            .iter()
            .filter_map(|objective| match objective {
                Objective::Collect { item, .. } => Some(*item),
                _ => None,
            });
        started.chain(collected).collect()
    };
    let wanted: BTreeSet<ItemId> = data.quests.values().flat_map(items).collect();
    let mut yields = BTreeMap::new();
    for dungeon in data.dungeons.values() {
        let own: BTreeSet<ItemId> = dungeon
            .quests
            .iter()
            .filter_map(|id| data.quest(*id))
            .flat_map(items)
            .collect();
        // Every kind inside taken to be as common as the next.
        let kills = dungeon.run.as_ref().map_or(0.0, |run| {
            f32::from(run.kills) / dungeon.npcs.len().max(1) as f32
        });
        for item in wanted.iter().filter_map(|id| data.item(*id)) {
            let inside: Vec<f32> = item
                .sources
                .iter()
                .filter_map(|source| match source {
                    ItemSource::Drop { npc, chance } if dungeon.npcs.binary_search(npc).is_ok() => {
                        Some(kills * chance.value.chance)
                    }
                    ItemSource::Object { object, chance }
                        if dungeon.objects.binary_search(object).is_ok() =>
                    {
                        Some(chance.value.chance)
                    }
                    _ => None,
                })
                .collect();
            if inside.is_empty() {
                continue;
            }
            let found = if own.contains(&item.id) || !found_outside(item) {
                f32::INFINITY
            } else {
                inside.iter().sum()
            };
            yields.insert((dungeon.id, item.id), found);
        }
    }
    yields
}

/// Expected drop chance. With a known sample size this is the mean of a Beta posterior under a
/// uniform prior, so small samples are pulled towards 50% a little; never below 1%.
pub fn expected_chance(chance: &DropChance) -> f32 {
    let p = chance.chance.clamp(0.0, 1.0);
    let expected = match chance.samples {
        Some(samples) => {
            let samples = samples as f32;
            (p * samples + 1.0) / (samples + 2.0)
        }
        None => p,
    };
    expected.max(0.01)
}

/// Greedy clustering: repeatedly take the spawn with the most neighbours within
/// `CLUSTER_RADIUS`, and make it and those neighbours one hotspot. Largest first; ties go to
/// the spawn listed first.
///
/// Spawns at exactly the same spot are counted once: the data lists some twice, and two
/// can't stand in one place. Neighbours are found through a grid of `CLUSTER_RADIUS` cells,
/// so ore veins and herbs with thousands of spawns cluster quickly.
pub fn clusters(spawns: &[Position]) -> Vec<Hotspot> {
    let spawns = distinct(spawns);
    let grid = Grid::new(&spawns);
    let within = |a: &Position, b: &Position| a.distance(b).is_some_and(|d| d <= CLUSTER_RADIUS);
    let mut alive = vec![true; spawns.len()];
    let mut neighbours: Vec<usize> = spawns
        .iter()
        .map(|a| grid.near(a).filter(|&b| within(a, &spawns[b])).count())
        .collect();
    let mut left = spawns.len();
    let mut hotspots = Vec::new();
    while left > 0 {
        let mut seed: Option<usize> = None;
        for index in (0..spawns.len()).filter(|&index| alive[index]) {
            if seed.is_none_or(|best| neighbours[index] > neighbours[best]) {
                seed = Some(index);
            }
        }
        let Some(seed) = seed else { break };
        let seed = spawns[seed];
        let mut members: Vec<usize> = grid
            .near(&seed)
            .filter(|&index| alive[index] && within(&seed, &spawns[index]))
            .collect();
        members.sort_unstable();
        for &member in &members {
            alive[member] = false;
        }
        left -= members.len();
        for &member in &members {
            for other in grid.near(&spawns[member]) {
                if alive[other] && within(&spawns[member], &spawns[other]) {
                    neighbours[other] -= 1;
                }
            }
        }

        let positions: Vec<Position> = members.iter().map(|&index| spawns[index]).collect();
        let count = positions.len() as f32;
        let center = Position::new(
            seed.map,
            positions.iter().map(|p| p.x).sum::<f32>() / count,
            positions.iter().map(|p| p.y).sum::<f32>() / count,
        );
        let spacing = if positions.len() < 2 {
            CLUSTER_RADIUS / 2.0
        } else {
            positions
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    positions
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .filter_map(|(_, b)| a.distance(b))
                        .fold(f32::INFINITY, f32::min)
                })
                .sum::<f32>()
                / count
        };
        let radius = positions
            .iter()
            .filter_map(|p| p.distance(&center))
            .fold(MIN_RADIUS, f32::max);
        // The first of the nearest, for ties.
        let at = positions
            .iter()
            .copied()
            .min_by(|a, b| {
                let off = |p: &Position| p.distance(&center).unwrap_or(f32::INFINITY);
                off(a).total_cmp(&off(b))
            })
            .unwrap_or(center);
        hotspots.push(Hotspot {
            center,
            at,
            count: u16::try_from(positions.len()).unwrap_or(u16::MAX),
            spacing,
            radius,
        });
    }
    hotspots
}

/// See [`DropCamps`]: `npc`'s hotspots, each counting the kinds dropping the item that stand
/// there too and are worth killing. `None` when no other kind stands at any of them.
fn drop_camps(
    npc: NpcId,
    hotspots: &[Hotspot],
    droppers: &[(NpcId, f32, Vec<Position>)],
) -> Option<DropCamps> {
    let mut camps = DropCamps::default();
    let mut shared = false;
    for spot in hotspots {
        let near: Vec<(NpcId, u16, f32)> = droppers
            .iter()
            .filter_map(|(kind, chance, spawns)| {
                let count = if *kind == npc {
                    spot.count
                } else {
                    let near = spawns
                        .iter()
                        .filter(|spawn| {
                            spawn
                                .distance(&spot.center)
                                .is_some_and(|d| d <= CLUSTER_RADIUS)
                        })
                        .count();
                    u16::try_from(near).unwrap_or(u16::MAX)
                };
                (count > 0).then_some((*kind, count, *chance))
            })
            .collect();
        let best = near
            .iter()
            .map(|&(_, _, chance)| chance)
            .fold(0.0, f32::max);
        let kinds: Vec<(NpcId, u16, f32)> = near
            .into_iter()
            .filter(|&(_, _, chance)| chance >= best / 2.0)
            .collect();
        // The kind itself drops it too seldom here: the camp is the others', found from
        // their own spawns. An Elder Mottled Boar's spawn 175 yards from Fizzle Darkstorm
        // was where Dark Storms' claw was fought for.
        if !kinds.iter().any(|&(kind, _, _)| kind == npc) {
            continue;
        }
        shared |= kinds.len() > 1;
        let count: u16 = kinds.iter().map(|&(_, count, _)| count).sum();
        // More mobs on the same ground stand closer together.
        let spacing = spot.spacing * (f32::from(spot.count) / f32::from(count.max(1))).sqrt();
        camps.spots.push(Hotspot {
            count,
            spacing,
            ..*spot
        });
        camps.kinds.push(kinds);
    }
    shared.then_some(camps)
}

/// The spawns with exact duplicates removed, keeping the first of each in order.
fn distinct(spawns: &[Position]) -> Vec<Position> {
    let key = |p: &Position| (p.map, p.x.to_bits(), p.y.to_bits());
    let mut seen = BTreeSet::new();
    spawns
        .iter()
        .filter(|spawn| seen.insert(key(spawn)))
        .copied()
        .collect()
}

/// Spawn indexes by `CLUSTER_RADIUS` cell, for neighbour lookups.
struct Grid {
    cells: BTreeMap<(MapId, i32, i32), Vec<usize>>,
}

impl Grid {
    fn new(spawns: &[Position]) -> Self {
        let mut cells: BTreeMap<(MapId, i32, i32), Vec<usize>> = BTreeMap::new();
        for (index, spawn) in spawns.iter().enumerate() {
            cells.entry(Self::cell(spawn)).or_default().push(index);
        }
        Self { cells }
    }

    fn cell(p: &Position) -> (MapId, i32, i32) {
        (
            p.map,
            (p.x / CLUSTER_RADIUS).floor() as i32,
            (p.y / CLUSTER_RADIUS).floor() as i32,
        )
    }

    /// Indexes of the spawns in the 3 × 3 cells around `p`: everything within
    /// `CLUSTER_RADIUS`, and some more.
    fn near(&self, p: &Position) -> impl Iterator<Item = usize> + '_ {
        let (map, cx, cy) = Self::cell(p);
        (-1..=1).flat_map(move |dx| {
            (-1..=1).flat_map(move |dy| {
                self.cells
                    .get(&(map, cx + dx, cy + dy))
                    .into_iter()
                    .flatten()
                    .copied()
            })
        })
    }
}

/// Spawns of mobs that attack on sight, by `HOSTILE_CELL` cell ([`hostile_spawns`]).
type HostileCells = BTreeMap<(MapId, i32, i32), Vec<(NpcId, usize)>>;

/// The spawns [`World::hostile_near`] finds, by cell.
fn hostile_spawns(
    data: &Dataset,
    inside: &BTreeMap<NpcId, Vec<Position>>,
    roaming: &BTreeMap<NpcId, Vec<Position>>,
) -> HostileCells {
    // Quest givers and enders, and those a quest sends you to: not fought on the way.
    let mut wanted = BTreeSet::new();
    for quest in data.quests.values() {
        for endpoint in quest.starts.iter().chain(&quest.ends) {
            if let Endpoint::Npc(npc) = endpoint {
                wanted.insert(*npc);
            }
        }
        for objective in &quest.objectives {
            match objective {
                Objective::Talk { npc } | Objective::UseOn { npc, .. } => {
                    wanted.insert(*npc);
                }
                _ => {}
            }
        }
    }
    let mut cells: BTreeMap<(MapId, i32, i32), Vec<(NpcId, usize)>> = BTreeMap::new();
    for npc in data.npcs.values() {
        if !npc.friendly_to.is_empty()
            || !npc.services.is_empty()
            || npc.rank.is_elite()
            || wanted.contains(&npc.id)
            || roaming.contains_key(&npc.id)
            // Markers, not mobs: "[DNT] Kill Credit: ...".
            || npc.name.starts_with('[')
        {
            continue;
        }
        for (index, spawn) in npc.spawns.iter().enumerate() {
            if inside
                .get(&npc.id)
                .is_some_and(|inside| inside.contains(spawn))
            {
                continue;
            }
            let cell = (
                spawn.map,
                (spawn.x / HOSTILE_CELL).floor() as i32,
                (spawn.y / HOSTILE_CELL).floor() as i32,
            );
            cells.entry(cell).or_default().push((npc.id, index));
        }
    }
    cells
}

/// See [`World::quest_difficulty`]. `hostile` is [`hostile_spawns`]'.
fn difficulty(data: &Dataset, hostile: &HostileCells, quest: &model::Quest) -> u8 {
    let top = |npc: NpcId| {
        data.npc(npc)
            .filter(|npc| !npc.spawns.is_empty())
            .map(|npc| npc.level.max)
    };
    let objects = |object: ObjectId| {
        data.object(object)
            .map_or(&[][..], |object| object.spawns.as_slice())
    };
    let mobs = quest
        .objectives
        .iter()
        .filter_map(|objective| match objective {
            Objective::Kill { npc, .. } | Objective::UseOn { npc, .. } => top(*npc),
            // Any of them will do: the easiest.
            Objective::KillAny { npcs, .. } => npcs.iter().filter_map(|npc| top(*npc)).min(),
            Objective::Interact { object, .. } => mobs_around(data, hostile, objects(*object)),
            Objective::Explore { position, .. } => {
                mobs_around(data, hostile, std::slice::from_ref(position))
            }
            Objective::Talk { npc } => mobs_around(
                data,
                hostile,
                data.npc(*npc).map_or(&[][..], |npc| npc.spawns.as_slice()),
            ),
            Objective::Escort { .. } | Objective::Cast { .. } => None,
            Objective::Collect { item, .. } => {
                let item = data.item(*item)?;
                // Bought, or dropped by any mob: no fighting for it.
                if !item.obtainable()
                    || item.sources.iter().any(|source| {
                        matches!(
                            source,
                            ItemSource::Vendor { .. } | ItemSource::WorldDrop { .. }
                        )
                    })
                {
                    return None;
                }
                // Looted from objects: the mobs round them, or none, when they stand clear.
                let spots: Vec<Position> = item
                    .sources
                    .iter()
                    .filter_map(|source| match source {
                        ItemSource::Object { object, .. } => Some(objects(*object)),
                        _ => None,
                    })
                    .flatten()
                    .copied()
                    .collect();
                let gathered = (!spots.is_empty()).then(|| mobs_around(data, hostile, &spots));
                if gathered == Some(None) {
                    return None;
                }
                let droppers: Vec<(f32, u8)> = item
                    .sources
                    .iter()
                    .filter_map(|source| match source {
                        ItemSource::Drop { npc, chance } => {
                            Some((expected_chance(&chance.value), top(*npc)?))
                        }
                        _ => None,
                    })
                    .collect();
                // The easiest of the mobs that drop it about as often as the best: Makrura
                // eyes drop from level 7 crabs at 62% as well as level 19 ones at 65%.
                let best = droppers
                    .iter()
                    .map(|(chance, _)| *chance)
                    .fold(0.0, f32::max);
                let dropped = droppers
                    .iter()
                    .filter(|(chance, _)| *chance >= best / 2.0)
                    .map(|(_, level)| *level)
                    .min();
                // From mobs or objects, whichever is easier.
                gathered.flatten().into_iter().chain(dropped).min()
            }
        });
    mobs.fold(quest.level, u8::max)
}

/// Yards round a place a quest sends you to within which the mobs standing are fought: about
/// how far a mob of your level notices you from.
pub const AROUND_YARDS: f32 = 20.0;

/// The level of the mobs round places a quest sends you to without a fight of its own: at
/// each, the top level of those within [`AROUND_YARDS`] that attack on sight ([`hostile_spawns`],
/// elites not counted: they are gone round), none for a place standing clear; of those, the
/// middle one, as the player picks where to go. None when most of the places stand clear.
fn mobs_around(data: &Dataset, hostile: &HostileCells, spots: &[Position]) -> Option<u8> {
    let cell = |value: f32| (value / HOSTILE_CELL).floor() as i32;
    let mut levels: Vec<u8> = spots
        .iter()
        .map(|spot| {
            let (y0, y1) = (cell(spot.y - AROUND_YARDS), cell(spot.y + AROUND_YARDS));
            (cell(spot.x - AROUND_YARDS)..=cell(spot.x + AROUND_YARDS))
                .flat_map(|x| hostile.range((spot.map, x, y0)..=(spot.map, x, y1)))
                .flat_map(|(_, spawns)| spawns)
                .filter_map(|(npc, index)| {
                    let npc = data.npc(*npc)?;
                    let distance = npc.spawns.get(*index)?.distance(spot)?;
                    (distance <= AROUND_YARDS).then_some(npc.level.max)
                })
                .max()
                .unwrap_or(0)
        })
        .collect();
    levels.sort_unstable();
    levels
        .get(levels.len() / 2)
        .copied()
        .filter(|level| *level > 0)
}

/// A mob carrying a quest's one item at least this often is the one wanted, a named mob.
const NAMED_DROP: f32 = 0.5;
/// Spawn points of a roaming mob closer than this (yards) are one spot to look at: twice the
/// yards it is looked for round each spot (`ROAM_RADIUS`), so the circles looked round meet.
/// Ghostmaw, seen at 169 places along the Riverglades' river, is looked for at 35 spots.
const SAME_SPOT: f32 = 80.0;

/// Named mobs that roam between spawn points with one alive at a time: the only source of an
/// item a quest wants one of (its starter, or one to collect), carried at least [`NAMED_DROP`]
/// of the time, with at most [`NAMED_SPAWNS`] spawn points, as Owatanka is of Owatanka's
/// Tailspike, or with any number when the item or the quest is named after it
/// ([`model::named_after`]: "WANTED: Ghostmaw", "Ghostmaw's Fang"). A quest's kill of one
/// isn't enough: its count is often a guess, and kinds of mob (Venture Co. Lookouts) come up.
fn roaming_npcs(data: &Dataset) -> BTreeSet<NpcId> {
    // Each item wanted once, with the names of the quests wanting it.
    let mut items: BTreeMap<ItemId, BTreeSet<&str>> = BTreeMap::new();
    for quest in data.quests.values() {
        let collected = quest
            .objectives
            .iter()
            .filter_map(|objective| match objective {
                Objective::Collect { item, count } if count.value == 1 => Some(*item),
                _ => None,
            });
        let starters = quest.starts.iter().filter_map(|start| match start {
            Endpoint::Item(item) => Some(*item),
            _ => None,
        });
        for item in collected.chain(starters) {
            items.entry(item).or_default().insert(quest.name.as_str());
        }
    }
    items
        .iter()
        .filter_map(|(item, quests)| {
            let item = data.item(*item)?;
            let [ItemSource::Drop { npc, chance }] = item.sources.as_slice() else {
                return None;
            };
            let mob = data.npc(*npc)?;
            let named = mob.spawns.len() <= NAMED_SPAWNS
                || model::named_after(&item.name, &mob.name)
                || quests
                    .iter()
                    .any(|quest| model::named_after(quest, &mob.name));
            (expected_chance(&chance.value) >= NAMED_DROP && mob.spawns.len() >= 2 && named)
                .then_some(*npc)
        })
        .collect()
}

/// Spawn points at least [`SAME_SPOT`] apart: each the first of those near it.
fn apart(spawns: &[Position]) -> Vec<Position> {
    let mut spots: Vec<Position> = Vec::new();
    for spawn in spawns {
        let near = spots
            .iter()
            .any(|spot| spot.distance(spawn).is_some_and(|d| d < SAME_SPOT));
        if !near {
            spots.push(*spawn);
        }
    }
    spots
}

/// Quest XP, with the median XP of quests at the same level for quests the data has none for
/// (XP 0 from a heuristic source).
fn estimate_quest_xp(data: &Dataset) -> BTreeMap<QuestId, (u32, bool)> {
    let mut by_level: BTreeMap<u8, Vec<u32>> = BTreeMap::new();
    for quest in data.quests.values() {
        if quest.xp.source != Source::Heuristic && quest.xp.value > 0 {
            by_level
                .entry(quest.level)
                .or_default()
                .push(quest.xp.value);
        }
    }
    let median = |level: u8| {
        // Nearest level with data, preferring the level itself.
        let values = (0..60u8).find_map(|offset| {
            by_level
                .get(&level.saturating_add(offset))
                .or_else(|| by_level.get(&level.saturating_sub(offset)))
        })?;
        let mut values = values.clone();
        values.sort_unstable();
        Some(values[values.len() / 2])
    };
    data.quests
        .values()
        .map(|quest| {
            // A step of another quest isn't guessed: QuestieDB has XP for few (they are
            // repeatable), and the quest they are a step of is what's worth doing.
            let known = quest.xp.source != Source::Heuristic
                || quest.xp.value > 0
                || quest.parent.is_some();
            let xp = if known {
                (quest.xp.value, false)
            } else {
                (median(quest.level).unwrap_or(0), true)
            };
            (quest.id, xp)
        })
        .collect()
}

/// Whether every kill of an item's droppers gives it: a named mob's quest starter (Tideress's
/// Befouled Water Globe), which then drops for everyone in the group.
pub fn sure_drop(item: &model::Item) -> bool {
    !item.sources.is_empty()
        && item.sources.iter().all(|source| {
            matches!(source, ItemSource::Drop { chance, .. } if chance.value.chance >= 1.0)
        })
}

#[cfg(test)]
mod tests {
    use model::MapId;
    use testresult::TestResult;

    use super::*;

    fn at(x: f32, y: f32) -> Position {
        Position::new(MapId(0), x, y)
    }

    #[test]
    fn clusters_split_far_groups() {
        let spawns = [at(0.0, 0.0), at(10.0, 0.0), at(20.0, 0.0), at(5000.0, 0.0)];
        let hotspots = clusters(&spawns);
        assert_eq!(hotspots.len(), 2);
        assert_eq!(hotspots[0].count, 3);
        assert_eq!(hotspots[0].center, at(10.0, 0.0));
        assert!((hotspots[0].spacing - 10.0).abs() < 1e-4);
        assert!(
            (hotspots[0].radius - 15.0).abs() < 1e-4,
            "10 yd, at least 15"
        );
        assert_eq!(hotspots[1].count, 1);
    }

    #[test]
    fn walks_to_a_hotspot_end_at_a_spawn() {
        // Round a rock: the middle, on top of it, has nothing to do. The walk ends at the
        // spawn nearest it, the first of the nearest.
        let spawns = [at(0.0, 40.0), at(40.0, 0.0), at(0.0, -40.0), at(-40.0, 0.0)];
        let hotspots = clusters(&spawns);
        assert_eq!(hotspots.len(), 1);
        assert_eq!(hotspots[0].center, at(0.0, 0.0));
        assert_eq!(hotspots[0].at, at(0.0, 40.0));
        let nearer = clusters(&[at(0.0, 40.0), at(40.0, 0.0), at(0.0, -40.0), at(-30.0, 0.0)]);
        assert_eq!(nearer[0].at, at(-30.0, 0.0));
        let single = clusters(&[at(7.0, 9.0)]);
        assert_eq!(
            (single[0].center, single[0].at),
            (at(7.0, 9.0), at(7.0, 9.0))
        );
    }

    #[test]
    fn duplicate_spawns_count_once() {
        let spawns = [at(0.0, 0.0), at(0.0, 0.0), at(30.0, 0.0), at(30.0, 0.0)];
        let hotspots = clusters(&spawns);
        assert_eq!(hotspots.len(), 1);
        assert_eq!(hotspots[0].count, 2);
        assert!((hotspots[0].spacing - 30.0).abs() < 1e-4);

        let only_duplicates = clusters(&[at(5.0, 5.0), at(5.0, 5.0)]);
        assert_eq!(only_duplicates[0].count, 1);
        assert!(only_duplicates[0].spacing.is_finite());
    }

    /// The old all-pairs version of [`clusters`], to check the grid gives the same hotspots.
    fn clusters_by_brute_force(spawns: &[Position]) -> Vec<(u16, Position)> {
        let mut remaining = distinct(spawns);
        let within =
            |a: &Position, b: &Position| a.distance(b).is_some_and(|d| d <= CLUSTER_RADIUS);
        let mut out = Vec::new();
        while !remaining.is_empty() {
            let (mut best, mut best_count) = (0, 0);
            for (index, a) in remaining.iter().enumerate() {
                let count = remaining.iter().filter(|b| within(a, b)).count();
                if count > best_count {
                    (best, best_count) = (index, count);
                }
            }
            let seed = remaining[best];
            let (members, rest): (Vec<Position>, Vec<Position>) = remaining
                .into_iter()
                .partition(|spawn| within(&seed, spawn));
            remaining = rest;
            let count = members.len() as f32;
            let center = Position::new(
                seed.map,
                members.iter().map(|p| p.x).sum::<f32>() / count,
                members.iter().map(|p| p.y).sum::<f32>() / count,
            );
            out.push((members.len() as u16, center));
        }
        out
    }

    #[test]
    fn grid_clustering_matches_brute_force() {
        // A fixed pseudo-random scatter over a few square miles, with clumps and duplicates.
        let mut seed: u32 = 12345;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut spawns = Vec::new();
        for _ in 0..600 {
            let clump = (next() * 6.0).floor();
            let x = clump * 700.0 + next() * 400.0 - 200.0;
            let y = clump * 300.0 + next() * 400.0 - 200.0;
            spawns.push(at(x.round(), y.round()));
        }
        let repeats = spawns[..20].to_vec();
        spawns.extend(repeats);
        let grid: Vec<(u16, Position)> = clusters(&spawns)
            .iter()
            .map(|h| (h.count, h.center))
            .collect();
        assert_eq!(grid, clusters_by_brute_force(&spawns));
    }

    #[test]
    fn quests_are_as_hard_as_their_mobs() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        // Wolves at the Fence (level 1): Young Wolves are 1 to 2.
        assert_eq!(world.quest_difficulty(QuestId(90002)), 2);
        // Wolf Pelts (level 2) from the same wolves.
        assert_eq!(world.quest_difficulty(QuestId(90020)), 2);
        // Welcome to Thornvale (level 1): no mobs.
        assert_eq!(world.quest_difficulty(QuestId(90001)), 1);

        // Pelts from a level 7 boss too: it counts only when the wolves drop them less than
        // half as often.
        let with_boss = |wolf: f32, boss: f32| {
            let mut data = model::fixture::thornvale();
            let chance = |chance| {
                model::Sourced::new(
                    DropChance {
                        chance,
                        samples: Some(100_000),
                    },
                    Source::Fixture,
                )
            };
            let pelt = data.items.get_mut(&ItemId(90305)).expect("Wolf Pelt");
            pelt.sources = vec![
                ItemSource::Drop {
                    npc: NpcId(90120),
                    chance: chance(wolf),
                },
                ItemSource::Drop {
                    npc: NpcId(90126),
                    chance: chance(boss),
                },
            ];
            World::new(&data).quest_difficulty(QuestId(90020))
        };
        assert_eq!(with_boss(0.6, 0.7), 2);
        assert_eq!(with_boss(0.2, 0.7), 7);
    }

    #[test]
    fn quests_are_as_hard_as_the_mobs_you_fight_for_them() -> TestResult {
        let difficulty =
            |data: &Dataset, quest: u32| World::new(data).quest_difficulty(QuestId(quest));
        let mut data = model::fixture::thornvale();
        // Wolves at the Fence made level 4: its Young Wolves are 1 to 2, which don't lower it.
        data.quests
            .get_mut(&QuestId(90002))
            .ok_or("Wolves at the Fence")?
            .level = 4;
        assert_eq!(difficulty(&data, 90002), 4);

        // The Old Watchtower (level 4): nothing stands round its spot, so its own level.
        let watchtower = 90021;
        assert_eq!(difficulty(&data, watchtower), 4);
        // Its spot in the Ashgrove Bandits' camp (5 to 6): as hard as the bandits.
        data.quests
            .get_mut(&QuestId(watchtower))
            .ok_or("The Old Watchtower")?
            .objectives = vec![Objective::Explore {
            position: at(1200.0, 700.0),
            radius: 25.0,
            item: None,
        }];
        assert_eq!(difficulty(&data, watchtower), 6);

        // Lost Supplies (level 2): crates to loot, standing clear.
        let supplies = 90011;
        assert_eq!(difficulty(&data, supplies), 2);
        let crates = |data: &mut Dataset, spots: Vec<Position>| -> TestResult {
            data.objects
                .get_mut(&ObjectId(90202))
                .ok_or("Supply Crate")?
                .spawns = spots;
            Ok(())
        };
        // Three of the four among the bandits: most crates are, so the bandits count.
        crates(
            &mut data,
            vec![
                at(1185.0, 695.0),
                at(1205.0, 715.0),
                at(1215.0, 745.0),
                at(540.0, 140.0),
            ],
        )?;
        assert_eq!(difficulty(&data, supplies), 6);
        // One of four: the player loots the others.
        crates(
            &mut data,
            vec![
                at(1185.0, 695.0),
                at(560.0, 160.0),
                at(530.0, 170.0),
                at(540.0, 140.0),
            ],
        )?;
        assert_eq!(difficulty(&data, supplies), 2);

        // Arcane Study (level 4): its Arcane Focus next to Gruk the Breaker, an elite (7), gone
        // round and not counted.
        data.objects
            .get_mut(&ObjectId(90204))
            .ok_or("Arcane Focus")?
            .spawns = vec![at(110.0, 160.0)];
        assert_eq!(difficulty(&data, 90010), 4);
        Ok(())
    }

    #[test]
    fn missing_quest_xp_is_estimated() {
        let mut data = model::fixture::thornvale();
        let quest = data.quests.get_mut(&QuestId(90021)).expect("quest");
        quest.xp = model::Sourced::new(0, Source::Heuristic);
        let world = World::new(&data);
        let (xp, estimated) = world.quest_xp(QuestId(90021));
        assert!(estimated);
        // Level 4 quests in Thornvale: 110, 200, 200, 80 → median of sorted [80, 110, 200, 200].
        assert_eq!(xp, 200);
        assert_eq!(world.quest_xp(QuestId(90002)), (170, false));
    }
}
