//! A simulator [`State`] from a character [`Snapshot`], for re-planning from where the player
//! really is.

use std::collections::BTreeSet;

use model::Objective;
use model::Quest;
use model::QuestId;
use model::Snapshot;
use model::SnapshotObjective;
use travel::FlightAccess;

use crate::simulator::ActiveQuest;
use crate::simulator::Settings;
use crate::simulator::Simulator;
use crate::simulator::State;
use crate::xp;

/// The state, and what didn't map cleanly.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub state: State,
    /// Things to tell the player: unknown quests, a hearthstone without a position, ...
    pub notes: Vec<String>,
    /// Objectives whose real count (from the game) differs from the dataset's.
    pub counts: Vec<CountDifference>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CountDifference {
    pub quest: QuestId,
    /// Index in the dataset's objectives.
    pub objective: usize,
    pub dataset: u16,
    pub game: u32,
}

/// Settings for re-planning: the plan's, with what the snapshot knows better (race, class,
/// position, level, rested XP, known flight points).
pub fn settings_from(snapshot: &Snapshot, plan: &Settings) -> Settings {
    Settings {
        race: snapshot.race.unwrap_or(plan.race),
        class: snapshot.class.unwrap_or(plan.class),
        start: snapshot.position.unwrap_or(plan.start),
        start_level: snapshot.level.max(1),
        rested: snapshot.rested,
        flights: if snapshot.flights.is_empty() {
            plan.flights.clone()
        } else {
            FlightAccess::Known(snapshot.flights.clone())
        },
        ..plan.clone()
    }
}

impl Simulator<'_> {
    /// The state a snapshot describes. Time starts at 0, now.
    pub fn restore(&self, snapshot: &Snapshot) -> Restored {
        let data = self.world().data;
        let mut notes = Vec::new();
        let mut counts = Vec::new();
        if let Some(needed) = xp::to_next_level(snapshot.level)
            && snapshot.xp_max > 0
            && needed != snapshot.xp_max
        {
            notes.push(format!(
                "level {} needs {} XP in game, {} in the XP table",
                snapshot.level, snapshot.xp_max, needed
            ));
        }
        let mut log = Vec::new();
        for quest in &snapshot.log {
            let Some(known) = data.quest(quest.id) else {
                notes.push(format!(
                    "quest {} ({}) in the log isn't in the dataset; ignored",
                    quest.id.0, quest.title
                ));
                continue;
            };
            let progress = progress(self, known, quest, &mut counts);
            // Time runs from 0 now: a timed quest started `limit − left` seconds ago.
            let accepted_at = match (known.time_limit, quest.time_left) {
                (Some(limit), Some(left)) => left.min(limit.value) - limit.value,
                (Some(_), None) => {
                    notes.push(format!(
                        "{} is timed, but the snapshot has no timer: assuming all its time is left",
                        quest.title
                    ));
                    0.0
                }
                (None, _) => 0.0,
            };
            log.push(ActiveQuest {
                id: quest.id,
                progress,
                accepted_at,
            });
        }
        let bind = snapshot.bind_position;
        if bind.is_none() && snapshot.bind.is_some() {
            notes.push(format!(
                "hearthstone set to {} before the addon saw it: set it again to record where",
                snapshot.bind.as_deref().unwrap_or_default()
            ));
        }
        if snapshot.xp_max == 0 && snapshot.completed.is_empty() {
            notes.push(
                "the snapshot looks empty (no XP to level, no completed quests): taken at \
                 logout? /reload in game to take a new one"
                    .to_owned(),
            );
        }
        if snapshot.race.is_none() {
            notes
                .push("the game's race isn't known here; planning with the plan's race".to_owned());
        }
        if snapshot.position.is_none() {
            notes.push("no position in the snapshot; using the plan's start".to_owned());
        }
        let mut state = self.start();
        state.level = snapshot.level.max(1);
        state.xp = snapshot.xp;
        state.rested = snapshot.rested;
        state.bind = bind;
        state.hearth_ready_at = snapshot.hearth_cooldown;
        state.log = log;
        state.completed = snapshot.completed.clone();
        // Class spells: assume trained up to the current level.
        state.trained_level = state.level;
        state.professions = snapshot.professions.keys().copied().collect();
        state.skills = snapshot.professions.clone();
        Restored {
            state,
            notes,
            counts,
        }
    }
}

