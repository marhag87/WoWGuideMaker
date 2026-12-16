//! The OpenMap addon (MIT): Forever's flight network and transports, generated from the
//! client's tables, plus flight times it measured in game.
//!
//! - `Data/Forever/FlightData.lua`: `ns.MapFlights = { nodes = {...}, paths = {...} }`.
//!   - `nodes[id] = { name, continent, worldX, worldY, factions }`, where factions is
//!     1 Alliance, 2 Horde, 3 both.
//!   - `paths[i] = { from, to, length (yards), cost (copper), points }`.
//! - `Data/Forever/Places.lua`: `ns.MapPlaces = { instances = {...}, transports = {...} }`.
//!   - `instances[i] = { continent, x, y, { { mapID, name, raid, minLevel, maxLevel }, ... } }`:
//!     a dungeon's entrance, in world yards, with its wings; or `{ nil, x, y, { ... }, map =
//!     uiMapID }`, a spot on that zone's map (0..1).
//!   - `transports[i] = { kind, route, continent, x, y, toContinent, toX, toY, faction = ? }`.
//!   - `sailings[i] = { kind, route, { { continent, { x1, y1, x2, y2, ... } }, ... } }`: a
//!     ride's way as drawn on the maps, in pieces, the ship out of sight between them.
//! - `SavedVariables/OpenMap.lua`: `flightTimes["<from name>|<to name>"] = seconds`, for direct
//!   legs flown with OpenMap loaded.

use std::collections::BTreeMap;

use ciborium::Value;

use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;

#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapNode {
    pub name: String,
    pub continent: u16,
    pub x: f64,
    pub y: f64,
    /// 1 Alliance, 2 Horde, 3 both.
    pub factions: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapPath {
    pub from: u16,
    pub to: u16,
    /// Along the flight's actual curve, in yards.
    pub length: f64,
    /// Copper.
    pub cost: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapTransport {
    /// `"boat"`, `"zeppelin"` or `"airship"`.
    pub kind: String,
    pub route: String,
    pub from: (u16, f64, f64),
    pub to: (u16, f64, f64),
    /// 1 Alliance, 2 Horde; `None` for both.
    pub faction: Option<u8>,
}

/// A ride's way as OpenMap draws it: a piece for each stretch the ship is seen on a map, out of
/// sight between them (a loading screen). Grom'gol's zeppelin to Undercity is two pieces on the
/// Eastern Kingdoms, a ride between maps one on each.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapSailing {
    /// `"boat"`, `"zeppelin"` or `"airship"`.
    pub kind: String,
    pub route: String,
    /// Each piece's continent and points, in world yards.
    pub pieces: Vec<(u16, Vec<(f64, f64)>)>,
}

