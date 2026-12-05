//! Data model for WoWGuideMaker.
//!
//! Pure data types plus validation. No I/O: datasets are produced by the importer and handed
//! to the simulator and planner. See `docs/data-model.md`.

pub mod character;
pub mod dataset;
pub mod dungeon;
pub mod enclosure;
pub mod entity;
pub mod ids;
pub mod navigation;
pub mod position;
pub mod quest;
pub mod snapshot;
pub mod source;
pub mod starts;
pub mod travel;
pub mod validate;
pub mod zone;

#[cfg(any(test, feature = "fixture"))]
pub mod fixture;

pub use character::Class;
pub use character::Faction;
pub use character::Race;
pub use dataset::Dataset;
pub use dataset::DatasetMeta;
pub use dungeon::Dungeon;
pub use dungeon::DungeonCorrection;
pub use dungeon::DungeonRun;
pub use dungeon::Summon;
pub use dungeon::WingOf;
pub use enclosure::Enclosure;
pub use entity::GameObject;
pub use entity::Item;
pub use entity::ItemSource;
pub use entity::NAMED_SPAWNS;
pub use entity::Npc;
pub use entity::Rank;
pub use entity::Service;
pub use ids::DungeonId;
pub use ids::ItemId;
pub use ids::MapId;
pub use ids::NpcId;
pub use ids::ObjectId;
pub use ids::QuestId;
pub use ids::SkillId;
pub use ids::SpellId;
pub use ids::TaxiNodeId;
pub use ids::UiMapId;
pub use position::LevelRange;
pub use position::Position;
pub use quest::Endpoint;
pub use quest::HiddenQuest;
pub use quest::Objective;
pub use quest::ObservedCount;
pub use quest::Prerequisites;
pub use quest::Quest;
pub use quest::QuestTag;
pub use quest::Requirements;
pub use quest::Rewards;
pub use quest::SkillRequirement;
pub use quest::XpCorrection;
pub use snapshot::EventKind;
pub use snapshot::Following;
pub use snapshot::GameEvent;
pub use snapshot::Snapshot;
pub use snapshot::SnapshotObjective;
pub use snapshot::SnapshotQuest;
pub use source::DropChance;
pub use source::Source;
pub use source::Sourced;
pub use travel::TaxiNode;
pub use travel::TaxiPath;
pub use travel::Transport;
pub use travel::TransportFaction;
pub use travel::TransportKind;
pub use travel::TravelSpell;
pub use travel::WorldPortal;
pub use travel::ZoneSpot;
pub use validate::Issue;
pub use validate::Ref;
pub use zone::Zone;
pub use zone::ZoneCell;
pub use zone::ZoneChunks;
pub use zone::ZoneHints;
