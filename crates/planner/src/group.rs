//! What a group of characters means for planning (see `docs/groups.md`): the group's level,
//! what each character's XP is worth, whose quests these are, and who has training due. Solo is
//! a group of one, for whom each of these is what it always was: the character's level, its
//! XP, its quests and its training.

use model::NpcId;
use model::QuestId;
use sim::MemberState;
use sim::Simulator;
use sim::State;
use sim::StepReport;

use crate::PlanOptions;

/// The group's level: its lowest character's. The target, the segments and the level window's
/// stretch go by it: the group is done when everyone is.
pub(crate) fn lowest_level(state: &State) -> u8 {
    state
        .members
        .iter()
        .map(|character| character.level)
        .min()
        .unwrap_or(1)
}

/// The group's highest level.
pub(crate) fn highest_level(state: &State) -> u8 {
    state
        .members
        .iter()
        .map(|character| character.level)
        .max()
        .unwrap_or(1)
}

/// The characters a quest is for: those who have it in their log or can accept it now.
pub(crate) fn takers(simulator: &Simulator<'_>, state: &State, id: QuestId) -> Vec<usize> {
    (0..state.members.len())
        .filter(|&index| state.members[index].has(id) || simulator.can_accept_for(state, index, id))
        .collect()
}

/// The level a quest is judged at: the highest of the characters it is for (the others come
/// along and help), or the group's level when it is for nobody.
pub(crate) fn quest_level(simulator: &Simulator<'_>, state: &State, id: QuestId) -> u8 {
    takers(simulator, state, id)
        .into_iter()
        .map(|index| state.members[index].level)
        .max()
        .unwrap_or_else(|| lowest_level(state))
}

/// What one XP of each character is worth, in XP of grinding at the group's level (the unit of
/// the planner's thresholds): the share of its own grinding rate it saves, nothing once it is
/// at the target, split between the characters still levelling. A quest only one of two takes
/// is worth half as much as one they both do. Alone and below the target: exactly 1.
pub(crate) fn xp_weights(simulator: &Simulator<'_>, state: &State, target: u8) -> Vec<f32> {
    let reference = simulator.grind_rate(lowest_level(state));
    let levelling = state
        .members
        .iter()
        .filter(|character| character.level < target)
        .count()
        .max(1) as f32;
    state
        .members
        .iter()
        .map(|character| {
            if character.level >= target {
                0.0
            } else {
                reference / simulator.grind_rate(character.level) / levelling
            }
        })
        .collect()
}

/// A step's XP as the planner weighs it ([`xp_weights`]), without kills on the way (work for
/// other quests).
pub(crate) fn xp_value(report: &StepReport, weights: &[f32]) -> f32 {
    if report.members.is_empty() {
        return report.xp_gained.saturating_sub(report.en_route_xp) as f32;
    }
    report
        .members
        .iter()
        .zip(weights)
        .map(|(member, weight)| member.xp_gained.saturating_sub(member.en_route_xp) as f32 * weight)
        .sum()
}

/// Class spell ranks a character has reached since it last trained (the time model's rank
/// schedule), when the plan trains at all.
pub(crate) fn ranks_due(
    simulator: &Simulator<'_>,
    options: &PlanOptions,
    character: &MemberState,
) -> u8 {
    if options.train {
        simulator.ranks_due(character)
    } else {
        0
    }
}

/// Whether someone in the group has new ranks to train.
pub(crate) fn training_due(
    simulator: &Simulator<'_>,
    options: &PlanOptions,
    state: &State,
) -> bool {
    state
        .members
        .iter()
        .any(|character| ranks_due(simulator, options, character) > 0)
}

/// Whether the class trainer `npc` trains someone with new ranks due, leaving out the
/// characters in `skip`.
pub(crate) fn trains_someone_due(
    simulator: &Simulator<'_>,
    options: &PlanOptions,
    state: &State,
    npc: NpcId,
    skip: &[bool],
) -> bool {
    state.members.iter().enumerate().any(|(index, character)| {
        !skip.get(index).copied().unwrap_or(false)
            && ranks_due(simulator, options, character) > 0
            && simulator.trains(npc, index)
    })
}

/// The quests in anyone's log: the main's in its order, then the others' it doesn't have.
pub(crate) fn logged(state: &State) -> Vec<QuestId> {
    let mut ids: Vec<QuestId> = Vec::new();
    for character in &state.members {
        for active in &character.log {
            if !ids.contains(&active.id) {
                ids.push(active.id);
            }
        }
    }
    ids
}