/// A dungeon's entrance and the instances entered there (a dungeon's wings, or raids next
/// to it).
#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapInstance {
    pub at: OpenMapSpot,
    pub wings: Vec<OpenMapWing>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpenMapSpot {
    /// Continent and world yards.
    World(u16, f64, f64),
    /// A UiMap and a spot on it, 0..1.
    Zone(u32, f64, f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenMapWing {
    /// The instance's map id.
    pub map: u16,
    pub name: String,
    pub raid: bool,
    pub min_level: u8,
    pub max_level: u8,
}

/// Everything read from OpenMap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenMapData {
    pub nodes: BTreeMap<u16, OpenMapNode>,
    pub paths: Vec<OpenMapPath>,
    pub instances: Vec<OpenMapInstance>,
    pub transports: Vec<OpenMapTransport>,
    pub sailings: Vec<OpenMapSailing>,
    /// Measured direct flight times in seconds, by `(from name, to name)`.
    pub flight_times: BTreeMap<(String, String), f64>,
}

/// Reads OpenMap's `FlightData.lua`, `Places.lua` and (optionally) its SavedVariables.
pub fn read(
    flight_data: &str,
    places: &str,
    saved_variables: Option<&str>,
) -> Result<OpenMapData, LuaError> {
    let flights = table(flight_data, "ns.MapFlights")?;
    let mut data = OpenMapData::default();
    if let Some(nodes) = field(&flights, "nodes") {
        for (id, node) in lua::pairs(nodes) {
            let id = lua::int(&id).and_then(|id| u16::try_from(id).ok());
            if let (Some(id), Some(node)) = (id, read_node(node)) {
                data.nodes.insert(id, node);
            }
        }
    }
    if let Some(paths) = field(&flights, "paths") {
        data.paths = lua::array(paths)
            .into_iter()
            .flatten()
            .filter_map(read_path)
            .collect();
    }
    let places = table(places, "ns.MapPlaces")?;
    if let Some(instances) = field(&places, "instances") {
        data.instances = lua::array(instances)
            .into_iter()
            .flatten()
            .filter_map(read_instance)
            .collect();
    }
    if let Some(transports) = field(&places, "transports") {
        data.transports = lua::array(transports)
            .into_iter()
            .flatten()
            .filter_map(read_transport)
            .collect();
    }
    if let Some(sailings) = field(&places, "sailings") {
        data.sailings = lua::array(sailings)
            .into_iter()
            .flatten()
            .filter_map(read_sailing)
            .collect();
    }
    if let Some(saved) = saved_variables {
        for assignment in lua_literal::assignments(saved)? {
            if let Some(times) = find(&assignment.value, "flightTimes") {
                for (key, seconds) in lua::pairs(times) {
                    let (Some(key), Some(seconds)) = (lua::text(&key), lua::number(seconds)) else {
                        continue;
                    };
                    if let Some((from, to)) = key.split_once('|') {
                        data.flight_times
                            .insert((from.to_owned(), to.to_owned()), seconds);
                    }
                }
            }
        }
    }
    Ok(data)
}

fn table(source: &str, target: &str) -> Result<Value, LuaError> {
    Ok(lua_literal::assignments(source)?
        .into_iter()
        .find(|assignment| assignment.target == target && assignment.keys.is_empty())
        .map_or(Value::Null, |assignment| assignment.value))
}

fn field<'a>(table: &'a Value, name: &str) -> Option<&'a Value> {
    match table {
        Value::Map(entries) => entries
            .iter()
            .find(|(key, _)| lua::is_key(key, name))
            .map(|(_, value)| value),
        _ => None,
    }
}

/// Depth-first search for a key anywhere in nested tables.
fn find<'a>(table: &'a Value, name: &str) -> Option<&'a Value> {
    let Value::Map(entries) = table else {
        return None;
    };
    entries.iter().find_map(|(key, value)| {
        if lua::is_key(key, name) {
            Some(value)
        } else {
            find(value, name)
        }
    })
}

fn small<T: TryFrom<i64>>(value: Option<&Value>) -> Option<T> {
    T::try_from(lua::int(value?)?).ok()
}

fn read_node(node: &Value) -> Option<OpenMapNode> {
    Some(OpenMapNode {
        name: lua::text(lua::get(node, 1)?)?.into_owned(),
        continent: small(lua::get(node, 2))?,
        x: lua::number(lua::get(node, 3)?)?,
        y: lua::number(lua::get(node, 4)?)?,
        factions: small(lua::get(node, 5)).unwrap_or(3),
    })
}

fn read_path(path: &Value) -> Option<OpenMapPath> {
    Some(OpenMapPath {
        from: small(lua::get(path, 1))?,
        to: small(lua::get(path, 2))?,
        length: lua::number(lua::get(path, 3)?)?,
        cost: small(lua::get(path, 4)).unwrap_or(0),
    })
}

fn read_instance(instance: &Value) -> Option<OpenMapInstance> {
    let number = |index| lua::get(instance, index).and_then(lua::number);
    let (x, y) = (number(2)?, number(3)?);
    let at = match small(lua::get(instance, 1)) {
        Some(continent) => OpenMapSpot::World(continent, x, y),
        None => OpenMapSpot::Zone(small(field(instance, "map"))?, x, y),
    };
    let wings = lua::array(lua::get(instance, 4)?)
        .into_iter()
        .flatten()
        .filter_map(|wing| {
            Some(OpenMapWing {
                map: small(lua::get(wing, 1))?,
                name: lua::text(lua::get(wing, 2)?)?.into_owned(),
                raid: matches!(lua::get(wing, 3), Some(Value::Bool(true))),
                min_level: small(lua::get(wing, 4))?,
                max_level: small(lua::get(wing, 5))?,
            })
        })
        .collect();
    Some(OpenMapInstance { at, wings })
}

fn read_transport(transport: &Value) -> Option<OpenMapTransport> {
    let number = |index| lua::get(transport, index).and_then(lua::number);
    Some(OpenMapTransport {
        kind: lua::text(lua::get(transport, 1)?)?.into_owned(),
        route: lua::text(lua::get(transport, 2)?)?.into_owned(),
        from: (small(lua::get(transport, 3))?, number(4)?, number(5)?),
        to: (small(lua::get(transport, 6))?, number(7)?, number(8)?),
        faction: small(field(transport, "faction")),
    })
}

