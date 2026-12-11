//! Character snapshots from the `addon/WoWGuideMaker` addon's SavedVariables file. The
//! tables are read by `exchange::snapshot`, which also reads the addon's character strings.

use std::collections::BTreeMap;

pub use exchange::SNAPSHOT_PREFIX;
pub use exchange::snapshot::StringError;
use exchange::snapshot::addon_errors;
use exchange::snapshot::field;
pub use exchange::snapshot::from_string;
use exchange::snapshot::from_value;
pub use exchange::snapshot::is_string;
pub use exchange::snapshot::to_string;
use model::Snapshot;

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
}

/// Every character's snapshot in `SavedVariables/WoWGuideMaker.lua`, by character key (the
/// full name, "Bertram Greenfall", or `Realm/Name Surname` where the client reports a realm;
/// the first name alone from before the addon kept surnames). Characters without a snapshot
/// yet are left out.
pub fn parse(source: &str) -> Result<BTreeMap<String, Snapshot>, SnapshotError> {
    let root = lua_literal::assignments(source)?
        .into_iter()
        .find(|assignment| assignment.target == "WoWGuideMakerDB" && assignment.keys.is_empty())
        .ok_or(SnapshotError::Missing)?
        .value;
    let mut snapshots = BTreeMap::new();
    for (name, entry) in field(&root, "characters")
        .map(lua::pairs)
        .unwrap_or_default()
    {
        let Some(name) = lua::text(&name).map(|name| name.into_owned()) else {
            continue;
        };
        if let Some(snapshot) = field(entry, "snapshot") {
            for error in addon_errors(snapshot) {
                tracing::warn!(character = %name, "the addon could not read {error}");
            }
            snapshots.insert(
                name.clone(),
                from_value(&name, snapshot, field(entry, "events")),
            );
        }
    }
    if snapshots.is_empty() {
        return Err(SnapshotError::Empty);
    }
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::EventKind;
    use model::FactionId;
    use model::MapId;
    use model::Position;
    use model::QuestId;
    use model::Race;
    use model::TaxiNodeId;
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
					["gained"] = 450,
				}, -- [1]
				{
					["t"] = 1764150100,
					["e"] = "level",
					["reached"] = 3,
					["level"] = 3,
					["xp"] = 0,
					["played"] = 2280,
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
				["played"] = 4000,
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
				["flightMasters"] = {
					4551, -- [1]
				},
				["reputation"] = {
					{
						576, -- [1]
						-3500, -- [2]
					}, -- [1]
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
        assert!(snapshot.flights.contains(&TaxiNodeId(23)));
        assert_eq!(snapshot.flight_masters, [model::NpcId(4551)].into());
        // Timbermaw Hold, Hostile 2500/3000: below 0 in the file.
        assert_eq!(snapshot.reputation, [(FactionId(576), -3500)].into());
        assert_eq!(snapshot.events.len(), 2);
        assert_eq!(snapshot.events[0].kind, EventKind::TurnIn(QuestId(747)));
        assert_eq!(snapshot.events[1].kind, EventKind::LevelUp(3));
        // XP, the turn-in's reward and /played, when the addon logged them.
        assert_eq!(
            (
                snapshot.events[0].xp,
                snapshot.events[0].gained,
                snapshot.events[0].played
            ),
            (Some(100), Some(450), None)
        );
        assert_eq!(snapshot.events[1].played, Some(2280));
        assert_eq!(snapshot.played, Some(4000));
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
