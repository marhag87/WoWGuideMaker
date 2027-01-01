//! Where characters start with each faction, from the game client's own table (QuestieDB's
//! `support/Forever/StartingReputation/`, since 1.1.20). The simulator takes a faction it
//! doesn't follow (`data/forever/reputations.ron`) as Neutral, so a quest asking Neutral of one
//! that starts out Hostile (Barkskin Burrow's in Mount Hyjal) would be planned but can't be
//! taken: the import names those, to be followed.

use std::collections::BTreeMap;

use model::Dataset;
use model::Race;
use model::StandingNeed;

use crate::convert::races;
use crate::lua_literal;
use crate::lua_literal::LuaError;
use crate::questie::lua;

/// Who starts where: the first of a faction's whose races include the character's counts.
/// Classes are left out: only Classic's Cenarion Circle tells them apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// QuestieDB's race mask; 0 is everyone.
    pub races: u64,
    /// In the game's reputation points: 0 is the bottom of Neutral.
    pub standing: i32,
}

/// Each faction's, by its id. A faction that isn't listed starts at 0, Neutral.
pub type StartingStandings = BTreeMap<u32, Vec<Start>>;

/// Reads `StartingReputation.byFaction = { [faction] = { {raceMask, classMask, points}, ... } }`.
pub fn starting_standings(source: &str) -> Result<StartingStandings, LuaError> {
    let mut factions = BTreeMap::new();
    for assignment in lua_literal::assignments(source)? {
        if assignment.target != "StartingReputation.byFaction" || !assignment.keys.is_empty() {
            continue;
        }
        for (faction, entries) in lua::pairs(&assignment.value) {
            let Some(faction) = lua::int(&faction).and_then(|id| u32::try_from(id).ok()) else {
                continue;
            };
            let starts = lua::pairs(entries)
                .into_iter()
                .filter_map(|(_, entry)| {
                    Some(Start {
                        races: u64::try_from(lua::int(lua::get(entry, 1)?)?).ok()?,
                        standing: i32::try_from(lua::int(lua::get(entry, 3)?)?).ok()?,
                    })
                })
                .collect();
            factions.insert(faction, starts);
        }
    }
    Ok(factions)
}

/// Where a character of this race starts with the faction.
pub fn start_of(starts: &StartingStandings, faction: u32, race: Race) -> i32 {
    starts
        .get(&faction)
        .into_iter()
        .flatten()
        .find(|start| {
            races(start.races).is_some_and(|races| races.is_empty() || races.contains(&race))
        })
        .map_or(0, |start| start.standing)
}

/// The factions followed whose start isn't the client's: "Timbermaw Hold (-3500, the client's
/// -3000)".
pub fn followed_elsewhere(dataset: &Dataset, starts: &StartingStandings) -> Vec<String> {
    dataset
        .reputations
        .iter()
        .filter_map(|reputation| {
            let client = start_of(starts, reputation.faction.0, Race::Human);
            (client != reputation.start.value).then(|| {
                format!(
                    "{} ({}, the client's {client})",
                    reputation.name, reputation.start.value
                )
            })
        })
        .collect()
}

