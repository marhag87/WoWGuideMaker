//! Dungeons planned (`PlanOptions::dungeons`), in one of two ways (the player: "I want a "NOW"
//! mode that is just the guide for the dungeon and one mode that picks them up and does the
//! instance along the way at a level appropriate time"):
//!
//! - **Along the way:** before the run's level, the dungeon's quests and the chains to them are
//!   taken when the route passes them ([`Block::gather`]), and carried. Once the group reaches
//!   the level, the block takes over: what is still missing first, then the item a boss is
//!   summoned with when a quest needs the boss and nobody has it (Gahz'rilla's mallet), then
//!   the run, then every hand-in, nothing else in between.
//! - **Now:** the guide is the block alone: it starts where the group is and ends when the
//!   dungeon is done. Several now (the player chose "Gather all, run back to back"): every
//!   quest and chain for all of them first, then the runs one after another, then the
//!   hand-ins (`Planner::next_together`).
//!
//! See `docs/planner.md` (dungeons).
//!
//! What comes next is worked out from the state each time, so a plan in segments, or re-planned
//! from a snapshot halfway, carries on where the last left off.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::DungeonId;
use model::ItemId;
use model::ItemSource;
use model::Objective;
use model::QuestId;
use serde::Deserialize;
use serde::Serialize;
use sim::Simulator;
use sim::State;
use sim::Step;
use sim::StepReport;
use sim::World;

/// A dungeon to run and every quest for it: along the way, its quests and chains are taken
/// when passed; from `level` on, what is still missing comes first, then the run, then the
/// hand-ins and the quests that follow on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DungeonPlan {
    pub dungeon: DungeonId,
    /// The run, from when the lowest in the group reaches this level. When unset, the level of
    /// the dungeon's own quests (see [`run_level`]): Wailing Caverns for the Horde at 18.
    /// Already above it: right away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// "Now": a guide for this dungeon alone, from where the group is, whatever its level:
    /// the chains, the quests, the run and the hand-ins, and no other quest. The guide ends
    /// there, whatever the target level. Dungeons not alone are left out then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
}

/// Whether the plan is for dungeons alone ("now").
pub(crate) fn alone(plans: &[DungeonPlan]) -> bool {
    plans.iter().any(|plan| plan.alone)
}

/// A planned dungeon and its quests.
#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub dungeon: DungeonId,
    pub level: u8,
    /// The dungeon's quests and the ones that follow straight on from them (In Nightmares,
    /// after The Glowing Shard), that someone in the group can take, unskipped.
    pub quests: BTreeSet<QuestId>,
    /// Those with objectives done on the run: in the log for it.
    pub inside: BTreeSet<QuestId>,
    /// Those started by an item dropped inside: taken on the run.
    pub starts: BTreeSet<QuestId>,
    /// The state planned from shows the run done already ([`run_shown`]).
    pub ran_before: bool,
}

/// What a block wants next.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Next {
    /// Take, do and hand in these quests, and nothing else. The ones `for_the_run` are carried
    /// to the run, not worked before it.
    Quests {
        quests: BTreeSet<QuestId>,
        for_the_run: BTreeSet<QuestId>,
    },
    /// Get the item a boss of the run is summoned with ([`sim::Step::Fetch`]).
    Fetch(ItemId),
    Run(DungeonId),
}

