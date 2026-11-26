//! Character snapshots from the `addon/WoWGuideMaker` addon (its SavedVariables file).

use std::collections::BTreeMap;

use ciborium::Value;
use model::Class;
use model::EventKind;
use model::GameEvent;
use model::MapId;
use model::Position;
use model::Profession;
use model::QuestId;
use model::Race;
use model::Snapshot;
use model::SnapshotObjective;
use model::SnapshotQuest;
use model::TaxiNodeId;

use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error(transparent)]
    Lua(#[from] LuaError),
    #[error("SavedVariables has no WoWGuideMakerDB")]
    Missing,
    #[error("no character has a snapshot yet; /reload in game first")]
    Empty,
    #[error("not a character string from the addon (it starts with {SNAPSHOT_PREFIX})")]
    NotAString,
    #[error("the character string is damaged: {0}")]
    Damaged(String),
}

/// Prefix of character strings from the addon (`/wgm`, Copy my character).
pub const SNAPSHOT_PREFIX: &str = "WGM1S:";

/// A character from the string the addon shows: `WGM1S:` + base64 of the Deflate-compressed
/// CBOR of `{ character = name, snapshot = …, events = … }`, made with the client's
/// `C_EncodingUtil`.
pub fn from_string(text: &str) -> Result<Snapshot, SnapshotError> {
    use base64::Engine;
    use std::io::Read;

    let encoded: String = text
        .trim()
        .strip_prefix(SNAPSHOT_PREFIX)
        .ok_or(SnapshotError::NotAString)?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let compressed = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    )
    .decode(encoded)
    .map_err(|error| SnapshotError::Damaged(error.to_string()))?;
    let mut cbor = Vec::new();
    flate2::read::DeflateDecoder::new(compressed.as_slice())
        .read_to_end(&mut cbor)
        .map_err(|error| SnapshotError::Damaged(error.to_string()))?;
    let root: Value = ciborium::from_reader(cbor.as_slice())
        .map_err(|error| SnapshotError::Damaged(error.to_string()))?;
    let name = text_of(&root, "character").unwrap_or_default();
    let snapshot = get(&root, "snapshot").ok_or(SnapshotError::Empty)?;
    Ok(entry(&name, snapshot, get(&root, "events")))
}

/// A character string as the addon makes it, from the table it serializes (a CBOR value):
/// for tests and tools.
pub fn to_string(root: &Value) -> String {
    use base64::Engine;
    use std::io::Write as _;

    let mut cbor = Vec::new();
    // Writing to a Vec can't fail.
    let _ = ciborium::into_writer(root, &mut cbor);
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = encoder.write_all(&cbor);
    let compressed = encoder.finish().unwrap_or_default();
    format!(
        "{SNAPSHOT_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(compressed)
    )
}

fn text_of(entry: &Value, name: &str) -> Option<String> {
    text(entry, name)
}

/// A character's snapshot and event log.
fn entry(name: &str, snapshot: &Value, events: Option<&Value>) -> Snapshot {
    for error in get(snapshot, "errors").map(lua::pairs).unwrap_or_default() {
        if let Some(error) = lua::text(error.1) {
            tracing::warn!(character = %name, "the addon could not read {error}");
        }
    }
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

/// Every character's snapshot in `SavedVariables/WoWGuideMaker.lua`, by character key (the
/// name, or `Realm/Name` where the client reports a realm). Characters without a snapshot
/// yet are left out.
pub fn parse(source: &str) -> Result<BTreeMap<String, Snapshot>, SnapshotError> {
    let root = lua_literal::assignments(source)?
        .into_iter()
        .find(|assignment| assignment.target == "WoWGuideMakerDB" && assignment.keys.is_empty())
        .ok_or(SnapshotError::Missing)?
        .value;
    let mut snapshots = BTreeMap::new();
    for (name, entry) in get(&root, "characters").map(lua::pairs).unwrap_or_default() {
        let Some(name) = lua::text(&name).map(|name| name.into_owned()) else {
            continue;
        };
        if let Some(snapshot) = get(entry, "snapshot") {
            snapshots.insert(
                name.clone(),
                self::entry(&name, snapshot, get(entry, "events")),
            );
        }
    }
    if snapshots.is_empty() {
        return Err(SnapshotError::Empty);
    }
    Ok(snapshots)
}

fn get<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    lua::pairs(entry)
        .into_iter()
        .find(|(key, _)| lua::is_key(key, name))
        .map(|(_, value)| value)
}

