use std::collections::BTreeMap;
use std::rc::Rc;

use serde::Deserialize;
use serde::Serialize;

use crate::dungeon::Dungeon;
use crate::enclosure::Enclosure;
use crate::entity::GameObject;
use crate::entity::Item;
use crate::entity::Npc;
use crate::ids::DungeonId;
use crate::ids::ItemId;
use crate::ids::NpcId;
use crate::ids::ObjectId;
use crate::ids::QuestId;
use crate::ids::TaxiNodeId;
use crate::ids::UiMapId;
use crate::navigation::NavGraph;
use crate::position::Position;
use crate::quest::Endpoint;
use crate::quest::Quest;
use crate::reputation::Reputation;
use crate::travel::TaxiNode;
use crate::travel::TaxiPath;
use crate::travel::Transport;
use crate::travel::TravelSpell;
use crate::zone::Zone;
use crate::zone::ZoneHints;

/// Everything the simulator and planner know about the game world.
///
/// Entities are kept in `BTreeMap`s keyed by id, so iteration order is deterministic. They
/// serialize as plain lists; deserializing rejects duplicate ids.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Dataset {
    pub meta: DatasetMeta,
    #[serde(default, with = "keyed_seq")]
    pub quests: BTreeMap<QuestId, Quest>,
    #[serde(default, with = "keyed_seq")]
    pub npcs: BTreeMap<NpcId, Npc>,
    #[serde(default, with = "keyed_seq")]
    pub objects: BTreeMap<ObjectId, GameObject>,
    #[serde(default, with = "keyed_seq")]
    pub items: BTreeMap<ItemId, Item>,
    #[serde(default, with = "keyed_seq")]
    pub taxi_nodes: BTreeMap<TaxiNodeId, TaxiNode>,
    #[serde(default)]
    pub taxi_paths: Vec<TaxiPath>,
    #[serde(default)]
    pub transports: Vec<Transport>,
    /// Zone maps, for showing positions as zone percentages.
    #[serde(default, with = "keyed_seq")]
    pub zones: BTreeMap<UiMapId, Zone>,
    /// Which zone positions are in, learned from spawns; see [`Dataset::zone_at`].
    #[serde(default)]
    pub zone_hints: ZoneHints,
    /// Areas left and entered only through their exits (mesas, walled camps).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enclosures: Vec<Enclosure>,
    /// Class spells that go somewhere fixed: teleports and portals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub travel_spells: Vec<TravelSpell>,
    /// How to get around on foot, per map, built from the game client's terrain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation: Vec<Rc<NavGraph>>,
    /// Instances, with their quests and what is found inside.
    #[serde(default, with = "keyed_seq")]
    pub dungeons: BTreeMap<DungeonId, Dungeon>,
    /// Factions whose standing opens a way (Timbermaw Hold's tunnels) or quests (Barkskin
    /// Burrow's), with where characters start and what kills give.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reputations: Vec<Reputation>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetMeta {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Copyright and licence notices for third-party data in the dataset, which must travel
    /// with it (OpenMap's MIT licence when its flight data is included).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

impl Dataset {
    pub fn quest(&self, id: QuestId) -> Option<&Quest> {
        self.quests.get(&id)
    }

    pub fn npc(&self, id: NpcId) -> Option<&Npc> {
        self.npcs.get(&id)
    }

    pub fn object(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
    }

    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items.get(&id)
    }

    pub fn taxi_node(&self, id: TaxiNodeId) -> Option<&TaxiNode> {
        self.taxi_nodes.get(&id)
    }

    pub fn dungeon(&self, id: DungeonId) -> Option<&Dungeon> {
        self.dungeons.get(&id)
    }

    /// The zone a position is in, with its map coordinates (0–100).
    ///
    /// Zone maps are overlapping rectangles, and the game decides the real zone from the
    /// terrain's areas. So this asks, in order:
    ///
    /// 1. the terrain: the zone of the chunk under the position, if its zone map contains it
    ///    (see [`crate::ZoneChunks`]; only where the client's map data was read at import),
    ///    unless the spawns near it are in a zone the terrain doesn't see (under ground or
    ///    indoors: [`ZoneHints::indoors`]);
    /// 2. the [`ZoneHints`] near the position: the nearest cell whose zone map contains it;
    /// 3. otherwise, of the zone maps containing it, the one it is furthest inside (see
    ///    [`Zone::margin`]).
    ///
    /// The import report says how often this agrees with QuestieDB's zone for spawns.
    pub fn zone_at(&self, position: &Position) -> Option<(&Zone, f32, f32)> {
        let zone = crate::zone::zone_of(&self.zones, &self.zone_hints, position)?;
        let (x, y) = zone.local(position)?;
        Some((zone, x, y))
    }

    /// Where a quest endpoint can be found. Empty for item endpoints and unknown ids.
    pub fn endpoint_positions(&self, endpoint: Endpoint) -> &[Position] {
        match endpoint {
            Endpoint::Npc(id) => self.npc(id).map_or(&[], |npc| &npc.spawns),
            Endpoint::Object(id) => self.object(id).map_or(&[], |object| &object.spawns),
            Endpoint::Item(_) => &[],
        }
    }
}

/// Entities that carry their own id, so a map of them can be stored as a list.
pub trait Keyed {
    type Key: Ord + Copy + std::fmt::Display;

    fn key(&self) -> Self::Key;
}

macro_rules! keyed {
    ($ty:ty, $key:ty) => {
        impl Keyed for $ty {
            type Key = $key;

            fn key(&self) -> $key {
                self.id
            }
        }
    };
}

keyed!(Quest, QuestId);
keyed!(Npc, NpcId);
keyed!(GameObject, ObjectId);
keyed!(Item, ItemId);
keyed!(TaxiNode, TaxiNodeId);
keyed!(Zone, UiMapId);
keyed!(Dungeon, DungeonId);

/// Serde adapter: `BTreeMap<K, T>` as a list of `T`, keyed by `T::key()`.
mod keyed_seq {
    use std::collections::BTreeMap;

    use serde::Deserialize;
    use serde::Deserializer;
    use serde::Serialize;
    use serde::Serializer;
    use serde::de::Error;

    use super::Keyed;

    pub(super) fn serialize<S, T>(
        map: &BTreeMap<T::Key, T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Keyed + Serialize,
    {
        serializer.collect_seq(map.values())
    }

    pub(super) fn deserialize<'de, D, T>(deserializer: D) -> Result<BTreeMap<T::Key, T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Keyed + Deserialize<'de>,
    {
        let mut map = BTreeMap::new();
        for value in Vec::<T>::deserialize(deserializer)? {
            let key = value.key();
            if map.insert(key, value).is_some() {
                return Err(D::Error::custom(format!("duplicate {key}")));
            }
        }
        Ok(map)
    }
}
