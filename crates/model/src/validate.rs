//! Dataset consistency checks. The importer prints these as its validation report.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;

use crate::dataset::Dataset;
use crate::entity::ItemSource;
use crate::ids::DungeonId;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::ids::TaxiNodeId;
use crate::ids::UiMapId;
use crate::quest::Endpoint;
use crate::quest::Objective;
use crate::quest::Quest;

/// A reference to any entity, for reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ref {
    Quest(QuestId),
    Npc(NpcId),
    Object(ObjectId),
    Item(ItemId),
    TaxiNode(TaxiNodeId),
    Dungeon(DungeonId),
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ref::Quest(id) => id.fmt(f),
            Ref::Npc(id) => id.fmt(f),
            Ref::Object(id) => id.fmt(f),
            Ref::Item(id) => id.fmt(f),
            Ref::TaxiNode(id) => id.fmt(f),
            Ref::Dungeon(id) => id.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Issue {
    #[error("{from} references unknown {to}")]
    UnknownReference { from: Ref, to: Ref },
    #[error("{quest} has no start")]
    NoStart { quest: QuestId },
    #[error("{quest} has no end")]
    NoEnd { quest: QuestId },
    #[error("{entity} has no spawns but {quest} needs it")]
    NoSpawns { entity: Ref, quest: QuestId },
    #[error("{item} has no loot source but {quest} needs it")]
    NoItemSource { item: ItemId, quest: QuestId },
    #[error("{quest} has min level {min_level} above its quest level {level}")]
    MinLevelAboveLevel {
        quest: QuestId,
        min_level: u8,
        level: u8,
    },
    #[error("{quest} objective {index} has count 0")]
    ZeroCount { quest: QuestId, index: usize },
    #[error("{quest} can only be started by an item, not turned in to one")]
    ItemEnd { quest: QuestId },
    #[error("{npc} has invalid level range {min}-{max}")]
    InvalidLevelRange { npc: NpcId, min: u8, max: u8 },
    #[error("{item} has drop chance {chance} outside 0..=1")]
    InvalidDropChance { item: ItemId, chance: f32 },
    #[error("{npc} is a flight master for unknown {node}")]
    UnknownFlightMasterNode { npc: NpcId, node: TaxiNodeId },
    #[error("taxi path {from} -> {to} uses an unknown node")]
    InvalidTaxiPath { from: TaxiNodeId, to: TaxiNodeId },
    #[error("prerequisite cycle: {}", join(.quests))]
    PrerequisiteCycle { quests: Vec<QuestId> },
    #[error("enclosure {name} is in unknown {zone}: it would be ignored")]
    UnknownEnclosureZone { name: String, zone: UiMapId },
    #[error("travel spell {name} lands in unknown {zone}: it would be ignored")]
    UnknownTravelSpellZone { name: String, zone: UiMapId },
    #[error("{dungeon} has no entrance")]
    NoEntrance { dungeon: DungeonId },
    #[error("reputation with {name} counts kills of unknown {npc}")]
    UnknownReputationNpc { name: String, npc: NpcId },
}

impl Issue {
    /// Short name of the issue kind, for grouping reports.
    pub const fn kind(&self) -> &'static str {
        match self {
            Issue::UnknownReference { .. } => "unknown reference",
            Issue::NoStart { .. } => "no start",
            Issue::NoEnd { .. } => "no end",
            Issue::NoSpawns { .. } => "no spawns",
            Issue::NoItemSource { .. } => "no item source",
            Issue::MinLevelAboveLevel { .. } => "min level above level",
            Issue::ZeroCount { .. } => "zero count",
            Issue::ItemEnd { .. } => "item end",
            Issue::InvalidLevelRange { .. } => "invalid level range",
            Issue::InvalidDropChance { .. } => "invalid drop chance",
            Issue::UnknownFlightMasterNode { .. } => "unknown flight master node",
            Issue::InvalidTaxiPath { .. } => "invalid taxi path",
            Issue::PrerequisiteCycle { .. } => "prerequisite cycle",
            Issue::UnknownEnclosureZone { .. } => "unknown enclosure zone",
            Issue::UnknownTravelSpellZone { .. } => "unknown travel spell zone",
            Issue::NoEntrance { .. } => "no entrance",
            Issue::UnknownReputationNpc { .. } => "unknown reputation npc",
        }
    }
}