/// The blocks for the planned dungeons (raids and dungeons without a run left out), lowest
/// level first, from `state`.
pub(crate) fn blocks(
    simulator: &Simulator<'_>,
    plans: &[DungeonPlan],
    skip: &BTreeSet<QuestId>,
    state: &State,
) -> Vec<Block> {
    let world = simulator.world();
    let data = world.data;
    let members = &simulator.settings().members;
    let faction = members.faction();
    // For someone in the group: race and class, and a giver of their faction.
    let for_someone = |id: &QuestId| {
        data.quest(*id).is_some_and(|quest| {
            members
                .iter()
                .any(|member| quest.requirements.allows(member.race, member.class))
                && quest.starts.iter().all(|start| match start {
                    model::Endpoint::Npc(npc) => {
                        data.npc(*npc).is_some_and(|npc| npc.serves(faction))
                    }
                    _ => true,
                })
        })
    };
    let mut follow_ups: BTreeMap<QuestId, Vec<QuestId>> = BTreeMap::new();
    for quest in data.quests.values() {
        let before = &quest.prerequisites;
        for earlier in before.all_of.iter().chain(&before.any_of) {
            follow_ups.entry(*earlier).or_default().push(quest.id);
        }
    }
    let alone = alone(plans);
    let planned: Vec<&model::Dungeon> = plans
        .iter()
        .filter(|plan| plan.alone || !alone)
        .filter_map(|plan| data.dungeon(plan.dungeon))
        .collect();
    // A quest with an objective left that only a dungeon not planned does can't be finished:
    // Into the Scarlet Monastery, now in the Cathedral alone, still needs the Armory's Herod.
    // Left out. Objectives done already (in the log) don't count.
    let out_of_reach = |id: &QuestId| {
        let Some(quest) = data.quest(*id) else {
            return false;
        };
        let logged = state
            .members
            .iter()
            .flat_map(|character| &character.log)
            .find(|active| active.id == *id);
        quest
            .objectives
            .iter()
            .enumerate()
            .filter(|(index, objective)| {
                logged.is_none_or(|active| {
                    active
                        .progress
                        .get(*index)
                        .is_none_or(|progress| *progress + 1e-3 < f32::from(objective.count()))
                })
            })
            .any(|(_, objective)| {
                !planned
                    .iter()
                    .any(|dungeon| world.done_inside(dungeon, objective))
                    && data
                        .dungeons
                        .values()
                        .any(|dungeon| world.done_inside(dungeon, objective))
            })
    };
    // Or whose chain has such a quest: Hearts of Zeal, after Razorfen Kraul's Going, Going,
    // Guano!, with Razorfen Kraul not planned. Of `any_of`, the first in reach someone here can
    // take.
    let done = |id: &QuestId| {
        state
            .members
            .iter()
            .any(|character| character.completed.contains(id))
    };
    let chain_out_of_reach = |id: &QuestId| {
        let mut seen = BTreeSet::new();
        let mut todo = vec![*id];
        while let Some(next) = todo.pop() {
            let Some(quest) = data.quest(next) else {
                continue;
            };
            let before = &quest.prerequisites;
            for earlier in &before.all_of {
                if done(earlier) || !seen.insert(*earlier) {
                    continue;
                }
                if out_of_reach(earlier) {
                    return true;
                }
                todo.push(*earlier);
            }
            if !before.any_of.is_empty() && !before.any_of.iter().any(done) {
                // Not the other faction's, which nobody here can take.
                match before
                    .any_of
                    .iter()
                    .find(|earlier| for_someone(earlier) && !out_of_reach(earlier))
                {
                    Some(earlier) => {
                        if seen.insert(*earlier) {
                            todo.push(*earlier);
                        }
                    }
                    None => return true,
                }
            }
        }
        false
    };
    let mut blocks: Vec<Block> = plans
        .iter()
        .filter(|plan| plan.alone || !alone)
        .filter_map(|plan| {
            let dungeon = data
                .dungeon(plan.dungeon)
                .filter(|dungeon| !dungeon.raid && dungeon.run.is_some())?;
            let mut quests: BTreeSet<QuestId> = dungeon.quests.iter().copied().collect();
            for id in &dungeon.quests {
                quests.extend(follow_ups.get(id).into_iter().flatten());
            }
            quests.retain(|id| {
                !skip.contains(id)
                    && for_someone(id)
                    && !out_of_reach(id)
                    && !chain_out_of_reach(id)
            });
            let inside = quests
                .iter()
                .filter(|id| {
                    data.quest(**id).is_some_and(|quest| {
                        quest
                            .objectives
                            .iter()
                            .any(|objective| world.done_inside(dungeon, objective))
                    })
                })
                .copied()
                .collect();
            let starts = world
                .dungeon_starts(dungeon.id)
                .iter()
                .filter(|id| quests.contains(id))
                .copied()
                .collect();
            let level = if plan.alone {
                0
            } else {
                plan.level
                    .or_else(|| run_level(data, dungeon, &quests, &starts))
                    .or_else(|| dungeon.levels.map(|levels| levels.min))
                    .unwrap_or(1)
            };
            let ran_before =
                ran(state, dungeon.id) || run_shown(world, dungeon, &quests, &starts, state);
            Some(Block {
                dungeon: dungeon.id,
                level,
                quests,
                inside,
                starts,
                ran_before,
            })
        })
        .collect();
    blocks.sort_by_key(|block| block.level);
    blocks
}

