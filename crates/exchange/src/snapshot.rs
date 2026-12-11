//! Character snapshots from the `addon/WoWGuideMaker` addon, as CBOR values: what its
//! SavedVariables tables and its character strings both decode to.

use std::collections::BTreeMap;

use ciborium::Value;
use model::Class;
use model::EventKind;
use model::Faction;
use model::FactionId;
use model::Following;
use model::GameEvent;
use model::ItemId;
use model::MapId;
use model::NpcId;
use model::Position;
use model::QuestId;
use model::Race;
use model::Snapshot;
use model::SnapshotObjective;
use model::SnapshotQuest;
use model::TaxiNodeId;

use crate::codec::SHARED_SNAPSHOT_PREFIX;
use crate::codec::SNAPSHOT_PREFIX;
use crate::codec::decode_game_string;
use crate::codec::encode_game_string;
use crate::lua;

#[derive(Debug, thiserror::Error)]
pub enum StringError {
    #[error("not a character string from the addon (it starts with {SNAPSHOT_PREFIX})")]
    NotAString,
    #[error("the character string is damaged: {0}")]
    Damaged(String),
    #[error("the character string has no snapshot yet; /reload in game first")]
    Empty,
}

/// A character from the string the addon shows: `WGM1S:` + base64 of the Deflate-compressed
/// CBOR of `{ character = name, snapshot = …, events = …, addon = …, following = …, skipped =
/// … }`, made with the client's `C_EncodingUtil`. `skipped` is the quest ids of the skip line
/// in the guide the character imported last (`export::SKIP_PREFIX`).
pub fn from_string(string: &str) -> Result<Snapshot, StringError> {
    if string.trim().starts_with(SHARED_SNAPSHOT_PREFIX) {
        let cbor = decode_game_string(SHARED_SNAPSHOT_PREFIX, string)
            .ok_or_else(|| StringError::Damaged("not valid base64 and Deflate".to_owned()))?;
        return ciborium::from_reader(cbor.as_slice())
            .map_err(|error| StringError::Damaged(error.to_string()));
    }
    if !string.trim().starts_with(SNAPSHOT_PREFIX) {
        return Err(StringError::NotAString);
    }
    let cbor = decode_game_string(SNAPSHOT_PREFIX, string)
        .ok_or_else(|| StringError::Damaged("not valid base64 and Deflate".to_owned()))?;
    let root: Value = ciborium::from_reader(cbor.as_slice())
        .map_err(|error| StringError::Damaged(error.to_string()))?;
    let name = text(&root, "character").unwrap_or_default();
    let snapshot = field(&root, "snapshot").ok_or(StringError::Empty)?;
    let mut parsed = from_value(&name, snapshot, field(&root, "events"));
    parsed.addon = text(&root, "addon");
    parsed.following = field(&root, "following").and_then(following);
    parsed.skipped = field(&root, "skipped")
        .map(lua::ids)
        .unwrap_or_default()
        .into_iter()
        .map(QuestId)
        .collect();
    Ok(parsed)
}

/// Whether `text` is a character string [`from_string`] reads: the addon's, or one a page kept
/// from a shared guide (which a tester's report holds), rather than a SavedVariables file.
pub fn is_string(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with(SNAPSHOT_PREFIX) || text.starts_with(SHARED_SNAPSHOT_PREFIX)
}

/// The guide RestedXP had the character on (`following`), when it named one.
fn following(entry: &Value) -> Option<Following> {
    Some(Following {
        guide: text(entry, "guide")?,
        group: text(entry, "group"),
        step: int(entry, "step").and_then(|step| u32::try_from(step).ok()),
    })
}

/// A character string as the addon makes it, from the table it serializes (a CBOR value):
/// for tests and tools.
pub fn to_string(root: &Value) -> String {
    let mut cbor = Vec::new();
    // Writing to a Vec can't fail.
    let _ = ciborium::into_writer(root, &mut cbor);
    encode_game_string(SNAPSHOT_PREFIX, &cbor)
}

/// A character from a shared guide, as the page keeps it (`SHARED_SNAPSHOT_PREFIX`), which
/// [`from_string`] reads back.
pub fn to_shared_string(snapshot: &Snapshot) -> String {
    let mut cbor = Vec::new();
    // Writing to a Vec can't fail.
    let _ = ciborium::into_writer(snapshot, &mut cbor);
    encode_game_string(SHARED_SNAPSHOT_PREFIX, &cbor)
}

/// A character's snapshot and event log, from the addon's tables.
pub fn from_value(name: &str, snapshot: &Value, events: Option<&Value>) -> Snapshot {
    let mut parsed = character(name, snapshot);
    parsed.events = events
        .map(lua::pairs)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, event)| game_event(event))
        .collect();
    parsed.events.sort_by_key(|event| event.time);
    parsed
}