/// The quests whose standing is judged wrong for some of those who may take them, as their
/// faction isn't followed and doesn't start out Neutral: "Herbs of the Hollow (93828, faction
/// 2747)".
pub fn judged_wrong(dataset: &Dataset, starts: &StartingStandings) -> Vec<String> {
    let followed = |need: &StandingNeed| {
        dataset
            .reputations
            .iter()
            .any(|reputation| reputation.faction == need.faction)
    };
    dataset
        .quests
        .values()
        .filter_map(|quest| {
            let asked = &quest.requirements;
            let who = if asked.races.is_empty() {
                &Race::ALL[..]
            } else {
                &asked.races[..]
            };
            let wrong = |need: &StandingNeed, allows: &dyn Fn(i32) -> bool| {
                !followed(need)
                    && who
                        .iter()
                        .any(|race| allows(start_of(starts, need.faction.0, *race)) != allows(0))
            };
            let need = [asked.min_standing, asked.reach_standing]
                .into_iter()
                .flatten()
                .find(|need| wrong(need, &|standing| standing >= need.value))
                .or(asked
                    .max_standing
                    .filter(|need| wrong(need, &|standing| standing <= need.value)))?;
            Some(format!(
                "{} ({}, faction {})",
                quest.name, quest.id.0, need.faction.0
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use model::FactionId;
    use model::QuestId;
    use model::Reputation;
    use model::Source;
    use model::Sourced;
    use testresult::TestResult;

    use super::*;

    const LUA: &str = r#"
        local StartingReputation = QuestieLoader:ImportModule("StartingReputation")
        StartingReputation.byFaction = {
            [47] = { -- Ironforge
                {73, 0, 3100},             -- Human, Night Elf, Gnome: Friendly
                {8589934770, 0, -42000},   -- Horde: Hated
                {4, 0, 4000},              -- Dwarf: Friendly
                {4294967296, 0, 2000},     -- High Order Skyborne: Neutral
            },
            [576] = { -- Timbermaw Hold
                {0, 0, -3500},             -- Everyone: Hostile
            },
            [2747] = { -- Barkskin Burrow
                {0, 0, -3400},             -- Everyone: Hostile
            },
        }
    "#;

    #[test]
    fn a_race_starts_where_the_client_says() -> TestResult {
        let starts = starting_standings(LUA)?;
        assert_eq!(starts.len(), 3);
        assert_eq!(start_of(&starts, 47, Race::Dwarf), 4000);
        assert_eq!(start_of(&starts, 47, Race::Gnome), 3100);
        assert_eq!(start_of(&starts, 47, Race::Orc), -42_000);
        assert_eq!(start_of(&starts, 47, Race::SkyborneAlliance), 2000);
        assert_eq!(start_of(&starts, 2747, Race::Troll), -3400);
        // Not listed: Neutral.
        assert_eq!(start_of(&starts, 92, Race::Orc), 0);
        Ok(())
    }

    #[test]
    fn a_quest_asking_neutral_of_a_hostile_faction_is_named_until_it_is_followed() -> TestResult {
        let starts = starting_standings(LUA)?;
        let mut data = model::fixture::thornvale();
        assert_eq!(judged_wrong(&data, &starts), Vec::<String>::new());
        let id = *data.quests.keys().next().ok_or("a quest")?;
        let quest = data.quests.get_mut(&id).ok_or("the quest")?;
        let need = |faction, value| {
            Some(StandingNeed {
                faction: FactionId(faction),
                value,
            })
        };
        // Friendly with Ironforge: a Dwarf is from the start, and Neutral isn't.
        quest.requirements.races = vec![Race::Dwarf];
        quest.requirements.min_standing = need(47, 3000);
        assert_eq!(judged_wrong(&data, &starts).len(), 1);
        let quest = data.quests.get_mut(&id).ok_or("the quest")?;
        quest.requirements.min_standing = need(2747, 0);
        let QuestId(number) = id;
        let wrong = judged_wrong(&data, &starts);
        assert_eq!(wrong.len(), 1);
        assert!(
            wrong[0].ends_with(&format!("({number}, faction 2747)")),
            "{wrong:?}"
        );
        // Followed: the simulator knows better.
        data.reputations.push(Reputation {
            faction: FactionId(2747),
            name: "Barkskin Burrow".to_owned(),
            start: Sourced::new(-3000, Source::Manual),
            kill: Sourced::new(0, Source::Manual),
            killed: Vec::new(),
            note: String::new(),
        });
        assert_eq!(judged_wrong(&data, &starts), Vec::<String>::new());
        // The sample world's own faction isn't in the client's table.
        let elsewhere = followed_elsewhere(&data, &starts);
        assert!(
            elsewhere.contains(&"Barkskin Burrow (-3000, the client's -3400)".to_owned()),
            "{elsewhere:?}"
        );
        Ok(())
    }
}