fn join(quests: &[QuestId]) -> String {
    quests
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" -> ")
}

impl Dataset {
    /// All consistency problems, in a deterministic order. Empty means the dataset is usable.
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        for quest in self.quests.values() {
            self.validate_quest(quest, &mut issues);
        }
        for npc in self.npcs.values() {
            if npc.level.min > npc.level.max {
                issues.push(Issue::InvalidLevelRange {
                    npc: npc.id,
                    min: npc.level.min,
                    max: npc.level.max,
                });
            }
            for service in &npc.services {
                if let crate::entity::Service::FlightMaster(node) = *service
                    && self.taxi_node(node).is_none()
                {
                    issues.push(Issue::UnknownFlightMasterNode { npc: npc.id, node });
                }
            }
        }
        for item in self.items.values() {
            for source in &item.sources {
                let from = Ref::Item(item.id);
                match *source {
                    ItemSource::Drop { npc, .. } | ItemSource::Vendor { npc }
                        if self.npc(npc).is_none() =>
                    {
                        issues.push(Issue::UnknownReference {
                            from,
                            to: Ref::Npc(npc),
                        });
                    }
                    ItemSource::Object { object, .. } if self.object(object).is_none() => {
                        issues.push(Issue::UnknownReference {
                            from,
                            to: Ref::Object(object),
                        });
                    }
                    _ => {}
                }
                if let Some(chance) = source.chance()
                    && !chance.value.is_valid()
                {
                    issues.push(Issue::InvalidDropChance {
                        item: item.id,
                        chance: chance.value.chance,
                    });
                }
            }
        }
        for path in &self.taxi_paths {
            if self.taxi_node(path.from).is_none() || self.taxi_node(path.to).is_none() {
                issues.push(Issue::InvalidTaxiPath {
                    from: path.from,
                    to: path.to,
                });
            }
        }
        for enclosure in &self.enclosures {
            if !self.zones.contains_key(&enclosure.zone) {
                issues.push(Issue::UnknownEnclosureZone {
                    name: enclosure.name.clone(),
                    zone: enclosure.zone,
                });
            }
        }
        for spell in &self.travel_spells {
            if !self.zones.contains_key(&spell.zone) {
                issues.push(Issue::UnknownTravelSpellZone {
                    name: spell.name.clone(),
                    zone: spell.zone,
                });
            }
        }
        for dungeon in self.dungeons.values() {
            self.validate_dungeon(dungeon, &mut issues);
        }
        for reputation in &self.reputations {
            for npc in &reputation.killed {
                if self.npc(*npc).is_none() {
                    issues.push(Issue::UnknownReputationNpc {
                        name: reputation.name.clone(),
                        npc: *npc,
                    });
                }
            }
        }
        issues.extend(self.prerequisite_cycles());
        issues
    }

    fn validate_dungeon(&self, dungeon: &crate::dungeon::Dungeon, issues: &mut Vec<Issue>) {
        let from = Ref::Dungeon(dungeon.id);
        if dungeon.entrances.is_empty() {
            issues.push(Issue::NoEntrance {
                dungeon: dungeon.id,
            });
        }
        let unknown = dungeon
            .quests
            .iter()
            .filter(|id| self.quest(**id).is_none())
            .map(|id| Ref::Quest(*id))
            .chain(
                dungeon
                    .npcs
                    .iter()
                    .filter(|id| self.npc(**id).is_none())
                    .map(|id| Ref::Npc(*id)),
            )
            .chain(
                dungeon
                    .objects
                    .iter()
                    .filter(|id| self.object(**id).is_none())
                    .map(|id| Ref::Object(*id)),
            )
            .chain(dungeon.summons.iter().flat_map(|summon| {
                let npc = (!dungeon.npcs.contains(&summon.npc)).then_some(Ref::Npc(summon.npc));
                let items = [summon.item, summon.from]
                    .into_iter()
                    .filter(|id| self.item(*id).is_none())
                    .map(Ref::Item);
                npc.into_iter().chain(items)
            }));
        for to in unknown {
            issues.push(Issue::UnknownReference { from, to });
        }
    }

    fn validate_quest(&self, quest: &Quest, issues: &mut Vec<Issue>) {
        let id = quest.id;
        let from = Ref::Quest(id);
        if quest.starts.is_empty() {
            issues.push(Issue::NoStart { quest: id });
        }
        if quest.ends.is_empty() {
            issues.push(Issue::NoEnd { quest: id });
        }
        if quest.min_level > quest.level {
            issues.push(Issue::MinLevelAboveLevel {
                quest: id,
                min_level: quest.min_level,
                level: quest.level,
            });
        }
        for &endpoint in &quest.starts {
            self.check_endpoint(id, endpoint, issues);
        }
        for &endpoint in &quest.ends {
            if matches!(endpoint, Endpoint::Item(_)) {
                issues.push(Issue::ItemEnd { quest: id });
            } else {
                self.check_endpoint(id, endpoint, issues);
            }
        }
        for (index, objective) in quest.objectives.iter().enumerate() {
            match objective {
                Objective::Kill { npc, .. } | Objective::Talk { npc } => {
                    self.check_npc(id, *npc, issues);
                }
                Objective::UseOn { npc, item, .. } => {
                    self.check_npc(id, *npc, issues);
                    if let Some(item) = item
                        && self.item(*item).is_none()
                    {
                        issues.push(Issue::UnknownReference {
                            from,
                            to: Ref::Item(*item),
                        });
                    }
                }
                Objective::KillAny { npcs, .. } => self.check_any_npc(id, npcs, issues),
                Objective::Collect { item, .. } => self.check_lootable(id, *item, issues),
                Objective::Interact { object, .. } => self.check_object(id, *object, issues),
                Objective::Explore { .. } | Objective::Escort { .. } | Objective::Cast { .. } => {}
            }
            if objective.count() == 0 {
                issues.push(Issue::ZeroCount { quest: id, index });
            }
        }
        let prerequisites = &quest.prerequisites;
        for &other in prerequisites
            .all_of
            .iter()
            .chain(&prerequisites.any_of)
            .chain(&prerequisites.exclusive_with)
            .chain(&quest.parent)
        {
            if self.quest(other).is_none() {
                issues.push(Issue::UnknownReference {
                    from,
                    to: Ref::Quest(other),
                });
            }
        }
        let rewards = &quest.rewards;
        for &item in quest
            .provided_items
            .iter()
            .chain(&quest.needs)
            .chain(&rewards.items)
            .chain(&rewards.choice_items)
        {
            if self.item(item).is_none() {
                issues.push(Issue::UnknownReference {
                    from,
                    to: Ref::Item(item),
                });
            }
        }
    }

    fn check_endpoint(&self, quest: QuestId, endpoint: Endpoint, issues: &mut Vec<Issue>) {
        match endpoint {
            Endpoint::Npc(npc) => self.check_npc(quest, npc, issues),
            Endpoint::Object(object) => self.check_object(quest, object, issues),
            Endpoint::Item(item) => self.check_lootable(quest, item, issues),
        }
    }

    fn check_npc(&self, quest: QuestId, npc: NpcId, issues: &mut Vec<Issue>) {
        match self.npc(npc) {
            None => issues.push(Issue::UnknownReference {
                from: Ref::Quest(quest),
                to: Ref::Npc(npc),
            }),
            Some(found) if found.spawns.is_empty() => issues.push(Issue::NoSpawns {
                entity: Ref::Npc(npc),
                quest,
            }),
            Some(_) => {}
        }
    }

    /// Every NPC must exist, and at least one must have spawns.
    fn check_any_npc(&self, quest: QuestId, npcs: &[NpcId], issues: &mut Vec<Issue>) {
        let mut spawned = false;
        for &npc in npcs {
            match self.npc(npc) {
                None => issues.push(Issue::UnknownReference {
                    from: Ref::Quest(quest),
                    to: Ref::Npc(npc),
                }),
                Some(found) => spawned |= !found.spawns.is_empty(),
            }
        }
        if !spawned && let Some(&first) = npcs.first() {
            issues.push(Issue::NoSpawns {
                entity: Ref::Npc(first),
                quest,
            });
        }
    }

    fn check_object(&self, quest: QuestId, object: ObjectId, issues: &mut Vec<Issue>) {
        match self.object(object) {
            None => issues.push(Issue::UnknownReference {
                from: Ref::Quest(quest),
                to: Ref::Object(object),
            }),
            Some(found) if found.spawns.is_empty() => issues.push(Issue::NoSpawns {
                entity: Ref::Object(object),
                quest,
            }),
            Some(_) => {}
        }
    }

    /// An item the quest needs the player to loot (objective or quest-starting item).
    fn check_lootable(&self, quest: QuestId, item: ItemId, issues: &mut Vec<Issue>) {
        match self.item(item) {
            None => issues.push(Issue::UnknownReference {
                from: Ref::Quest(quest),
                to: Ref::Item(item),
            }),
            Some(found) if found.sources.is_empty() => {
                issues.push(Issue::NoItemSource { item, quest });
            }
            Some(_) => {}
        }
    }

    /// Cycles in the `all_of` / `any_of` prerequisite graph that make quests impossible. A
    /// cycle through one `any_of` alternative is fine while another alternative can be done,
    /// so only quests that can never be satisfied are searched. Each cycle is reported once,
    /// starting from the quest where the search entered it.
    fn prerequisite_cycles(&self) -> Vec<Issue> {
        let possible = self.satisfiable();
        let mut state = BTreeMap::new();
        let mut stack = Vec::new();
        let mut issues = Vec::new();
        for &id in self.quests.keys() {
            if !possible.contains(&id) {
                self.visit(id, &possible, &mut state, &mut stack, &mut issues);
            }
        }
        issues
    }

    /// Quests whose prerequisites can all be met: every `all_of`, and one `any_of` if there
    /// are any. Unknown prerequisites count as met (they are reported on their own).
    fn satisfiable(&self) -> BTreeSet<QuestId> {
        let mut possible = BTreeSet::new();
        loop {
            let before = possible.len();
            for quest in self.quests.values() {
                if possible.contains(&quest.id) {
                    continue;
                }
                let met = |id: &QuestId| possible.contains(id) || self.quest(*id).is_none();
                let prerequisites = &quest.prerequisites;
                if prerequisites.all_of.iter().all(met)
                    && (prerequisites.any_of.is_empty() || prerequisites.any_of.iter().any(met))
                {
                    possible.insert(quest.id);
                }
            }
            if possible.len() == before {
                return possible;
            }
        }
    }

    fn visit(
        &self,
        id: QuestId,
        possible: &BTreeSet<QuestId>,
        state: &mut BTreeMap<QuestId, Visit>,
        stack: &mut Vec<QuestId>,
        issues: &mut Vec<Issue>,
    ) {
        match state.get(&id) {
            Some(Visit::Done) => return,
            Some(Visit::InProgress) => {
                if let Some(start) = stack.iter().position(|&on_stack| on_stack == id) {
                    let mut quests = stack[start..].to_vec();
                    quests.push(id);
                    issues.push(Issue::PrerequisiteCycle { quests });
                }
                return;
            }
            None => {}
        }
        let Some(quest) = self.quest(id) else {
            return;
        };
        state.insert(id, Visit::InProgress);
        stack.push(id);
        let prerequisites = &quest.prerequisites;
        for &next in prerequisites.all_of.iter().chain(&prerequisites.any_of) {
            if !possible.contains(&next) {
                self.visit(next, possible, state, stack, issues);
            }
        }
        stack.pop();
        state.insert(id, Visit::Done);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visit {
    InProgress,
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::GameObject;
    use crate::entity::Item;
    use crate::entity::Npc;
    use crate::ids::MapId;
    use crate::position::LevelRange;
    use crate::position::Position;
    use crate::quest::Prerequisites;
    use crate::source::DropChance;
    use crate::source::Source;
    use crate::source::Sourced;

    const GIVER: NpcId = NpcId(1);

    fn quest(id: u32) -> Quest {
        Quest {
            id: QuestId(id),
            name: format!("Quest {id}"),
            level: 5,
            min_level: 3,
            xp: Sourced::new(100, Source::Fixture),
            starts: vec![Endpoint::Npc(GIVER)],
            ends: vec![Endpoint::Npc(GIVER)],
            objectives: Vec::new(),
            requirements: Default::default(),
            prerequisites: Default::default(),
            parent: None,
            provided_items: Vec::new(),
            needs: Vec::new(),
            rewards: Default::default(),
            tags: Vec::new(),
            suggested_group: 0,
            time_limit: None,
        }
    }

    fn npc(id: u32, spawns: usize) -> Npc {
        Npc {
            friendly_to: Vec::new(),
            neutral: false,
            id: NpcId(id),
            name: format!("Npc {id}"),
            level: LevelRange::single(5),
            rank: Default::default(),
            spawns: vec![Position::new(MapId(0), 0.0, 0.0); spawns],
            respawn: None,
            services: Vec::new(),
            trains_up_to: None,
        }
    }

    fn dataset(quests: Vec<Quest>) -> Dataset {
        let mut dataset = Dataset::default();
        dataset.npcs.insert(GIVER, npc(1, 1));
        for quest in quests {
            dataset.quests.insert(quest.id, quest);
        }
        dataset
    }

    #[test]
    fn valid_dataset_has_no_issues() {
        assert_eq!(dataset(vec![quest(10)]).validate(), Vec::new());
    }

    #[test]
    fn reports_missing_start_and_end() {
        let mut q = quest(10);
        q.starts.clear();
        q.ends.clear();
        let issues = dataset(vec![q]).validate();
        assert_eq!(
            issues,
            vec![
                Issue::NoStart { quest: QuestId(10) },
                Issue::NoEnd { quest: QuestId(10) },
            ]
        );
    }

    #[test]
    fn reports_unknown_npc_and_npc_without_spawns() {
        let mut q = quest(10);
        q.objectives = vec![
            Objective::Kill {
                npc: NpcId(99),
                count: Sourced::new(5, Source::Fixture),
            },
            Objective::Kill {
                npc: NpcId(2),
                count: Sourced::new(5, Source::Fixture),
            },
        ];
        let mut data = dataset(vec![q]);
        data.npcs.insert(NpcId(2), npc(2, 0));
        assert_eq!(
            data.validate(),
            vec![
                Issue::UnknownReference {
                    from: Ref::Quest(QuestId(10)),
                    to: Ref::Npc(NpcId(99)),
                },
                Issue::NoSpawns {
                    entity: Ref::Npc(NpcId(2)),
                    quest: QuestId(10),
                },
            ]
        );
    }

    #[test]
    fn reports_collect_item_without_source() {
        let mut q = quest(10);
        q.objectives = vec![Objective::Collect {
            item: ItemId(5),
            count: Sourced::new(3, Source::Fixture),
        }];
        let mut data = dataset(vec![q]);
        data.items.insert(
            ItemId(5),
            Item {
                id: ItemId(5),
                name: "Thing".into(),
                sources: Vec::new(),
                spoils: None,
            },
        );
        assert_eq!(
            data.validate(),
            vec![Issue::NoItemSource {
                item: ItemId(5),
                quest: QuestId(10),
            }]
        );
    }

    #[test]
    fn reports_invalid_drop_chance() {
        let mut data = dataset(Vec::new());
        data.objects.insert(
            ObjectId(3),
            GameObject {
                id: ObjectId(3),
                name: "Crate".into(),
                spawns: Vec::new(),
                respawn: None,
            },
        );
        data.items.insert(
            ItemId(5),
            Item {
                id: ItemId(5),
                name: "Thing".into(),
                sources: vec![ItemSource::Object {
                    object: ObjectId(3),
                    chance: Sourced::new(DropChance::new(1.5, None), Source::Fixture),
                }],
                spoils: None,
            },
        );
        assert_eq!(
            data.validate(),
            vec![Issue::InvalidDropChance {
                item: ItemId(5),
                chance: 1.5,
            }]
        );
    }

    #[test]
    fn reports_bad_levels_and_zero_counts() {
        let mut q = quest(10);
        q.min_level = 6;
        q.objectives = vec![Objective::Kill {
            npc: GIVER,
            count: Sourced::new(0, Source::Fixture),
        }];
        assert_eq!(
            dataset(vec![q]).validate(),
            vec![
                Issue::MinLevelAboveLevel {
                    quest: QuestId(10),
                    min_level: 6,
                    level: 5,
                },
                Issue::ZeroCount {
                    quest: QuestId(10),
                    index: 0,
                },
            ]
        );
    }

    #[test]
    fn reports_unknown_prerequisite() {
        let mut q = quest(10);
        q.prerequisites.any_of = vec![QuestId(77)];
        assert_eq!(
            dataset(vec![q]).validate(),
            vec![Issue::UnknownReference {
                from: Ref::Quest(QuestId(10)),
                to: Ref::Quest(QuestId(77)),
            }]
        );
    }

    #[test]
    fn reports_prerequisite_cycle_once() {
        let requires = |id, prerequisite| Quest {
            prerequisites: Prerequisites {
                all_of: vec![QuestId(prerequisite)],
                ..Default::default()
            },
            ..quest(id)
        };
        let issues = dataset(vec![
            requires(1, 2),
            requires(2, 3),
            requires(3, 1),
            quest(4),
        ])
        .validate();
        assert_eq!(
            issues,
            vec![Issue::PrerequisiteCycle {
                quests: vec![QuestId(1), QuestId(2), QuestId(3), QuestId(1)],
            }]
        );
        assert_eq!(
            issues[0].to_string(),
            "prerequisite cycle: quest 1 -> quest 2 -> quest 3 -> quest 1"
        );
    }

    #[test]
    fn a_cycle_with_a_way_out_is_fine() {
        // 1 needs 2 or 3; 2 needs 1. Through 3, both can be done.
        let one = Quest {
            prerequisites: Prerequisites {
                any_of: vec![QuestId(2), QuestId(3)],
                ..Default::default()
            },
            ..quest(1)
        };
        let two = Quest {
            prerequisites: Prerequisites {
                all_of: vec![QuestId(1)],
                ..Default::default()
            },
            ..quest(2)
        };
        assert_eq!(dataset(vec![one, two, quest(3)]).validate(), Vec::new());
    }

    #[test]
    fn exclusive_quests_are_not_a_cycle() {
        let exclusive = |id, other| Quest {
            prerequisites: Prerequisites {
                exclusive_with: vec![QuestId(other)],
                ..Default::default()
            },
            ..quest(id)
        };
        assert_eq!(
            dataset(vec![exclusive(1, 2), exclusive(2, 1)]).validate(),
            Vec::new()
        );
    }

    #[test]
    fn reports_item_as_end() {
        let mut q = quest(10);
        q.ends = vec![Endpoint::Item(ItemId(5))];
        assert_eq!(
            dataset(vec![q]).validate(),
            vec![Issue::ItemEnd { quest: QuestId(10) }]
        );
    }
}
