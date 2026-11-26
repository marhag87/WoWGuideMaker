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
            log.push(ActiveQuest {
                id: quest.id,
                progress,
                accepted_at: 0.0,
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
/// their text, else by position. When the counts differ, what is left follows the game.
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
            .find(|(game, found)| {
                !used.contains(game) && names.iter().any(|name| mentions(&found.text, name))
            })
            .or_else(|| {
                (snapshot.objectives.len() == quest.objectives.len() && !used.contains(&index))
                    .then(|| (index, &snapshot.objectives[index]))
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
        Objective::Explore { .. } | Objective::Skill { .. } => Vec::new(),
    }
}

/// Whether objective text names the target, allowing plurals ("Wolves" for "Wolf").
fn mentions(text: &str, name: &str) -> bool {
    let text = text.to_lowercase();
    let name = name.to_lowercase();
    if text.contains(&name) {
        return true;
    }
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    (1..=3.min(chars.len().saturating_sub(4))).any(|drop| {
        let prefix = &name[..chars[chars.len() - drop].0];
        text.contains(prefix)
    })
}