/// The quests a guide for dungeons alone may work: every block's ([`Block::quests`]) and
/// every quest on their chains, `all_of` and `any_of` alike. The log's others are set aside
/// ([`crate::plan_start`]).
pub(crate) fn related(
    simulator: &Simulator<'_>,
    plans: &[DungeonPlan],
    skip: &BTreeSet<QuestId>,
    state: &State,
) -> BTreeSet<QuestId> {
    let data = simulator.world().data;
    let mut related = BTreeSet::new();
    let mut todo: Vec<QuestId> = blocks(simulator, plans, skip, state)
        .into_iter()
        .flat_map(|block| block.quests)
        .collect();
    while let Some(id) = todo.pop() {
        if !related.insert(id) {
            continue;
        }
        if let Some(quest) = data.quest(id) {
            let before = &quest.prerequisites;
            todo.extend(before.all_of.iter().chain(&before.any_of).copied());
        }
    }
    related
}

/// The level to run a dungeon at along the way, when the plan sets none: the middle level of
/// its own quests the group can take (those started inside left out), so most are at the
/// group's level and none grey, within the lower half of the group finder's levels, and at
/// least the highest level any of them can be taken at. Wailing Caverns for the Horde, quests
/// of levels 16 to 22: 18. Scarlet Monastery's Armory for an Undead, Into the Scarlet
/// Monastery (42) alone: 40, half way up its 36 to 44. `None` without such quests.
fn run_level(
    data: &model::Dataset,
    dungeon: &model::Dungeon,
    quests: &BTreeSet<QuestId>,
    starts: &BTreeSet<QuestId>,
) -> Option<u8> {
    let own: Vec<&model::Quest> = dungeon
        .quests
        .iter()
        .filter(|id| quests.contains(id) && !starts.contains(id))
        .filter_map(|id| data.quest(*id))
        .collect();
    let mut levels: Vec<u8> = own.iter().map(|quest| quest.level).collect();
    levels.sort_unstable();
    let middle = *levels.get(levels.len().checked_sub(1)? / 2)?;
    let takeable = own.iter().map(|quest| quest.min_level).max().unwrap_or(1);
    // Within the lower half of the group finder's levels: later, its mobs give little.
    let (lowest, half) = dungeon.levels.map_or((1, u8::MAX), |levels| {
        (
            levels.min,
            levels.min + levels.max.saturating_sub(levels.min) / 2,
        )
    });
    Some(middle.clamp(lowest, half.max(lowest)).max(takeable))
}

/// What one block sees of the plan: the state, and the quests the planner gave up on.
pub(crate) struct View<'a, 's> {
    pub simulator: &'a Simulator<'s>,
    pub state: &'a State,
    pub skip: &'a BTreeSet<QuestId>,
    /// Quests left out: nothing could be done for them from where the block was.
    pub dropped: &'a BTreeSet<QuestId>,
    /// Whether the run itself failed (no way to the entrance): then only the hand-ins.
    pub no_run: bool,
    /// Summoning items that couldn't be got: the run goes without their bosses.
    pub no_fetch: &'a BTreeSet<ItemId>,
    /// Quests carried to another dungeon's run still to come: one spanning Scarlet
    /// Monastery's wings is handed in after the last of them.
    pub elsewhere: &'a BTreeSet<QuestId>,
}

impl View<'_, '_> {
    /// The characters a quest is for, by race and class.
    fn for_whom(&self, id: QuestId) -> Vec<usize> {
        let Some(quest) = self.simulator.world().data.quest(id) else {
            return Vec::new();
        };
        self.simulator
            .settings()
            .members
            .iter()
            .enumerate()
            .filter(|(_, member)| quest.requirements.allows(member.race, member.class))
            .map(|(index, _)| index)
            .collect()
    }

    /// Done by everyone it is for.
    fn done(&self, id: QuestId) -> bool {
        self.for_whom(id)
            .into_iter()
            .all(|index| self.state.members[index].completed.contains(&id))
    }

    /// Someone it is for has neither done it nor got it.
    fn missing(&self, id: QuestId) -> bool {
        self.for_whom(id).into_iter().any(|index| {
            let character = &self.state.members[index];
            !character.completed.contains(&id) && !character.has(id)
        })
    }

    fn logged(&self, id: QuestId) -> bool {
        self.state.members.iter().any(|character| character.has(id))
    }

    /// Someone in the group has the item.
    fn held(&self, item: ItemId) -> bool {
        self.state
            .members
            .iter()
            .any(|character| character.held.contains(&item))
    }