/// Progress per dataset objective, matched to the game's objectives by the target's name in
/// their text, else by position. Only objectives of a fitting kind match (a kill to a
/// "monster" objective, an item to an "item" one), and the closest name wins: "Murloc" takes
/// "Murloc slain", not "Murloc Streamrunner slain". When the counts differ, what is left
/// follows the game.
fn progress(
    simulator: &Simulator<'_>,
    quest: &Quest,
    snapshot: &model::SnapshotQuest,
    counts: &mut Vec<CountDifference>,
) -> Vec<f32> {
    let mut used = BTreeSet::new();
    let mut progress = Vec::with_capacity(quest.objectives.len());
    for (index, objective) in quest.objectives.iter().enumerate() {
        let count = objective.count();
        if snapshot.complete {
            progress.push(f32::from(count));
            continue;
        }
        let names = target_names(simulator, objective);
        let matched = snapshot
            .objectives
            .iter()
            .enumerate()
            .filter(|(game, found)| !used.contains(game) && kind_fits(objective, &found.kind))
            .filter_map(|(game, found)| {
                let score = names
                    .iter()
                    .map(|name| closeness(&found.text, name))
                    .max()?;
                (score > 0).then_some((score, game, found))
            })
            // Highest score; the first in the game's order on a tie.
            .min_by_key(|(score, game, _)| (std::cmp::Reverse(*score), *game))
            .map(|(_, game, found)| (game, found))
            .or_else(|| {
                (snapshot.objectives.len() == quest.objectives.len() && !used.contains(&index))
                    .then(|| (index, &snapshot.objectives[index]))
                    .filter(|(_, found)| kind_fits(objective, &found.kind))
            });
        let Some((game, found)) = matched else {
            progress.push(0.0);
            continue;
        };
        used.insert(game);
        if let Some(required) = found.required
            && required != u32::from(count)
        {
            counts.push(CountDifference {
                quest: quest.id,
                objective: index,
                dataset: count,
                game: required,
            });
        }
        progress.push(done(found, count));
    }
    progress
}

/// Whether a game objective of this kind ("monster", "item", "object", ...) can be this
/// dataset objective. Kinds the game reports for anything ("event", "log", none) fit all.
fn kind_fits(objective: &Objective, kind: &str) -> bool {
    match kind {
        "monster" => matches!(
            objective,
            Objective::Kill { .. }
                | Objective::KillAny { .. }
                | Objective::Talk { .. }
                | Objective::UseOn { .. }
        ),
        "item" => matches!(objective, Objective::Collect { .. }),
        "object" => matches!(
            objective,
            Objective::Interact { .. } | Objective::Collect { .. }
        ),
        _ => true,
    }
}

/// Progress in dataset units: what is left follows the game's count.
fn done(found: &SnapshotObjective, count: u16) -> f32 {
    let count = f32::from(count);
    if found.finished {
        return count;
    }
    match (found.fulfilled, found.required) {
        (Some(fulfilled), Some(required)) => {
            let left = required.saturating_sub(fulfilled) as f32;
            (count - left).max(0.0)
        }
        (Some(fulfilled), None) => (fulfilled as f32).min(count),
        _ => 0.0,
    }
}

fn target_names(simulator: &Simulator<'_>, objective: &Objective) -> Vec<String> {
    let data = simulator.world().data;
    let npc = |id| data.npc(id).map(|npc| npc.name.clone());
    match objective {
        Objective::Kill { npc: id, .. }
        | Objective::Talk { npc: id }
        | Objective::UseOn { npc: id, .. } => npc(*id).into_iter().collect(),
        Objective::KillAny { npcs, .. } => npcs.iter().filter_map(|id| npc(*id)).collect(),
        Objective::Collect { item, .. } => data
            .item(*item)
            .map(|item| item.name.clone())
            .into_iter()
            .collect(),
        Objective::Interact { object, .. } => data
            .object(*object)
            .map(|object| object.name.clone())
            .into_iter()
            .collect(),
        Objective::Explore { .. } | Objective::Skill { .. } | Objective::Cast { .. } => Vec::new(),
    }
}