fn text(entry: &Value, name: &str) -> Option<String> {
    get(entry, name)
        .and_then(lua::text)
        .map(|text| text.into_owned())
}

fn int(entry: &Value, name: &str) -> Option<i64> {
    get(entry, name).and_then(lua::int)
}

fn number(entry: &Value, name: &str) -> Option<f64> {
    get(entry, name).and_then(lua::number)
}

fn flag(entry: &Value, name: &str) -> bool {
    matches!(get(entry, name), Some(Value::Bool(true)))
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
        race: text(entry, "race").and_then(|token| race(&token)),
        class: text(entry, "class").and_then(|token| class(&token)),
        level: u8::try_from(int(entry, "level").unwrap_or(1)).unwrap_or(1),
        xp: count("xp"),
        xp_max: count("xpMax"),
        rested: count("rested"),
        money: count("money"),
        position: position(get(entry, "position")),
        bind: text(entry, "bind"),
        bind_position: position(get(entry, "bindPosition")),
        hearth_cooldown: number(entry, "hearthCooldown").unwrap_or(0.0) as f32,
        completed: get(entry, "completed")
            .map(lua::ids)
            .unwrap_or_default()
            .into_iter()
            .map(QuestId)
            .collect(),
        log: get(entry, "log")
            .map(lua::pairs)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, quest)| log_quest(quest))
            .collect(),
        professions: get(entry, "professions")
            .map(lua::pairs)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, rank)| {
                // Keyed by skill line id (Forever's C_SkillInfo) or by name (older clients).
                let profession = match lua::int(&key) {
                    Some(id) => Profession::from_skill(model::SkillId(u16::try_from(id).ok()?))?,
                    None => {
                        let name = lua::text(&key)?;
                        Profession::ALL
                            .into_iter()
                            .find(|profession| profession.name() == name)?
                    }
                };
                Some((profession, u16::try_from(lua::int(rank)?).ok()?))
            })
            .collect(),
        flights: get(entry, "flights")
            .map(lua::ids)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| u16::try_from(id).ok().map(TaxiNodeId))
            .collect(),
        events: Vec::new(),
    }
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
    })
}