    /// The next step to a boss's summoning item ([`Step::Fetch`]): what it is made from, then
    /// the item itself. `None` when someone has it, or it can't be got.
    fn fetch(&self, summon: &model::Summon) -> Option<ItemId> {
        let failed = |item: ItemId| self.no_fetch.contains(&item);
        if self.held(summon.item) || failed(summon.item) || failed(summon.from) {
            None
        } else if self.held(summon.from) {
            Some(summon.item)
        } else {
            Some(summon.from)
        }
    }
}

impl Block {
    /// What comes next for this block, or `None` once it is done.
    pub(crate) fn next(&self, view: &View<'_, '_>) -> Option<Next> {
        // Before the run: every one of its quests in the log, its chain done first (those for
        // the run carried to it, the others done when near: Mad Magglish is in the outer cave).
        let gather = self.gather(view);
        if !gather.is_empty() {
            return Some(Next::Quests {
                quests: gather,
                for_the_run: self.inside.clone(),
            });
        }
        if let Some(next) = self.run_next(view) {
            return Some(next);
        }
        let after = self.after(view);
        (!after.is_empty()).then(|| Next::Quests {
            quests: after,
            for_the_run: BTreeSet::new(),
        })
    }

    /// The run, or the summoning item to get right before it, when it is due.
    pub(crate) fn run_next(&self, view: &View<'_, '_>) -> Option<Next> {
        if view.no_run {
            return None;
        }
        if let Some(item) = self.fetch_due(view) {
            return Some(Next::Fetch(item));
        }
        self.run_due(view).then_some(Next::Run(self.dungeon))
    }

    /// The run is still to come ([`Block::run_due`]), and there is a way there.
    pub(crate) fn pending(&self, view: &View<'_, '_>) -> bool {
        !view.no_run && self.run_due(view)
    }

    /// After the run: what's in the log to finish and hand in, and what follows on to take;
    /// not what another run still does.
    pub(crate) fn after(&self, view: &View<'_, '_>) -> BTreeSet<QuestId> {
        self.quests
            .iter()
            .copied()
            .filter(|&id| !view.dropped.contains(&id) && !view.elsewhere.contains(&id))
            .filter(|&id| {
                view.logged(id)
                    || (!self.inside.contains(&id)
                        && (0..view.state.members.len())
                            .any(|index| view.simulator.can_accept_for(view.state, index, id)))
            })
            .collect()
    }

    /// The quests still to take before the run: each of its quests someone is missing, and the
    /// chain before it. A quest whose chain goes through the run itself waits for it (In
    /// Nightmares). Along the way, these are taken when passed.
    pub(crate) fn gather(&self, view: &View<'_, '_>) -> BTreeSet<QuestId> {
        self.gather_before(view, &BTreeSet::new())
    }

    /// [`Block::gather`], but for chains through `waiting`, quests other runs still to come
    /// do: those wait for their run, like a chain through this one's own.
    pub(crate) fn gather_before(
        &self,
        view: &View<'_, '_>,
        waiting: &BTreeSet<QuestId>,
    ) -> BTreeSet<QuestId> {
        let mut gather = BTreeSet::new();
        for &id in &self.quests {
            if view.dropped.contains(&id)
                || self.starts.contains(&id)
                || view.done(id)
                || !view.missing(id)
            {
                continue;
            }
            let mut chain = BTreeSet::new();
            if self.chain(view, id, &mut chain, waiting) {
                gather.extend(chain);
                gather.insert(id);
            }
        }
        gather.retain(|id| !view.dropped.contains(id));
        gather
    }

    /// Whether a quest of this dungeon still to take has one of `waiting` in its chain: one
    /// another run still to come does. That run goes first, so the chain is done before
    /// this one's.
    pub(crate) fn waits_for(&self, view: &View<'_, '_>, waiting: &BTreeSet<QuestId>) -> bool {
        self.quests.iter().any(|&id| {
            if view.dropped.contains(&id)
                || self.starts.contains(&id)
                || view.done(id)
                || !view.missing(id)
            {
                return false;
            }
            let mut chain = BTreeSet::new();
            // Where it stops doesn't matter: what it went through does.
            let _ = self.chain(view, id, &mut chain, &BTreeSet::new());
            !chain.is_disjoint(waiting)
        })
    }

