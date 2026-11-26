//! The in-game dump from `addon/WoWGuideMakerDump` (its SavedVariables file).
//!
//! It provides what only the game client knows: where each UiMap sits in the world (to turn
//! zone percentages into world yards) and the flight network.

use std::collections::BTreeMap;

use ciborium::Value;

use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;

#[derive(Debug, thiserror::Error)]
pub enum DumpError {
    #[error(transparent)]
    Lua(#[from] LuaError),
    #[error("SavedVariables has no WoWGuideMakerDumpDB")]
    Missing,
    #[error("the dump has no maps; run /wgmdump in game, then /reload")]
    NoMaps,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClientDump {
    /// Game version and build, e.g. `1.60.1.70291`.
    pub build: Option<String>,
    pub maps: BTreeMap<u32, UiMap>,
    pub taxi_nodes: BTreeMap<u16, DumpTaxiNode>,
    /// Direct flight hops, as `(from, to)` node ids.
    pub routes: Vec<(u16, u16)>,
}

impl ClientDump {
    /// Flight nodes without the client's deprecated placeholders (named `zzOLD…`).
    pub fn live_taxi_nodes(&self) -> impl Iterator<Item = (&u16, &DumpTaxiNode)> {
        self.taxi_nodes
            .iter()
            .filter(|(_, node)| !node.name.starts_with("zzOLD"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiMap {
    pub name: String,
    /// `Enum.UIMapType`: 0 cosmic, 1 world, 2 continent, 3 zone, 4 dungeon, 5 micro, 6 orphan.
    pub map_type: u8,
    pub parent: u32,
    /// `None` for maps the client can't place in the world (cosmic, world).
    pub placement: Option<MapPlacement>,
}

/// Where a UiMap sits in the world: the world positions of its map points (0,0), (1,0) and
/// (0,1). Three points describe the placement without assuming which world axis each map
/// axis follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapPlacement {
    /// Continent or instance id (`MapId` in the model).
    pub instance: u16,
    pub origin: [f64; 2],
    pub right: [f64; 2],
    pub down: [f64; 2],
}

impl MapPlacement {
    /// World position (yards) of map point `(x, y)`, both in `0.0..=1.0`.
    pub fn world(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.origin[0]
                + x * (self.right[0] - self.origin[0])
                + y * (self.down[0] - self.origin[0]),
            self.origin[1]
                + x * (self.right[1] - self.origin[1])
                + y * (self.down[1] - self.origin[1]),
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DumpTaxiNode {
    pub name: String,
    /// `Enum.FlightPathFaction`: 0 neutral, 1 Horde, 2 Alliance.
    pub faction: u8,
    pub instance: u16,
    pub x: f64,
    pub y: f64,
}

/// Parse the text of `SavedVariables/WoWGuideMakerDump.lua`.
pub fn parse(source: &str) -> Result<ClientDump, DumpError> {
    let root = lua_literal::assignments(source)?
        .into_iter()
        .find(|assignment| assignment.target == "WoWGuideMakerDumpDB" && assignment.keys.is_empty())
        .ok_or(DumpError::Missing)?
        .value;
    let field = |name: &str| {
        lua::pairs(&root)
            .into_iter()
            .find(|(key, _)| lua::is_key(key, name))
            .map(|(_, value)| value.clone())
    };

    let mut dump = ClientDump {
        build: field("build")
            .as_ref()
            .and_then(lua::text)
            .map(|text| text.into_owned()),
        ..ClientDump::default()
    };
    for (id, entry) in field("maps").as_ref().map(lua::pairs).unwrap_or_default() {
        if let Some(id) = lua::int(&id).and_then(|id| u32::try_from(id).ok()) {
            dump.maps.insert(id, ui_map(entry));
        }
    }
    if dump.maps.is_empty() {
        return Err(DumpError::NoMaps);
    }
    for (id, entry) in field("taxiNodes")
        .as_ref()
        .map(lua::pairs)
        .unwrap_or_default()
    {
        if let (Some(id), Some(node)) = (
            lua::int(&id).and_then(|id| u16::try_from(id).ok()),
            taxi_node(entry),
        ) {
            dump.taxi_nodes.insert(id, node);
        }
    }
    for (_, route) in field("routes").as_ref().map(lua::pairs).unwrap_or_default() {
        let node = |index| {
            lua::get(route, index)
                .and_then(lua::int)
                .and_then(|id| u16::try_from(id).ok())
        };
        if let (Some(from), Some(to)) = (node(1), node(2)) {
            dump.routes.push((from, to));
        }
    }
    dump.routes.sort_unstable();
    dump.routes.dedup();
    Ok(dump)
}

fn get<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    lua::pairs(entry)
        .into_iter()
        .find(|(key, _)| lua::is_key(key, name))
        .map(|(_, value)| value)
}

fn point(entry: &Value, name: &str) -> Option<[f64; 2]> {
    let value = get(entry, name)?;
    Some([
        lua::number(lua::get(value, 1)?)?,
        lua::number(lua::get(value, 2)?)?,
    ])
}

fn ui_map(entry: &Value) -> UiMap {
    let int = |name| get(entry, name).and_then(lua::int).unwrap_or(0);
    let placement = (|| {
        Some(MapPlacement {
            instance: u16::try_from(get(entry, "instance").and_then(lua::int)?).ok()?,
            origin: point(entry, "origin")?,
            right: point(entry, "right")?,
            down: point(entry, "down")?,
        })
    })();
    UiMap {
        name: get(entry, "name")
            .and_then(lua::text)
            .map(|text| text.into_owned())
            .unwrap_or_default(),
        map_type: u8::try_from(int("mapType")).unwrap_or_default(),
        parent: u32::try_from(int("parent")).unwrap_or_default(),
        placement,
    }
}

fn taxi_node(entry: &Value) -> Option<DumpTaxiNode> {
    Some(DumpTaxiNode {
        name: get(entry, "name")
            .and_then(lua::text)
            .map(|text| text.into_owned())
            .unwrap_or_default(),
        faction: u8::try_from(get(entry, "faction").and_then(lua::int).unwrap_or(0)).ok()?,
        instance: u16::try_from(get(entry, "instance").and_then(lua::int)?).ok()?,
        x: get(entry, "x").and_then(lua::number)?,
        y: get(entry, "y").and_then(lua::number)?,
    })
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    /// The shape WoW writes for SavedVariables.
    pub(crate) const SAMPLE: &str = r#"
WoWGuideMakerDumpDB = {
	["build"] = "1.60.1.70291",
	["version"] = 1,
	["maps"] = {
		[1429] = {
			["name"] = "Elwynn Forest",
			["mapType"] = 3,
			["parent"] = 1415,
			["instance"] = 0,
			["origin"] = { 1000.0, 2000.0 },
			["right"] = { 1000.0, 0.0 },
			["down"] = { -500.0, 2000.0 },
		},
		[947] = {
			["name"] = "Azeroth",
			["mapType"] = 1,
			["parent"] = 946,
		},
	},
	["taxiNodes"] = {
		[2] = { ["name"] = "Stormwind", ["faction"] = 2, ["instance"] = 0, ["x"] = -8835.0, ["y"] = 490.0 },
		[5] = { ["name"] = "Sentinel Hill", ["faction"] = 2, ["instance"] = 0, ["x"] = -10628.0, ["y"] = 1037.0 },
	},
	["routes"] = {
		["2-5"] = { 2, 5 },
		["5-2"] = { 5, 2 },
	},
}
"#;

    #[test]
    fn parses_saved_variables() -> TestResult {
        let dump = parse(SAMPLE)?;
        assert_eq!(dump.build.as_deref(), Some("1.60.1.70291"));
        assert_eq!(dump.maps.len(), 2);
        assert!(dump.maps[&947].placement.is_none());
        let elwynn = dump.maps[&1429].placement.ok_or("placement")?;
        assert_eq!(elwynn.instance, 0);
        assert_eq!(dump.taxi_nodes[&2].name, "Stormwind");
        assert_eq!(dump.routes, vec![(2, 5), (5, 2)]);
        Ok(())
    }

    #[test]
    fn world_position_interpolates_corners() -> TestResult {
        let elwynn = parse(SAMPLE)?.maps[&1429].placement.ok_or("placement")?;
        // Map x runs along world -y, map y along world -x (WoW's convention).
        assert_eq!(elwynn.world(0.0, 0.0), [1000.0, 2000.0]);
        assert_eq!(elwynn.world(0.5, 0.0), [1000.0, 1000.0]);
        assert_eq!(elwynn.world(0.5, 0.5), [250.0, 1000.0]);
        Ok(())
    }

    #[test]
    fn missing_maps_is_an_error() {
        assert!(matches!(
            parse("WoWGuideMakerDumpDB = { [\"version\"] = 1 }"),
            Err(DumpError::NoMaps)
        ));
        assert!(matches!(parse("Other = {}"), Err(DumpError::Missing)));
    }
}