/// What the addon couldn't read in game (its snapshot's `errors` list), to show the player.
pub fn addon_errors(snapshot: &Value) -> Vec<String> {
    field(snapshot, "errors")
        .map(lua::pairs)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, error)| lua::text(error).map(|error| error.into_owned()))
        .collect()
}

/// A named field of a Lua table.
pub fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    lua::pairs(entry)
        .into_iter()
        .find(|(key, _)| lua::is_key(key, name))
        .map(|(_, value)| value)
}

fn text(entry: &Value, name: &str) -> Option<String> {
    field(entry, name)
        .and_then(lua::text)
        .map(|text| text.into_owned())
}

fn int(entry: &Value, name: &str) -> Option<i64> {
    field(entry, name).and_then(lua::int)
}

fn number(entry: &Value, name: &str) -> Option<f64> {
    field(entry, name).and_then(lua::number)
}

fn flag(entry: &Value, name: &str) -> bool {
    matches!(field(entry, name), Some(Value::Bool(true)))
}

fn position(entry: Option<&Value>) -> Option<Position> {
    let entry = entry?;
    Some(Position::new(
        MapId(u16::try_from(int(entry, "instance")?).ok()?),
        number(entry, "x")? as f32,
        number(entry, "y")? as f32,
    ))
}

fn character(name: &str, entry: &Value) -> Snapshot {
    let count = |field| {
        int(entry, field)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0)
    };
    Snapshot {
        character: name.to_owned(),
        time: int(entry, "time").unwrap_or(0),
        build: text(entry, "build").unwrap_or_default(),
        race: text(entry, "race").and_then(|token| race(&token, faction(entry))),
        class: text(entry, "class").and_then(|token| class(&token)),
        faction: faction(entry),
        level: u8::try_from(int(entry, "level").unwrap_or(1)).unwrap_or(1),
        xp: count("xp"),
        xp_max: count("xpMax"),
        rested: count("rested"),
        money: count("money"),
        position: position(field(entry, "position")),
        bind: text(entry, "bind"),
        bind_position: position(field(entry, "bindPosition")),
        hearth_cooldown: number(entry, "hearthCooldown").unwrap_or(0.0) as f32,
        completed: field(entry, "completed")
            .map(lua::ids)
            .unwrap_or_default()
            .into_iter()
            .map(QuestId)
            .collect(),
        log: field(entry, "log")
            .map(lua::pairs)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, quest)| log_quest(quest))
            .collect(),
        flights: field(entry, "flights")
            .map(lua::ids)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| u16::try_from(id).ok().map(TaxiNodeId))
            .collect(),
        flight_names: field(entry, "flightNames")
            .map(lua::array)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .filter_map(lua::text)
            .map(|name| name.into_owned())
            .collect(),
        flight_masters: field(entry, "flightMasters")
            .map(lua::ids)
            .unwrap_or_default()
            .into_iter()
            .map(NpcId)
            .collect(),
        played: optional_count(entry, "played"),
        events: Vec::new(),
        addon: None,
        following: None,
        skipped: Default::default(),
        bags: items(entry, "bags"),
        bank: items(entry, "bank"),
        reputation: standings(entry),
    }
}

/// Standing by faction, from the addon's list of `{ faction, value }` pairs (`reputation`); the
/// value may be below 0 (Unfriendly, Hostile).
fn standings(entry: &Value) -> BTreeMap<FactionId, i32> {
    field(entry, "reputation")
        .map(lua::array)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|pair| {
            let faction = lua::get(pair, 1)
                .and_then(lua::int)
                .and_then(|id| u32::try_from(id).ok())?;
            let value = lua::get(pair, 2)
                .and_then(lua::int)
                .and_then(|value| i32::try_from(value).ok())?;
            Some((FactionId(faction), value))
        })
        .collect()
}

/// Items and how many, from the addon's list of `{ id, count }` pairs (`bags`, `bank`). The
/// same item twice is added up.
fn items(entry: &Value, name: &str) -> BTreeMap<ItemId, u32> {
    let mut items = BTreeMap::new();
    for pair in field(entry, name)
        .map(lua::array)
        .unwrap_or_default()
        .into_iter()
        .flatten()
    {
        let id = lua::get(pair, 1)
            .and_then(lua::int)
            .and_then(|id| u32::try_from(id).ok());
        let count = lua::get(pair, 2)
            .and_then(lua::int)
            .and_then(|count| u32::try_from(count).ok());
        if let (Some(id), Some(count)) = (id, count)
            && count > 0
        {
            *items.entry(ItemId(id)).or_insert(0) += count;
        }
    }
    items
}