    /// Add the quests still to do before `id` can be taken to `chain`: every one of
    /// `all_of`, and of `any_of`, for those who need `id` and have done none of them, the
    /// first one of them can take. `false` when one of them is done or started on the run, or
    /// skipped, or is one of `waiting`.
    fn chain(
        &self,
        view: &View<'_, '_>,
        id: QuestId,
        chain: &mut BTreeSet<QuestId>,
        waiting: &BTreeSet<QuestId>,
    ) -> bool {
        let Some(quest) = view.simulator.world().data.quest(id) else {
            return false;
        };
        let before = &quest.prerequisites;
        let mut needed: Vec<QuestId> = before
            .all_of
            .iter()
            .copied()
            .filter(|&earlier| !view.done(earlier))
            .collect();
        // Each character's own: one who has done The Stone Circle doesn't make it done for the
        // other, and the Horde's The Sunken Temple, which nobody in an Alliance group can take,
        // opens it for nobody (a tester's group: "One has The Stone Circle and the other is not
        // told to do the chain").
        let short: Vec<usize> = view
            .for_whom(id)
            .into_iter()
            .filter(|&index| {
                let character = &view.state.members[index];
                !character.completed.contains(&id)
                    && !character.has(id)
                    && !before
                        .any_of
                        .iter()
                        .any(|earlier| character.completed.contains(earlier))
            })
            .collect();
        if !before.any_of.is_empty() && !short.is_empty() {
            match before.any_of.iter().find(|&&earlier| {
                !view.skip.contains(&earlier)
                    && view
                        .for_whom(earlier)
                        .iter()
                        .any(|index| short.contains(index))
            }) {
                Some(&earlier) => needed.push(earlier),
                None => return false,
            }
        }
        for earlier in needed {
            if self.inside.contains(&earlier)
                || self.starts.contains(&earlier)
                || view.skip.contains(&earlier)
                || waiting.contains(&earlier)
            {
                return false;
            }
            if chain.insert(earlier) && !self.chain(view, earlier, chain, waiting) {
                return false;
            }
        }
        true
    }

    /// The next step to a summoning item to get before the run ([`View::fetch`]): someone has
    /// one of its quests in the log with work still to do on a boss summoned with it
    /// ([`model::Summon`]), nobody has the item, and it can be got.
    fn fetch_due(&self, view: &View<'_, '_>) -> Option<ItemId> {
        let world = view.simulator.world();
        let dungeon = world.data.dungeon(self.dungeon)?;
        view.state
            .members
            .iter()
            .flat_map(|character| &character.log)
            .filter(|active| self.quests.contains(&active.id))
            .filter_map(|active| {
                let quest = world.data.quest(active.id)?;
                Some(quest.objectives.iter().zip(&active.progress))
            })
            .flatten()
            .filter(|(objective, progress)| **progress + 1e-3 < f32::from(objective.count()))
            .filter_map(|(objective, _)| world.summoned(dungeon, objective))
            .find_map(|summon| view.fetch(summon))
    }

    /// The next steps to the summoning items the run will want: for its quests in the log with
    /// that work still to do, and for those still to take.
    pub(crate) fn summons_ahead(&self, view: &View<'_, '_>) -> BTreeSet<ItemId> {
        let world = view.simulator.world();
        let Some(dungeon) = world.data.dungeon(self.dungeon) else {
            return BTreeSet::new();
        };
        if !self.pending(view) {
            return BTreeSet::new();
        }
        let gather = self.gather(view);
        self.fetch_due(view)
            .into_iter()
            .chain(
                gather
                    .iter()
                    .filter(|id| self.quests.contains(id))
                    .filter_map(|id| world.data.quest(*id))
                    .flat_map(|quest| &quest.objectives)
                    .filter_map(|objective| world.summoned(dungeon, objective))
                    .filter_map(|summon| view.fetch(summon)),
            )
            .collect()
    }

    /// The run is still to come: a dungeon planned is run, quests for it or not (the player:
    /// "If a dungeon is ticked, it means the user wants to run it. It should be run even
    /// without quests"), once: not when everyone has run it on this route, or the state planned
    /// from shows it run (`ran_before`). And again while someone has one of its quests with an
    /// objective inside still to do, one a run can do: not on a boss summoned with an item
    /// nobody has.
    fn run_due(&self, view: &View<'_, '_>) -> bool {
        let world = view.simulator.world();
        let Some(dungeon) = world.data.dungeon(self.dungeon) else {
            return false;
        };
        let needed = view.state.members.iter().any(|character| {
            character.log.iter().any(|active| {
                self.quests.contains(&active.id)
                    && world.data.quest(active.id).is_some_and(|quest| {
                        quest.objectives.iter().zip(&active.progress).any(
                            |(objective, progress)| {
                                world.done_inside(dungeon, objective)
                                    && *progress + 1e-3 < f32::from(objective.count())
                                    && world
                                        .summoned(dungeon, objective)
                                        .is_none_or(|summon| view.held(summon.item))
                            },
                        )
                    })
            })
        });
        needed || !(self.ran_before || ran(view.state, self.dungeon))
    }
}

