//! The OpenMap addon (MIT): Forever's flight network and transports, generated from the
//! client's tables, plus flight times it measured in game.
//!
//! - `Data/Forever/FlightData.lua`: `ns.MapFlights = { nodes = {...}, paths = {...} }`.
//!   - `nodes[id] = { name, continent, worldX, worldY, factions }`, where factions is
//!     1 Alliance, 2 Horde, 3 both.
//!   - `paths[i] = { from, to, length (yards), cost (copper), points }`.
//! - `Data/Forever/Places.lua`: `ns.MapPlaces = { transports = {...} }`.
//!   - `transports[i] = { kind, route, continent, x, y, toContinent, toX, toY, faction = ? }`.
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

/// Everything read from OpenMap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenMapData {
    pub nodes: BTreeMap<u16, OpenMapNode>,
    pub paths: Vec<OpenMapPath>,
    pub transports: Vec<OpenMapTransport>,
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
    if let Some(transports) = field(&places, "transports") {
        data.transports = lua::array(transports)
            .into_iter()
            .flatten()
            .filter_map(read_transport)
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
            transports = {
                { "zeppelin", "Grom'gol - Orgrimmar", 0, -12464.0, 231.6, 1, 1360.9, -4631.3 },
                { "boat", "Theramore", 1, 1.0, 2.0, 1, 3.0, 4.0, faction = 1 },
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
        assert_eq!(data.transports.len(), 2);
        assert_eq!(data.transports[0].kind, "zeppelin");
        assert_eq!(data.transports[0].to, (1, 1360.9, -4631.3));
        assert_eq!(data.transports[0].faction, None);
        assert_eq!(data.transports[1].faction, Some(1));
        let key = (
            "Thorium Point, Searing Gorge".to_owned(),
            "Kargath, Badlands".to_owned(),
        );
        assert_eq!(data.flight_times.get(&key), Some(&70.0));
        Ok(())
    }
}