/// A count that may be missing (older addons): `None` then.
fn optional_count(entry: &Value, name: &str) -> Option<u32> {
    int(entry, name).and_then(|value| u32::try_from(value).ok())
}

fn game_event(entry: &Value) -> Option<GameEvent> {
    let quest = || {
        int(entry, "quest")
            .and_then(|id| u32::try_from(id).ok())
            .map(QuestId)
    };
    let kind = match text(entry, "e")?.as_str() {
        "accept" => EventKind::Accept(quest()?),
        "turnin" => EventKind::TurnIn(quest()?),
        "level" => EventKind::LevelUp(u8::try_from(int(entry, "reached")?).ok()?),
        "bind" => EventKind::Bind,
        _ => return None,
    };
    Some(GameEvent {
        time: int(entry, "t")?,
        kind,
        level: u8::try_from(int(entry, "level").unwrap_or(0)).unwrap_or(0),
        xp: optional_count(entry, "xp"),
        gained: optional_count(entry, "gained"),
        played: optional_count(entry, "played"),
    })
}

fn log_quest(entry: &Value) -> Option<SnapshotQuest> {
    let id = u32::try_from(int(entry, "id")?).ok()?;
    Some(SnapshotQuest {
        id: QuestId(id),
        title: text(entry, "title").unwrap_or_default(),
        complete: flag(entry, "complete"),
        time_left: number(entry, "timeLeft").map(|seconds| seconds as f32),
        objectives: field(entry, "objectives")
            .map(lua::pairs)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, objective)| SnapshotObjective {
                text: text(objective, "text").unwrap_or_default(),
                kind: text(objective, "type").unwrap_or_default(),
                fulfilled: int(objective, "fulfilled").and_then(|n| u32::try_from(n).ok()),
                required: int(objective, "required").and_then(|n| u32::try_from(n).ok()),
                finished: flag(objective, "finished"),
            })
            .collect(),
    })
}

/// `UnitFactionGroup`: "Alliance" or "Horde".
fn faction(entry: &Value) -> Option<Faction> {
    match text(entry, "faction")?.as_str() {
        "Alliance" => Some(Faction::Alliance),
        "Horde" => Some(Faction::Horde),
        _ => None,
    }
}

/// `UnitRace` file tokens. Forever's Skyborne has one race per faction; its token isn't
/// verified yet, so any token naming Skyborne counts, and the faction picks the side.
fn race(token: &str, faction: Option<Faction>) -> Option<Race> {
    if token.to_lowercase().contains("skyborne") {
        return match faction? {
            Faction::Alliance => Some(Race::SkyborneAlliance),
            Faction::Horde => Some(Race::SkyborneHorde),
        };
    }
    Some(match token {
        "Human" => Race::Human,
        "Orc" => Race::Orc,
        "Dwarf" => Race::Dwarf,
        "NightElf" => Race::NightElf,
        "Scourge" | "Undead" => Race::Undead,
        "Tauren" => Race::Tauren,
        "Gnome" => Race::Gnome,
        "Troll" => Race::Troll,
        _ => return None,
    })
}