/// Everyone has run the dungeon on this route.
pub(crate) fn ran(state: &State, dungeon: DungeonId) -> bool {
    state
        .members
        .iter()
        .all(|character| character.ran.contains(&dungeon))
}

/// Whether the state shows the dungeon run already, for a route re-planned from a snapshot,
/// which doesn't say: one of its `quests` is in someone's log, and it was started by an item
/// dropped inside (`starts`) or has an objective only the run does finished; or one like that
/// has been handed in (In Nightmares in the log, The Glowing Shard handed in). Its quests all
/// handed in, nothing shows it: ticked again, it is run again.
fn run_shown(
    world: &World<'_>,
    dungeon: &model::Dungeon,
    quests: &BTreeSet<QuestId>,
    starts: &BTreeSet<QuestId>,
    state: &State,
) -> bool {
    let only_the_run = |id: &QuestId| {
        starts.contains(id)
            || world.data.quest(*id).is_some_and(|quest| {
                quest
                    .objectives
                    .iter()
                    .any(|objective| only_inside(world, dungeon, objective))
            })
    };
    let mut logged = state
        .members
        .iter()
        .flat_map(|character| &character.log)
        .filter(|active| quests.contains(&active.id))
        .peekable();
    if logged.peek().is_none() {
        return false;
    }
    let shown = logged.any(|active| {
        starts.contains(&active.id)
            || world.data.quest(active.id).is_some_and(|quest| {
                quest
                    .objectives
                    .iter()
                    .zip(&active.progress)
                    .any(|(objective, progress)| {
                        only_inside(world, dungeon, objective)
                            && *progress + 1e-3 >= f32::from(objective.count())
                    })
            })
    });
    shown
        || state.members.iter().any(|character| {
            quests
                .iter()
                .any(|id| character.completed.contains(id) && only_the_run(id))
        })
}

/// Only a run of the dungeon does the objective: everything it's done on is inside (an NPC
/// whose every spawn is inside, an item dropped or given only there, a spot inside).
fn only_inside(world: &World<'_>, dungeon: &model::Dungeon, objective: &Objective) -> bool {
    let npc = |npc: &model::NpcId| dungeon.npcs.binary_search(npc).is_ok();
    let object = |object: &model::ObjectId| dungeon.objects.binary_search(object).is_ok();
    match objective {
        Objective::Kill { npc: id, .. }
        | Objective::Talk { npc: id }
        | Objective::UseOn { npc: id, .. } => npc(id),
        Objective::KillAny { npcs, .. } => !npcs.is_empty() && npcs.iter().all(npc),
        Objective::Interact { object: id, .. } => object(id),
        Objective::Collect { item, .. } => world.data.item(*item).is_some_and(|item| {
            item.obtainable()
                && item.sources.iter().all(|source| match source {
                    ItemSource::Drop { npc: id, .. } => npc(id),
                    ItemSource::Object { object: id, .. } => object(id),
                    ItemSource::Vendor { .. } | ItemSource::WorldDrop { .. } => false,
                    // Someone else's, from a run.
                    ItemSource::Auction { .. } => true,
                })
        }),
        Objective::Explore {
            position: spot,
            radius,
            ..
        }
        | Objective::Escort {
            to: spot, radius, ..
        } => dungeon.reaches(spot, *radius),
        Objective::Cast { .. } => false,
    }
}

/// One of a planned dungeon's quests, to pick from: what it takes and what it gives. The
/// player: "It should be possible to select which quests to do, preferably with a sum of the
/// exp you'd gain for the chain, maybe even expected exp/time".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestChoice {
    pub quest: QuestId,
    /// The quests before it that someone still has to do, earliest first: its chain.
    pub chain: Vec<QuestId>,
    /// The quests that follow straight on from it (In Nightmares, after The Glowing Shard).
    pub follow_ups: Vec<QuestId>,
    /// The main's XP for the chain, the quest and its follow-ups, at the dungeon's
    /// [`DungeonChoices::xp_level`].
    pub xp: u32,
    /// Objectives of it are done on the run.
    pub inside: bool,
    /// Started by an item dropped inside: taken on the run.
    pub started_inside: bool,
    /// Items a boss its work is done on is summoned with that nobody has, got before the run
    /// ([`sim::Step::Fetch`]): Gahz'rilla's Mallet of Zul'Farrak.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summons: Vec<ItemId>,
}