fn read_sailing(sailing: &Value) -> Option<OpenMapSailing> {
    let pieces = lua::array(lua::get(sailing, 3)?)
        .into_iter()
        .flatten()
        .filter_map(|piece| {
            let numbers: Vec<f64> = lua::array(lua::get(piece, 2)?)
                .into_iter()
                .flatten()
                .filter_map(lua::number)
                .collect();
            let points = numbers
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[x, y]| (*x, *y))
                .collect();
            Some((small(lua::get(piece, 1))?, points))
        })
        .collect();
    Some(OpenMapSailing {
        kind: lua::text(lua::get(sailing, 1)?)?.into_owned(),
        route: lua::text(lua::get(sailing, 2)?)?.into_owned(),
        pieces,
    })
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    const FLIGHTS: &str = r#"
        local _, ns = ...
        ns.MapFlights = {
            nodes = {
                [21] = { "Kargath, Badlands", 0, -6634.0, -2180.1, 2 },
                [75] = { "Thorium Point, Searing Gorge", 0, -6554.9, -1100.0, 2 },
            },
            paths = {
                { 75, 21, 2100, 110, { -6555, -1100, -6634, -2180 } },
            },
        }
    "#;

    const PLACES: &str = r#"
        local _, ns = ...
        ns.MapPlaces = {
            instances = {
                { 1, -751.1, -2209.2, { { 43, "Wailing Caverns", false, 15, 24 } } },
                { 0, -7522.5, -1233.0, { { 229, "Lower Blackrock Spire", false, 55, 60 }, { 409, "Molten Core", true, 60, 60 } } },
                { nil, 0.085, 0.593, { { 2959, "City of Dalaran", false, 28, 35 } }, map = 1416 },
            },
            transports = {
                { "zeppelin", "Grom'gol - Orgrimmar", 0, -12464.0, 231.6, 1, 1360.9, -4631.3 },
                { "boat", "Theramore", 1, 1.0, 2.0, 1, 3.0, 4.0, faction = 1 },
            },
            sailings = {
                { "zeppelin", "Orgrimmar Zepplins", { { 0, { -12407, 212, -12366, 34 } }, { 0, { 2299, -1002, 2063, 235 } } } },
            },
        }
    "#;

    const SAVED: &str = r#"
OpenMapDB = {
["zeppelins"] = true,
["flightTimes"] = {
["Thorium Point, Searing Gorge|Kargath, Badlands"] = 70,
},
}
"#;

    #[test]
    fn reads_flights_transports_and_times() -> TestResult {
        let data = read(FLIGHTS, PLACES, Some(SAVED))?;
        assert_eq!(data.nodes[&21].name, "Kargath, Badlands");
        assert_eq!(data.nodes[&75].factions, 2);
        assert_eq!(
            data.paths,
            vec![OpenMapPath {
                from: 75,
                to: 21,
                length: 2100.0,
                cost: 110,
            }]
        );
        assert_eq!(data.instances.len(), 3);
        assert_eq!(data.instances[0].at, OpenMapSpot::World(1, -751.1, -2209.2));
        assert_eq!(
            data.instances[0].wings,
            vec![OpenMapWing {
                map: 43,
                name: "Wailing Caverns".to_owned(),
                raid: false,
                min_level: 15,
                max_level: 24,
            }]
        );
        assert!(data.instances[1].wings[1].raid);
        assert_eq!(data.instances[2].at, OpenMapSpot::Zone(1416, 0.085, 0.593));
        assert_eq!(data.transports.len(), 2);
        assert_eq!(data.transports[0].kind, "zeppelin");
        assert_eq!(data.transports[0].to, (1, 1360.9, -4631.3));
        assert_eq!(data.transports[0].faction, None);
        assert_eq!(data.transports[1].faction, Some(1));
        assert_eq!(
            data.sailings,
            vec![OpenMapSailing {
                kind: "zeppelin".to_owned(),
                route: "Orgrimmar Zepplins".to_owned(),
                pieces: vec![
                    (0, vec![(-12407.0, 212.0), (-12366.0, 34.0)]),
                    (0, vec![(2299.0, -1002.0), (2063.0, 235.0)]),
                ],
            }]
        );
        let key = (
            "Thorium Point, Searing Gorge".to_owned(),
            "Kargath, Badlands".to_owned(),
        );
        assert_eq!(data.flight_times.get(&key), Some(&70.0));
        Ok(())
    }
}
