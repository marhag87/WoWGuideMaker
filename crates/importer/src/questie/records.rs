//! Typed QuestieDB records. These keep Questie's meaning and units (zone ids, map percentages,
//! bitmasks); conversion to `model` types happens in `convert`.
//!
//! Field indices are from QuestieDB's `src/meta/<entity>Meta.lua`.

use std::collections::BTreeMap;

use ciborium::Value;

use crate::questie::RawQuestieDb;
use crate::questie::lua;
use crate::questie::store::EntityKind;
use crate::questie::store::RawRow;

/// Spawn points by Questie zone (AreaTable id), in map percentages (0–100).
pub type ZoneSpawns = BTreeMap<u16, Vec<SpawnPoint>>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnPoint {
    pub x: f32,
    pub y: f32,
}

impl SpawnPoint {
    /// Questie's `{-1, -1}`: "inside an instance", no map position.
    pub fn is_instance(&self) -> bool {
        self.x < 0.0 && self.y < 0.0
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Givers {
    pub npcs: Vec<u32>,
    pub objects: Vec<u32>,
    pub items: Vec<u32>,
}

impl Givers {
    pub fn is_empty(&self) -> bool {
        self.npcs.is_empty() && self.objects.is_empty() && self.items.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveTarget {
    pub id: u32,
    pub text: Option<String>,
    /// Questie's map icon for the objective; [`ICON_INTERACT`] on a creature means using
    /// something on it (taming it, say) rather than killing it.
    pub icon: Option<u32>,
}

/// `Questie.ICON_TYPE_INTERACT`.
pub const ICON_INTERACT: u32 = 17;

/// `Questie.ICON_TYPE_EVENT`: something happens at the target's spot. On a creature it is
/// often a hidden marker ("Credit", Andorhal Tower One) rather than anyone to kill or talk to.
pub const ICON_EVENT: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct KillCredit {
    /// Any of these NPCs gives credit.
    pub npcs: Vec<u32>,
    /// The NPC the objective is named after.
    pub base_npc: u32,
    pub text: Option<String>,
}

/// Questie's six positional objective groups. Counts are not stored by Questie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Objectives {
    pub creatures: Vec<ObjectiveTarget>,
    pub objects: Vec<ObjectiveTarget>,
    pub items: Vec<ObjectiveTarget>,
    /// A standing to reach: faction (`Faction.dbc` id) and value, in the game's points.
    pub reputation: Vec<(u32, i32)>,
    pub kill_credit: Vec<KillCredit>,
    pub spells: Vec<ObjectiveTarget>,
}

impl Objectives {
    pub fn is_empty(&self) -> bool {
        self.creatures.is_empty()
            && self.objects.is_empty()
            && self.items.is_empty()
            && self.reputation.is_empty()
            && self.kill_credit.is_empty()
            && self.spells.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trigger {
    pub text: Option<String>,
    pub spawns: ZoneSpawns,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestieQuest {
    pub id: u32,
    pub name: String,
    pub started_by: Givers,
    pub finished_by: Givers,
    pub required_level: u8,
    /// Can be `-1` for quests that scale with the player.
    pub quest_level: i16,
    /// Bitmask, see `raceMaskById` in QuestieDB. `0` means any race.
    pub required_races: u64,
    /// Bitmask, see `classKeys` in QuestieDB. `0` means any class.
    pub required_classes: u32,
    pub objectives_text: Vec<String>,
    pub trigger_end: Option<Trigger>,
    pub objectives: Objectives,
    pub source_item: Option<u32>,
    /// All of these must be completed.
    pub pre_quest_group: Vec<u32>,
    /// One of these must be completed.
    pub pre_quest_single: Vec<u32>,
    pub exclusive_to: Vec<u32>,
    /// Positive AreaTable id, or negative QuestSort id (class, profession, ...).
    pub zone_or_sort: i32,
    pub required_skill: Option<(u16, u16)>,
    pub required_source_items: Vec<u32>,
    pub next_quest_in_chain: Option<u32>,
    pub quest_flags: u32,
    pub special_flags: u32,
    pub parent_quest: Option<u32>,
    pub breadcrumb_for: Option<u32>,
    pub breadcrumbs: Vec<u32>,
    pub required_max_level: Option<u8>,
    /// Reputation given: faction (`Faction.dbc` id) and amount.
    pub reputation_reward: Vec<(u32, i32)>,
    /// The standing needed to take the quest, at least (`requiredMinRep`, slot 19) and at most
    /// (`requiredMaxRep`, slot 20): faction and value, in the game's points.
    pub required_min_rep: Option<(u32, i32)>,
    pub required_max_rep: Option<(u32, i32)>,
}

impl QuestieQuest {
    pub const FLAG_RAID: u32 = 64;
    pub const FLAG_DAILY: u32 = 4096;
    pub const FLAG_WEEKLY: u32 = 32768;
    pub const SPECIAL_REPEATABLE: u32 = 1;

    pub fn is_repeatable(&self) -> bool {
        self.special_flags & Self::SPECIAL_REPEATABLE != 0
            || self.quest_flags & (Self::FLAG_DAILY | Self::FLAG_WEEKLY) != 0
    }

    /// QuestieDB's quest categories for holidays and recurring events
    /// (`constants.sortKeys` in `src/corrections/enum/quests.lua`): Winter Veil, Harvest
    /// Festival, Children's Week, Love is in the Air, Pilgrim's Bounty, Noblegarden, Brewfest,
    /// Midsummer, Lunar Festival, Darkmoon Faire, Day of the Dead, Seasonal and Hallow's End.
    pub const HOLIDAY_SORTS: [i32; 13] = [
        -404, -402, -378, -376, -375, -374, -370, -369, -366, -364, -41, -22, -21,
    ];
    /// The "Special" category, where Classic files Children's Week.
    pub const SPECIAL_SORT: i32 = -284;
    /// One-off world events that aren't running on Forever: the Ahn'Qiraj war effort and the
    /// Scourge Invasion.
    pub const WORLD_EVENT_SORTS: [i32; 2] = [-365, -368];

    /// A quest from an event: a holiday, only there while it runs, or a world event that isn't
    /// running. Children's Week is filed under Special with other quests; its chain starts
    /// with the orphan matrons' "Children's Week", and the importer drops the rest of a chain
    /// with it.
    pub fn is_event(&self) -> bool {
        Self::HOLIDAY_SORTS.contains(&self.zone_or_sort)
            || Self::WORLD_EVENT_SORTS.contains(&self.zone_or_sort)
            || (self.zone_or_sort == Self::SPECIAL_SORT && self.name == "Children's Week")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestieNpc {
    pub id: u32,
    pub name: String,
    pub min_level: u8,
    pub max_level: u8,
    /// cmangos rank: 0 normal, 1 elite, 2 rare elite, 3 boss, 4 rare.
    pub rank: u8,
    pub spawns: ZoneSpawns,
    pub zone_id: u16,
    pub quest_starts: Vec<u32>,
    pub quest_ends: Vec<u32>,
    /// `"A"`, `"H"`, `"AH"`, or `None` (hostile to both). `"AH"` is "not hostile": neutral
    /// beasts (the Mottled Boar) have it as well as townsfolk, and Forever's own NPCs, which
    /// have no [`QuestieNpc::faction`], all have it.
    pub friendly_to: Option<String>,
    /// The client's FactionTemplate id (`factionID`): `None` where QuestieDB has none.
    pub faction: Option<u16>,
    pub sub_name: Option<String>,
    pub npc_flags: u32,
}

impl QuestieNpc {
    pub const FLAG_VENDOR: u32 = 4;
    pub const FLAG_FLIGHT_MASTER: u32 = 8;
    pub const FLAG_TRAINER: u32 = 16;
    pub const FLAG_INNKEEPER: u32 = 128;
    pub const FLAG_AUCTIONEER: u32 = 4096;
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestieObject {
    pub id: u32,
    pub name: String,
    pub quest_starts: Vec<u32>,
    pub quest_ends: Vec<u32>,
    pub spawns: ZoneSpawns,
    pub zone_id: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestieItem {
    pub id: u32,
    pub name: String,
    pub npc_drops: Vec<u32>,
    pub object_drops: Vec<u32>,
    /// Containers (other items) the item comes from.
    pub item_drops: Vec<u32>,
    pub start_quest: Option<u32>,
    /// Quests that give the item when handed in (`questRewards`).
    pub quest_rewards: Vec<u32>,
    /// The client's item flags: [`QuestieItem::FLAG_PLAYER_CAST`] and the others.
    pub flags: u32,
    /// The client's item class and, within it, its subclass: [`QuestieItem::CLASS_QUEST`] and
    /// the others.
    pub class: u8,
    pub subclass: u8,
    pub vendors: Vec<u32>,
}

impl QuestieItem {
    /// Potions, food, bombs and other things used up.
    pub const CLASS_CONSUMABLE: u8 = 0;
    pub const CLASS_REAGENT: u8 = 5;
    /// Cloth, leather, herbs, ore, gems, meat.
    pub const CLASS_TRADE_GOODS: u8 = 7;
    pub const CLASS_QUEST: u8 = 12;
    pub const CLASS_MISCELLANEOUS: u8 = 15;
    /// Potions and elixirs, among the consumables.
    pub const SUBCLASS_POTION: u8 = 3;
    /// Made by a player's profession (dynamite, armor kits).
    pub const FLAG_PLAYER_CAST: u32 = 64;
    /// Everyone in the group may loot their own: a quest's item (the Azure Key).
    pub const FLAG_MULTI_DROP: u32 = 2048;
}

/// All typed QuestieDB records.
#[derive(Debug, Default)]
pub struct QuestieDb {
    pub quests: BTreeMap<u32, QuestieQuest>,
    pub npcs: BTreeMap<u32, QuestieNpc>,
    pub objects: BTreeMap<u32, QuestieObject>,
    pub items: BTreeMap<u32, QuestieItem>,
}

impl QuestieDb {
    pub fn from_raw(raw: &RawQuestieDb) -> Self {
        Self {
            quests: raw
                .rows(EntityKind::Quest)
                .map(|row| (row.id, quest(row)))
                .collect(),
            npcs: raw
                .rows(EntityKind::Npc)
                .map(|row| (row.id, npc(row)))
                .collect(),
            objects: raw
                .rows(EntityKind::Object)
                .map(|row| (row.id, object(row)))
                .collect(),
            items: raw
                .rows(EntityKind::Item)
                .map(|row| (row.id, item(row)))
                .collect(),
        }
    }
}

fn int(row: &RawRow, index: u8) -> i64 {
    row.field(index).and_then(lua::int).unwrap_or(0)
}

fn small<T: TryFrom<i64> + Default>(row: &RawRow, index: u8) -> T {
    T::try_from(int(row, index)).unwrap_or_default()
}

fn optional_id(row: &RawRow, index: u8) -> Option<u32> {
    u32::try_from(int(row, index)).ok().filter(|&id| id != 0)
}

fn text(row: &RawRow, index: u8) -> Option<String> {
    row.field(index)
        .and_then(lua::text)
        .map(|text| text.into_owned())
}

fn ids(row: &RawRow, index: u8) -> Vec<u32> {
    row.field(index).map(lua::ids).unwrap_or_default()
}

fn givers(value: Option<&Value>) -> Givers {
    let group = |index| {
        value
            .and_then(|value| lua::get(value, index))
            .map(lua::ids)
            .unwrap_or_default()
    };
    Givers {
        npcs: group(1),
        objects: group(2),
        items: group(3),
    }
}

pub(crate) fn zone_spawns(value: &Value) -> ZoneSpawns {
    let mut spawns = ZoneSpawns::new();
    for (zone, points) in lua::pairs(value) {
        let Some(zone) = lua::int(&zone).and_then(|zone| u16::try_from(zone).ok()) else {
            continue;
        };
        let points: Vec<SpawnPoint> = lua::array(points)
            .into_iter()
            .flatten()
            .filter_map(|point| {
                Some(SpawnPoint {
                    x: lua::number(lua::get(point, 1)?)? as f32,
                    y: lua::number(lua::get(point, 2)?)? as f32,
                })
            })
            .collect();
        spawns.entry(zone).or_default().extend(points);
    }
    spawns
}

fn targets(group: Option<&Value>) -> Vec<ObjectiveTarget> {
    group
        .map(lua::array)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(ObjectiveTarget {
                id: u32::try_from(lua::int(lua::get(entry, 1)?)?).ok()?,
                text: lua::get(entry, 2)
                    .and_then(lua::text)
                    .map(|text| text.into_owned()),
                icon: lua::get(entry, 3)
                    .and_then(lua::int)
                    .and_then(|icon| u32::try_from(icon).ok()),
            })
        })
        .collect()
}

/// A `{faction, value}` pair.
fn standing(value: &Value) -> Option<(u32, i32)> {
    Some((
        u32::try_from(lua::int(lua::get(value, 1)?)?).ok()?,
        i32::try_from(lua::int(lua::get(value, 2)?)?).ok()?,
    ))
}

/// A reputation objective: QuestieDB has one `{faction, value}` pair (Magram Alliance's
/// `{93, 3000}`); a list of them reads too.
fn standings(value: &Value) -> Vec<(u32, i32)> {
    if let Some(one) = standing(value) {
        return vec![one];
    }
    lua::array(value)
        .into_iter()
        .flatten()
        .filter_map(standing)
        .collect()
}

fn objectives(value: Option<&Value>) -> Objectives {
    let Some(value) = value else {
        return Objectives::default();
    };
    let group = |index| lua::get(value, index);
    Objectives {
        creatures: targets(group(1)),
        objects: targets(group(2)),
        items: targets(group(3)),
        reputation: group(4).map(standings).unwrap_or_default(),
        kill_credit: group(5)
            .map(lua::array)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some(KillCredit {
                    npcs: lua::ids(lua::get(entry, 1)?),
                    base_npc: u32::try_from(lua::int(lua::get(entry, 2)?)?).ok()?,
                    text: lua::get(entry, 3)
                        .and_then(lua::text)
                        .map(|text| text.into_owned()),
                })
            })
            .collect(),
        spells: targets(group(6)),
    }
}

fn quest(row: &RawRow) -> QuestieQuest {
    QuestieQuest {
        id: row.id,
        name: text(row, 1).unwrap_or_default(),
        started_by: givers(row.field(2)),
        finished_by: givers(row.field(3)),
        required_level: small(row, 4),
        quest_level: small(row, 5),
        required_races: small(row, 6),
        required_classes: small(row, 7),
        objectives_text: row
            .field(8)
            .map(lua::array)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter_map(lua::text)
            .map(|text| text.into_owned())
            .collect(),
        trigger_end: row.field(9).map(|value| Trigger {
            text: lua::get(value, 1)
                .and_then(lua::text)
                .map(|text| text.into_owned()),
            spawns: lua::get(value, 2).map(zone_spawns).unwrap_or_default(),
        }),
        objectives: objectives(row.field(10)),
        source_item: optional_id(row, 11),
        pre_quest_group: ids(row, 12),
        pre_quest_single: ids(row, 13),
        exclusive_to: ids(row, 16),
        zone_or_sort: small(row, 17),
        required_skill: row.field(18).and_then(|pair| {
            Some((
                u16::try_from(lua::int(lua::get(pair, 1)?)?).ok()?,
                u16::try_from(lua::int(lua::get(pair, 2)?)?).ok()?,
            ))
        }),
        required_source_items: ids(row, 21),
        next_quest_in_chain: optional_id(row, 22),
        quest_flags: small(row, 23),
        special_flags: small(row, 24),
        parent_quest: optional_id(row, 25),
        breadcrumb_for: optional_id(row, 27),
        breadcrumbs: ids(row, 28),
        required_max_level: Some(small(row, 32)).filter(|&level| level != 0),
        required_min_rep: row.field(19).and_then(standing),
        required_max_rep: row.field(20).and_then(standing),
        reputation_reward: row
            .field(26)
            .map(lua::array)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter_map(|pair| {
                Some((
                    u32::try_from(lua::int(lua::get(pair, 1)?)?).ok()?,
                    i32::try_from(lua::int(lua::get(pair, 2)?)?).ok()?,
                ))
            })
            .collect(),
    }
}

fn npc(row: &RawRow) -> QuestieNpc {
    QuestieNpc {
        id: row.id,
        name: text(row, 1).unwrap_or_default(),
        min_level: small(row, 4),
        max_level: small(row, 5),
        rank: small(row, 6),
        spawns: row.field(7).map(zone_spawns).unwrap_or_default(),
        zone_id: small(row, 9),
        quest_starts: ids(row, 10),
        quest_ends: ids(row, 11),
        friendly_to: text(row, 13),
        faction: optional_id(row, 12).and_then(|id| u16::try_from(id).ok()),
        sub_name: text(row, 14),
        npc_flags: small(row, 15),
    }
}

fn object(row: &RawRow) -> QuestieObject {
    QuestieObject {
        id: row.id,
        name: text(row, 1).unwrap_or_default(),
        quest_starts: ids(row, 2),
        quest_ends: ids(row, 3),
        spawns: row.field(4).map(zone_spawns).unwrap_or_default(),
        zone_id: small(row, 5),
    }
}

fn item(row: &RawRow) -> QuestieItem {
    QuestieItem {
        id: row.id,
        name: text(row, 1).unwrap_or_default(),
        npc_drops: ids(row, 2),
        object_drops: ids(row, 3),
        item_drops: ids(row, 4),
        start_quest: optional_id(row, 5),
        quest_rewards: ids(row, 6),
        flags: small(row, 7),
        class: small(row, 12),
        subclass: small(row, 13),
        vendors: ids(row, 14),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int_value(n: i64) -> Value {
        Value::Integer(n.into())
    }

    fn bytes(text: &str) -> Value {
        Value::Bytes(text.as_bytes().to_vec())
    }

    #[test]
    fn decodes_quest_fields() {
        // Shapes copied from real rows (quest 7 and 33 in the Forever build).
        let mut fields = BTreeMap::new();
        fields.insert(1, bytes("Kobold Camp Cleanup"));
        fields.insert(2, Value::Array(vec![Value::Array(vec![int_value(197)])]));
        fields.insert(3, Value::Array(vec![Value::Array(vec![int_value(197)])]));
        fields.insert(4, int_value(1));
        fields.insert(5, int_value(2));
        fields.insert(6, int_value(4_294_967_373));
        fields.insert(
            10,
            Value::Map(vec![(
                int_value(3),
                Value::Array(vec![Value::Array(vec![
                    int_value(750),
                    Value::Null,
                    int_value(0),
                ])]),
            )]),
        );
        fields.insert(13, Value::Array(vec![int_value(783)]));
        let quest = quest(&RawRow { id: 7, fields });
        assert_eq!(quest.name, "Kobold Camp Cleanup");
        assert_eq!(quest.started_by.npcs, vec![197]);
        assert_eq!(quest.quest_level, 2);
        assert_eq!(quest.required_races, 4_294_967_373);
        assert_eq!(quest.objectives.items[0].id, 750);
        assert!(quest.objectives.creatures.is_empty());
        assert_eq!(quest.pre_quest_single, vec![783]);
    }

    #[test]
    fn decodes_standings() {
        // Magram Alliance (1367): a reputation objective, `{[4]={93, 3000}}`.
        let pair = |faction, value| Value::Array(vec![int_value(faction), int_value(value)]);
        let mut fields = BTreeMap::new();
        fields.insert(1, bytes("Magram Alliance"));
        fields.insert(10, Value::Map(vec![(int_value(4), pair(93, 3000))]));
        let magram = quest(&RawRow { id: 1367, fields });
        assert_eq!(magram.objectives.reputation, vec![(93, 3000)]);
        assert!(!magram.objectives.is_empty());
        assert_eq!(magram.required_min_rep, None);
        // Broken Tears (1369): Friendly with the Magram to take it. A quest for those below
        // Neutral (9259's shape).
        let mut fields = BTreeMap::new();
        fields.insert(19, pair(93, 3000));
        fields.insert(20, pair(21, -6000));
        let tears = quest(&RawRow { id: 1369, fields });
        assert_eq!(tears.required_min_rep, Some((93, 3000)));
        assert_eq!(tears.required_max_rep, Some((21, -6000)));
        assert!(tears.objectives.reputation.is_empty());
    }

    #[test]
    fn decodes_spawns() {
        let value = Value::Map(vec![(
            int_value(12),
            Value::Array(vec![
                Value::Array(vec![Value::Float(42.72), Value::Float(62.81)]),
                Value::Array(vec![int_value(-1), int_value(-1)]),
            ]),
        )]);
        let spawns = zone_spawns(&value);
        assert_eq!(spawns[&12].len(), 2);
        assert!((spawns[&12][0].x - 42.72).abs() < 1e-4);
        assert!(spawns[&12][1].is_instance());
    }
}