impl QuestChoice {
    /// Its chain, itself and its follow-ups.
    pub fn all(&self) -> impl Iterator<Item = QuestId> + '_ {
        self.chain
            .iter()
            .copied()
            .chain([self.quest])
            .chain(self.follow_ups.iter().copied())
    }
}

/// A planned dungeon's quests, to pick from ([`choices`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DungeonChoices {
    pub dungeon: DungeonId,
    /// The level the run is planned at (the lowest in the group's): 0 for now, right away.
    pub level: u8,
    /// The main's level the quests' XP is worked out at: its own now, the run's along the way.
    pub xp_level: u8,
    /// Its quests someone in the group can still do, skipped ones too, in id order.
    pub quests: Vec<QuestChoice>,
}

/// Each planned dungeon's quests from `state`, each with its chain and the XP of it all, to
/// pick which to do: a quest not wanted goes in the plan's `skip`, and the list still shows
/// it. Its chain leaves out quests that are skipped too.
pub fn choices(
    simulator: &Simulator<'_>,
    state: &State,
    plans: &[DungeonPlan],
    skip: &BTreeSet<QuestId>,
) -> Vec<DungeonChoices> {
    let world = simulator.world();
    let data = world.data;
    let none = BTreeSet::new();
    let no_fetch = BTreeSet::new();
    let view = View {
        simulator,
        state,
        skip,
        dropped: &none,
        no_run: false,
        no_fetch: &no_fetch,
        elsewhere: &none,
    };
    blocks(simulator, plans, &BTreeSet::new(), state)
        .into_iter()
        .filter_map(|block| {
            let dungeon = data.dungeon(block.dungeon)?;
            let xp_level = state.main().level.max(block.level);
            let xp_of = |id: QuestId| {
                data.quest(id).map_or(0, |quest| {
                    sim::xp::quest_xp(world.quest_xp(id).0, xp_level, quest.level)
                })
            };
            let quests = dungeon
                .quests
                .iter()
                .copied()
                .filter(|id| block.quests.contains(id) && !view.done(*id))
                .map(|id| {
                    let mut chain = BTreeSet::new();
                    if view.missing(id) && !block.chain(&view, id, &mut chain, &BTreeSet::new()) {
                        chain.clear();
                    }
                    let chain = in_order(data, chain);
                    let follow_ups: Vec<QuestId> = block
                        .quests
                        .iter()
                        .copied()
                        .filter(|other| !dungeon.quests.contains(other) && !view.done(*other))
                        .filter(|other| {
                            data.quest(*other).is_some_and(|quest| {
                                let before = &quest.prerequisites;
                                before.all_of.contains(&id) || before.any_of.contains(&id)
                            })
                        })
                        .collect();
                    let mut choice = QuestChoice {
                        quest: id,
                        chain,
                        follow_ups,
                        xp: 0,
                        inside: block.inside.contains(&id),
                        started_inside: block.starts.contains(&id),
                        summons: Vec::new(),
                    };
                    choice.xp = choice.all().map(xp_of).sum();
                    choice.summons = choice
                        .all()
                        .filter_map(|id| data.quest(id))
                        .flat_map(|quest| &quest.objectives)
                        .filter(|objective| world.done_inside(dungeon, objective))
                        .filter_map(|objective| world.summoned(dungeon, objective))
                        .map(|summon| summon.item)
                        .filter(|item| !view.held(*item))
                        .fold(Vec::new(), |mut items, item| {
                            if !items.contains(&item) {
                                items.push(item);
                            }
                            items
                        });
                    choice
                })
                .collect::<Vec<_>>();
            // A quest in another's chain is picked with it (Hamuul Runetotem and Nara Wildmane,
            // on the way to Leaders of the Fang, are sorted under Wailing Caverns too).
            let within: BTreeSet<QuestId> = quests
                .iter()
                .flat_map(|choice: &QuestChoice| choice.chain.iter().chain(&choice.follow_ups))
                .copied()
                .collect();
            let quests = quests
                .into_iter()
                .filter(|choice| !within.contains(&choice.quest))
                .collect();
            Some(DungeonChoices {
                dungeon: block.dungeon,
                level: block.level,
                xp_level,
                quests,
            })
        })
        .collect()
}

