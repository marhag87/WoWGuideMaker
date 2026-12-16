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
/// the planner's thresholds): the share of its own grinding rate it saves, times its share of
/// the group's goal ([`balance`]). Two characters level with each other share it evenly, so a
/// quest only one of them takes is worth half as much as one they both do; one ahead counts for
/// less, and nothing once it is at the target. Alone and below the target: exactly 1.
pub(crate) fn xp_weights(simulator: &Simulator<'_>, state: &State, target: u8) -> Vec<f32> {
    let reference = simulator.grind_rate(lowest_level(state));
    let shares = balance(state, target);
    state
        .members
        .iter()
        .zip(shares)
        .map(|(character, share)| reference / simulator.grind_rate(character.level) * share)
        .collect()
}

/// How far ahead of whoever has the most XP still to go a character's own XP still counts, in
/// levels at the group's level ([`balance`]). Measured 2026-12-05 against even shares over
/// eleven pairs of two races (1-10 and 1-12 from a start, the Druid and Rogue's 6-12 and their
/// 1-12 starting apart), each over straight lines and the terrain: half a level saved 21
/// minutes in all and slowed one plan by 5; a quarter saved 17 and slowed one by 2. On the
/// first six, a whole level saved 13 and a tenth 32, but a tenth slowed four by up to 10
/// minutes: a small window flips the shares with every quest only one takes, and the greedy
/// choices with them. Pairs of one race barely differ.
const BALANCE_LEVELS: f32 = 0.5;

/// Each character's share of what XP is worth, summing to 1 (0 each when everyone is at the
/// target). The group is done when the character with the most XP still to go reaches the
/// target, and most of the work is shared, so XP only someone ahead gets mostly comes back as
/// XP past the target: the shares go by the XP each still needs, counted within
/// [`BALANCE_LEVELS`] of the most. Before 2026-12-05 they were even however far apart: a
/// Tauren Druid and an Orc Rogue from 6 took the druid's own Tauren quests in Mulgore while it
/// was ahead; it reached 12 at 4:36 and the rogue levelled alone until 5:32 (over the terrain).
/// Now they reach 12 together, at 5:08.
pub(crate) fn balance(state: &State, target: u8) -> Vec<f32> {
    let goal = sim::xp::total_to_reach(target);
    let needs: Vec<f32> = state
        .members
        .iter()
        .map(|character| {
            let reached = sim::xp::total_to_reach(character.level) + u64::from(character.xp);
            goal.saturating_sub(reached) as f32
        })
        .collect();
    let most = needs.iter().copied().fold(0.0, f32::max);
    if most <= 0.0 {
        return vec![0.0; needs.len()];
    }
    let level = sim::xp::to_next_level(lowest_level(state)).map_or(1.0, |xp| xp as f32);
    let window = (level * BALANCE_LEVELS).max(1.0);
    let counted: Vec<f32> = needs
        .iter()
        .map(|need| (need - (most - window)).max(0.0).min(*need))
        .collect();
    let sum: f32 = counted.iter().sum();
    counted.iter().map(|count| count / sum).collect()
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

/// Whether the class trainer `npc` teaches someone new ranks, leaving out the characters in
/// `skip`: not a starting area's trainer once its levels are learned.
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
            && simulator.ranks_taught(state, npc, index) > 0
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

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Position;
    use model::Race;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    fn member(class: Class) -> Member {
        Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 5,
            rested: 0,
        }
    }

    #[test]
    fn xp_counts_for_whoever_has_the_most_to_go() {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let at = Position::new(MapId(0), 400.0, 400.0);
        let settings = Settings {
            members: Members::new(vec![member(Class::Warrior), member(Class::Mage)])
                .expect("one faction"),
            start: at,
            dungeon_runs: Default::default(),
        };
        let simulator = Simulator::new(&world, settings, TimeModel::default());
        let mut state = simulator.start();
        let near = |shares: Vec<f32>, expected: [f32; 2]| {
            assert!(
                shares
                    .iter()
                    .zip(expected)
                    .all(|(share, expected)| (share - expected).abs() < 1e-4),
                "{shares:?}, not {expected:?}"
            );
        };
        // Level with each other: even.
        near(balance(&state, 7), [0.5, 0.5]);
        // The warrior half the window ahead: the mage's XP counts twice as much.
        let window = sim::xp::to_next_level(5).map_or(0.0, |xp| xp as f32) * BALANCE_LEVELS;
        state.members[0].xp = (window / 2.0) as u32;
        near(balance(&state, 7), [1.0 / 3.0, 2.0 / 3.0]);
        // Past the window: only the mage's counts, as it does once the warrior is at the target.
        state.members[0].xp = window as u32 + 1;
        near(balance(&state, 7), [0.0, 1.0]);
        state.members[0].level = 7;
        state.members[0].xp = 0;
        near(balance(&state, 7), [0.0, 1.0]);
        state.members[1].level = 7;
        near(balance(&state, 7), [0.0, 0.0]);
        // Alone: all of it, and so a whole XP of grinding for each XP.
        let alone = Simulator::new(
            &world,
            Settings::solo(member(Class::Warrior), at),
            TimeModel::default(),
        );
        assert_eq!(xp_weights(&alone, &alone.start(), 7), vec![1.0]);
    }
}