/// `UnitClass` file tokens ("HUNTER").
fn class(token: &str) -> Option<Class> {
    Class::ALL
        .into_iter()
        .find(|class| format!("{class:?}").to_uppercase() == token)
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    /// A list of `{ id, count }` pairs, as the addon writes the bags.
    fn pairs(items: &[(i64, i64)]) -> Value {
        Value::Array(
            items
                .iter()
                .map(|&(id, count)| {
                    Value::Array(vec![
                        Value::Integer(id.into()),
                        Value::Integer(count.into()),
                    ])
                })
                .collect(),
        )
    }

    #[test]
    fn reads_a_character_string() -> TestResult {
        let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
        let snapshot = Value::Map(vec![
            (key("race"), key("Tauren")),
            (key("class"), key("HUNTER")),
            (key("level"), Value::Integer(9.into())),
            (key("xp"), Value::Integer(4969.into())),
            (key("xpMax"), Value::Integer(6500.into())),
            (
                key("completed"),
                Value::Array(vec![Value::Integer(747.into())]),
            ),
            // Older addons sent professions; they're left alone.
            (
                key("professions"),
                Value::Map(vec![(
                    Value::Integer(356.into()),
                    Value::Integer(20.into()),
                )]),
            ),
            (
                key("log"),
                Value::Array(vec![Value::Map(vec![
                    (key("id"), Value::Integer(95805.into())),
                    (key("title"), key("Grace of An'she and Mu'sha")),
                    (key("timeLeft"), Value::Float(312.5)),
                ])]),
            ),
            // `{ id, count }` pairs: the hearthstone, linen in two stacks, and the mallet in
            // the bank.
            (
                key("bags"),
                pairs(&[(6948, 1), (2589, 20), (2589, 7), (4, 0)]),
            ),
            (key("bank"), pairs(&[(9240, 1)])),
            // `{ faction, value }` pairs: Timbermaw Hold, Hostile 150/3000.
            (key("reputation"), pairs(&[(576, -5850)])),
            // OpenMap's record of the flight points learned.
            (
                key("flightNames"),
                Value::Array(vec![key("Sun Rock Retreat, Stonetalon Mountains")]),
            ),
            // A flight master that taught one without its map opening: Michael Garrett.
            (
                key("flightMasters"),
                Value::Array(vec![Value::Integer(4551.into())]),
            ),
        ]);
        let events = Value::Array(vec![Value::Map(vec![
            (key("t"), Value::Integer(100.into())),
            (key("e"), key("turnin")),
            (key("quest"), Value::Integer(747.into())),
            (key("level"), Value::Integer(2.into())),
        ])]);
        let root = Value::Map(vec![
            (key("character"), key("Nahoom")),
            (key("snapshot"), snapshot),
            (key("events"), events),
            (key("addon"), key("1+dd3f8d07")),
            (
                key("skipped"),
                Value::Array(vec![
                    Value::Integer(90017.into()),
                    Value::Integer(5621.into()),
                ]),
            ),
            (
                key("following"),
                Value::Map(vec![
                    (key("guide"), key("Tauren Hunter 1-10 v1")),
                    (key("group"), key("WoWGuideMaker")),
                    (key("step"), Value::Integer(42.into())),
                ]),
            ),
        ]);
        let string = to_string(&root);
        // Pasted text may wrap.
        let wrapped = format!("  {}\n{}  ", &string[..20], &string[20..]);
        let snapshot = from_string(&wrapped)?;
        assert_eq!(snapshot.character, "Nahoom");
        assert_eq!((snapshot.level, snapshot.xp), (9, 4969));
        // Which addon made it, and where RestedXP had the character: a tester's report.
        assert_eq!(snapshot.addon.as_deref(), Some("1+dd3f8d07"));
        assert_eq!(
            snapshot.following,
            Some(Following {
                guide: "Tauren Hunter 1-10 v1".to_owned(),
                group: Some("WoWGuideMaker".to_owned()),
                step: Some(42),
            })
        );
        // The skipped quests of the guide it imported last.
        assert_eq!(snapshot.skipped, [QuestId(5621), QuestId(90017)].into());
        assert_eq!(snapshot.race, Some(Race::Tauren));
        assert!(snapshot.completed.contains(&QuestId(747)));
        assert_eq!(snapshot.events.len(), 1);
        assert_eq!(snapshot.log[0].time_left, Some(312.5));
        assert_eq!(
            snapshot.bags,
            [(ItemId(2589), 27), (ItemId(6948), 1)].into(),
            "stacks added up, nothing of none"
        );
        assert_eq!(snapshot.bank, [(ItemId(9240), 1)].into());
        assert_eq!(snapshot.reputation, [(FactionId(576), -5850)].into());
        assert_eq!(
            snapshot.flight_names,
            ["Sun Rock Retreat, Stonetalon Mountains".to_owned()].into()
        );
        assert_eq!(snapshot.flight_masters, [NpcId(4551)].into());
        assert!(snapshot.has_item(ItemId(9240)) && !snapshot.has_item(ItemId(9241)));
        assert!(matches!(from_string("hello"), Err(StringError::NotAString)));
        assert!(matches!(
            from_string("WGM1S:not base64!"),
            Err(StringError::Damaged(_))
        ));
        // A character from a shared guide, kept by the page, reads back as it was.
        let shared = to_shared_string(&snapshot);
        assert!(shared.starts_with(SHARED_SNAPSHOT_PREFIX));
        assert_eq!(from_string(&shared)?, snapshot);
        assert!(matches!(
            from_string("WGM1P:not base64!"),
            Err(StringError::Damaged(_))
        ));
        // Both kinds are told from a SavedVariables file (`wgm replan --snapshot`).
        assert!(is_string(&shared) && is_string(&format!("\n{string}")));
        assert!(!is_string("WoWGuideMakerDB = {}"));
        Ok(())
    }

    #[test]
    fn skyborne_takes_its_side_from_the_faction() {
        assert_eq!(
            race("Skyborne", Some(Faction::Horde)),
            Some(Race::SkyborneHorde)
        );
        assert_eq!(
            race("SkyborneAlliance", Some(Faction::Alliance)),
            Some(Race::SkyborneAlliance)
        );
        assert_eq!(race("Skyborne", None), None, "no faction, no side");
        assert_eq!(race("Tauren", Some(Faction::Horde)), Some(Race::Tauren));
        assert_eq!(race("Pandaren", Some(Faction::Horde)), None);
    }
}