/// How closely objective text names the target: 3 when its label ("Wolf Pelt" in "Wolf
/// Pelt: 1/3", "Kobold Vermin" in "Kobold Vermin slain: 3/10") is the name, 2 when it is a
/// plural of it ("Wolves" for "Wolf"), 1 when the text contains the name or a plural
/// somewhere, 0 when it doesn't name it.
fn closeness(text: &str, name: &str) -> u8 {
    let text = text.to_lowercase();
    let name = name.to_lowercase();
    if name.is_empty() {
        return 0;
    }
    let label = text
        .rsplit_once(':')
        .map_or(text.as_str(), |(label, _)| label);
    let label = label.trim();
    let label = label.strip_suffix(" slain").unwrap_or(label).trim();
    let plurals = plurals(&name);
    if label == name {
        3
    } else if plurals.iter().any(|plural| label == plural) {
        2
    } else if contains_word(&text, &name)
        || plurals.iter().any(|plural| contains_word(&text, plural))
    {
        1
    } else {
        0
    }
}

/// English plurals of a name, as quest text writes them: Wolf → Wolves, Harpy → Harpies,
/// Frenzied Pterrordax → Frenzied Pterrordaxes, Defias Footpad → Defias Footpads.
fn plurals(name: &str) -> Vec<String> {
    let mut out = vec![format!("{name}s"), format!("{name}es")];
    if let Some(stem) = name.strip_suffix('f') {
        out.push(format!("{stem}ves"));
    }
    if let Some(stem) = name.strip_suffix("fe") {
        out.push(format!("{stem}ves"));
    }
    if let Some(stem) = name.strip_suffix('y') {
        out.push(format!("{stem}ies"));
    }
    if let Some(stem) = name.strip_suffix("man") {
        out.push(format!("{stem}men"));
    }
    out
}

/// Whether `text` contains `word` as whole words: "Murloc" is in "Murloc slain" but not in
/// "Murlocs" or "Gnoll Murlocker".
fn contains_word(text: &str, word: &str) -> bool {
    let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    text.match_indices(word).any(|(start, found)| {
        boundary(text[..start].chars().next_back())
            && boundary(text[start + found.len()..].chars().next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_name_wins() {
        assert_eq!(closeness("Murloc slain: 3/8", "Murloc"), 3);
        // Named, but only as part of a longer name: an exact label beats it.
        assert_eq!(closeness("Murloc Streamrunner slain: 1/8", "Murloc"), 1);
        assert_eq!(
            closeness("Murloc Streamrunner slain: 1/8", "Murloc Streamrunner"),
            3
        );
        assert_eq!(
            closeness("Gnoll Murlocker: 1/8", "Murloc"),
            0,
            "not a whole word"
        );
        assert_eq!(closeness("Wolf Pelt: 1/3", "Wolf Pelt"), 3);
        // A wolf is named in "Wolf Pelt", but the pelt is a closer match; the kind check
        // ("item" against a kill) keeps them apart anyway.
        assert!(closeness("Wolf Pelt: 1/3", "Wolf") < closeness("Wolf Pelt: 1/3", "Wolf Pelt"));
        assert_eq!(closeness("Wolves slain: 2/5", "Wolf"), 2);
        assert_eq!(closeness("Harpies slain: 0/6", "Harpy"), 2);
        assert_eq!(
            closeness("Kill the Kobold Vermin: 3/10", "Kobold Vermin"),
            1
        );
        assert_eq!(closeness("Murlocs: 1/3", "Murloc"), 2);
    }

    #[test]
    fn kinds_must_fit() {
        let kill = Objective::Kill {
            npc: model::NpcId(1),
            count: model::Sourced::new(5, model::Source::Fixture),
        };
        let collect = Objective::Collect {
            item: model::ItemId(1),
            count: model::Sourced::new(5, model::Source::Fixture),
            materials_for: None,
        };
        assert!(kind_fits(&kill, "monster"));
        assert!(!kind_fits(&kill, "item"));
        assert!(kind_fits(&collect, "item"));
        assert!(!kind_fits(&collect, "monster"));
        assert!(kind_fits(&collect, "event"), "unclear kinds fit anything");
    }
}