/// A chain's quests, each after those before it in the chain.
fn in_order(data: &model::Dataset, chain: BTreeSet<QuestId>) -> Vec<QuestId> {
    let mut left: Vec<QuestId> = chain.into_iter().collect();
    let mut ordered = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let ready = left
            .iter()
            .position(|id| {
                data.quest(*id).is_none_or(|quest| {
                    let before = &quest.prerequisites;
                    before
                        .all_of
                        .iter()
                        .chain(&before.any_of)
                        .all(|earlier| !left.contains(earlier))
                })
            })
            .unwrap_or(0);
        ordered.push(left.remove(ready));
    }
    ordered
}

/// Seconds and the main's XP: of a step, a chain, a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    pub seconds: f32,
    pub xp: u32,
}

impl Spent {
    /// XP an hour, or `None` for no time at all.
    pub fn xp_per_hour(&self) -> Option<f32> {
        (self.seconds > 0.0).then(|| self.xp as f32 * 3600.0 / self.seconds)
    }

    fn add(&mut self, report: &StepReport) {
        // Kills on the way are for other quests.
        self.seconds += report.seconds - report.en_route_seconds;
        self.xp += report.xp_gained.saturating_sub(report.en_route_xp);
    }
}

/// What a planned route spent on a dungeon ([`times`]). Getting a boss's summoning item
/// ([`Step::Fetch`]) counts for the quests that need the boss, as their chains' steps do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DungeonTimes {
    pub dungeon: DungeonId,
    /// The run: the way to the entrance and the time at the dungeon, and the main's XP from
    /// the kills, those on the way in too. `None` when the route has no run.
    pub run: Option<Spent>,
    /// For each of the dungeon's quests the route does: what its chain's, its own and its
    /// follow-ups' steps took (accepts, objectives and hand-ins, with the way to each). A step
    /// two chains share counts for both.
    pub quests: Vec<(QuestId, Spent)>,
    /// The run and every step of its quests, each once.
    pub total: Spent,
}

/// What the route in `reports` spent on each quest of `choices` and on the run: the
/// expected XP an hour of each chain, and of the dungeon as a whole.
pub fn times(
    data: &model::Dataset,
    reports: &[StepReport],
    choices: &DungeonChoices,
) -> DungeonTimes {
    let quest_of = |step: &Step| match step.inner() {
        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => Some(*id),
        _ => None,
    };
    // The summoning item a step is for, that it is made from too.
    let made: BTreeMap<ItemId, ItemId> = data
        .dungeons
        .values()
        .flat_map(|dungeon| &dungeon.summons)
        .map(|summon| (summon.from, summon.item))
        .collect();
    let fetched = |step: &Step| match step.inner() {
        Step::Fetch(item) => Some(made.get(item).copied().unwrap_or(*item)),
        _ => None,
    };
    let mut run = None;
    let mut total = Spent::default();
    let ours: BTreeSet<QuestId> = choices.quests.iter().flat_map(QuestChoice::all).collect();
    let summons: BTreeSet<ItemId> = choices
        .quests
        .iter()
        .flat_map(|choice| choice.summons.iter().copied())
        .collect();
    for report in reports {
        if *report.step.inner() == Step::Dungeon(choices.dungeon) {
            // All of it: what is killed on the way in is mostly for its quests too (the
            // Deviate creatures of the outer cave).
            let spent = Spent {
                seconds: report.seconds,
                xp: report.xp_gained,
            };
            run = Some(spent);
            total.seconds += spent.seconds;
            total.xp += spent.xp;
        } else if quest_of(&report.step).is_some_and(|id| ours.contains(&id))
            || fetched(&report.step).is_some_and(|item| summons.contains(&item))
        {
            total.add(report);
        }
    }
    let quests = choices
        .quests
        .iter()
        .filter(|choice| {
            reports
                .iter()
                .any(|report| quest_of(&report.step) == Some(choice.quest))
        })
        .map(|choice| {
            let chain: BTreeSet<QuestId> = choice.all().collect();
            let mut spent = Spent::default();
            for report in reports {
                if quest_of(&report.step).is_some_and(|id| chain.contains(&id))
                    || fetched(&report.step).is_some_and(|item| choice.summons.contains(&item))
                {
                    spent.add(report);
                }
            }
            (choice.quest, spent)
        })
        .collect();
    DungeonTimes {
        dungeon: choices.dungeon,
        run,
        quests,
        total,
    }
}