fn log_quest(entry: &Value) -> Option<SnapshotQuest> {
    let id = u32::try_from(int(entry, "id")?).ok()?;
    Some(SnapshotQuest {
        id: QuestId(id),
        title: text(entry, "title").unwrap_or_default(),
        complete: flag(entry, "complete"),
        objectives: get(entry, "objectives")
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

/// `UnitRace` file tokens. Forever's Skyborne races aren't known yet (verify their tokens).
fn race(token: &str) -> Option<Race> {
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

    /// The shape WoW writes for SavedVariables.
    const SAVED: &str = r#"
WoWGuideMakerDB = {
	["characters"] = {
		["Forever/Nahoom"] = {
			["flights"] = {
				[23] = true,
			},
			["events"] = {
				{
					["t"] = 1764150000,
					["e"] = "turnin",
					["quest"] = 747,
					["level"] = 2,
					["xp"] = 100,
				}, -- [1]
				{
					["t"] = 1764150100,
					["e"] = "level",
					["reached"] = 3,
					["level"] = 3,
					["xp"] = 0,
				}, -- [2]
			},
			["snapshot"] = {
				["race"] = "Tauren",
				["class"] = "HUNTER",
				["level"] = 5,
				["xp"] = 1200,
				["xpMax"] = 2800,
				["rested"] = 0,
				["money"] = 1234,
				["time"] = 1764160000,
				["build"] = "1.60.1.71139",
				["position"] = {
					["instance"] = 1,
					["x"] = -2337.5,
					["y"] = -372.25,
				},
				["bind"] = "Camp Narache",
				["hearthCooldown"] = 0,
				["completed"] = {
					747, -- [1]
					752, -- [2]
				},
				["log"] = {
					{
						["id"] = 750,
						["title"] = "The Hunt Continues",
						["complete"] = false,
						["objectives"] = {
							{
								["text"] = "Mountain Cougar Pelt: 4/10",
								["type"] = "item",
								["fulfilled"] = 4,
								["required"] = 10,
								["finished"] = false,
							}, -- [1]
						},
					}, -- [1]
				},
				["professions"] = {
					["Mining"] = 1,
					["Unarmed"] = 5,
					[185] = 12,
				},
				["flights"] = {
					23, -- [1]
				},
			},
		},
	},
	["version"] = 1,
}
"#;

    #[test]
    fn reads_a_character_snapshot() -> TestResult {
        let snapshots = parse(SAVED)?;
        let snapshot = snapshots.get("Forever/Nahoom").ok_or("character")?;
        assert_eq!(snapshot.race, Some(Race::Tauren));
        assert_eq!(snapshot.class, Some(Class::Hunter));
        assert_eq!(
            (snapshot.level, snapshot.xp, snapshot.xp_max),
            (5, 1200, 2800)
        );
        assert_eq!(
            snapshot.position,
            Some(Position::new(MapId(1), -2337.5, -372.25))
        );
        assert_eq!(snapshot.completed.len(), 2);
        assert_eq!(snapshot.log.len(), 1);
        let pelts = &snapshot.log[0].objectives[0];
        assert_eq!((pelts.fulfilled, pelts.required), (Some(4), Some(10)));
        assert_eq!(snapshot.professions.get(&Profession::Mining), Some(&1));
        assert_eq!(
            snapshot.professions.get(&Profession::Cooking),
            Some(&12),
            "by skill line id"
        );
        assert_eq!(snapshot.professions.len(), 2, "weapon skills are ignored");
        assert!(snapshot.flights.contains(&TaxiNodeId(23)));
        assert_eq!(snapshot.events.len(), 2);
        assert_eq!(snapshot.events[0].kind, EventKind::TurnIn(QuestId(747)));
        assert_eq!(snapshot.events[1].kind, EventKind::LevelUp(3));
        Ok(())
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
            (
                key("professions"),
                Value::Map(vec![(
                    Value::Integer(356.into()),
                    Value::Integer(20.into()),
                )]),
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
        ]);
        let string = to_string(&root);
        // Pasted text may wrap.
        let wrapped = format!("  {}\n{}  ", &string[..20], &string[20..]);
        let snapshot = from_string(&wrapped)?;
        assert_eq!(snapshot.character, "Nahoom");
        assert_eq!((snapshot.level, snapshot.xp), (9, 4969));
        assert_eq!(snapshot.race, Some(Race::Tauren));
        assert!(snapshot.completed.contains(&QuestId(747)));
        assert_eq!(snapshot.professions.get(&Profession::Fishing), Some(&20));
        assert_eq!(snapshot.events.len(), 1);
        assert!(matches!(
            from_string("hello"),
            Err(SnapshotError::NotAString)
        ));
        assert!(matches!(
            from_string("WGM1S:not base64!"),
            Err(SnapshotError::Damaged(_))
        ));
        Ok(())
    }

    #[test]
    fn needs_a_snapshot() {
        assert!(matches!(
            parse("WoWGuideMakerDB = {}"),
            Err(SnapshotError::Empty)
        ));
        assert!(matches!(parse("Other = {}"), Err(SnapshotError::Missing)));
    }
}
