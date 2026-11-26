//! Plays out a route step by step.
//!
//! Values are expectations, not random rolls: a 25% drop needs 4 kills per item. The same
//! inputs always give the same result.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::Class;
use model::Endpoint;
use model::Faction;
use model::ItemSource;
use model::Npc;
use model::NpcId;
use model::ObjectId;
use model::Objective;
use model::Position;
use model::Profession;
use model::Quest;
use model::QuestId;
use model::Race;
use model::Service;
use model::TaxiNodeId;
use serde::Deserialize;
use serde::Serialize;
use travel::FlightAccess;
use travel::Leg;
use travel::Network;
use travel::Traveller;

use crate::time_model::TimeModel;
use crate::world::Hotspot;
use crate::world::World;
use crate::xp;

pub const QUEST_LOG_SIZE: usize = 40;
/// Progress this close to the target counts as done (expected values are fractional).
const DONE_EPSILON: f32 = 1e-3;
/// Yards between mobs assumed for the grinding baseline.
const GRIND_SPACING: f32 = 30.0;

/// Who is leveling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub race: Race,
    pub class: Class,
    /// Players in the group, 1 for solo.
    pub group_size: u8,
    pub flights: FlightAccess,
    pub start: Position,
    pub start_level: u8,
    /// Starting rested XP pool.
    #[serde(default)]
    pub rested: u32,
    /// Professions this character will learn: the route visits their trainers, and their
    /// profession quests become available once learned.
    #[serde(default)]
    pub professions: BTreeSet<Profession>,
    /// Professions whose skill-up materials the player already has (an alt, the bank): those
    /// material objectives are done on accept.
    #[serde(default)]
    pub materials_on_hand: BTreeSet<Profession>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveQuest {
    pub id: QuestId,
    /// Progress per objective, in the quest's objective order.
    pub progress: Vec<f32>,
    /// When it was accepted, for timed quests.
    pub accepted_at: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// Seconds since the start.
    pub time: f32,
    pub level: u8,
    /// XP into the current level.
    pub xp: u32,
    pub rested: u32,
    pub position: Position,
    pub bind: Option<Position>,
    pub hearth_ready_at: f32,
    pub log: Vec<ActiveQuest>,
    pub completed: BTreeSet<QuestId>,
    /// Level at which class spells were last trained.
    pub trained_level: u8,
    /// Professions learned.
    pub professions: BTreeSet<Profession>,
    /// Skill in learned professions (1 when just learned).
    pub skills: BTreeMap<Profession, u16>,
    /// Spawns killed on the way, not yet respawned.
    pub cleared: Vec<Cleared>,
}

/// A spawn killed on the way: `spawn` indexes the NPC's spawn list; `at` is the kill time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cleared {
    pub npc: NpcId,
    pub spawn: usize,
    pub at: f32,
}

/// One route step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Step {
    /// Go to the quest giver and accept.
    Accept(QuestId),
    /// Do all remaining objectives.
    Complete(QuestId),
    /// Go to the turn-in NPC and turn in.
    TurnIn(QuestId),
    /// Go to this innkeeper and make it home.
    SetHearth(NpcId),
    Hearth,
    GoTo(Position),
    /// Drop a quest from the log. It can be accepted again later.
    Abandon(QuestId),
    /// Go to this class trainer and train the spells the current level unlocks.
    Train(NpcId),
    /// Go to this profession trainer and learn the professions from the settings it teaches.
    Learn(NpcId),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StepError {
    #[error("{0} is not in the dataset")]
    UnknownQuest(QuestId),
    #[error("{0} is already turned in")]
    AlreadyDone(QuestId),
    #[error("{0} is already in the quest log")]
    AlreadyActive(QuestId),
    #[error("{0} is not in the quest log")]
    NotActive(QuestId),
    #[error("the quest log is full")]
    LogFull,
    #[error("{quest} needs level {needed}")]
    LevelTooLow { quest: QuestId, needed: u8 },
    #[error("{0} is not available to this race or class")]
    NotAllowed(QuestId),
    #[error("{quest} needs {missing} first")]
    MissingPrerequisite { quest: QuestId, missing: QuestId },
    #[error("{quest} is excluded by {by}")]
    Excluded { quest: QuestId, by: QuestId },
    #[error("{0} still has objectives to do")]
    ObjectivesIncomplete(QuestId),
    #[error("{0} can't be reached from here")]
    Unreachable(String),
    #[error("{0} is not an innkeeper")]
    NotInnkeeper(NpcId),
    #[error("{0} doesn't train this class")]
    NotTrainer(NpcId),
    #[error("{0} ran out of time")]
    TimeExpired(QuestId),
    #[error("{0} teaches no profession still to learn")]
    NothingToLearn(NpcId),
    #[error("{quest} needs the {skill} profession")]
    MissingProfession {
        quest: QuestId,
        skill: model::SkillId,
    },
    #[error("no hearthstone location is set")]
    NoBindPoint,
    #[error("the hearthstone is ready in {0:.0} s")]
    HearthOnCooldown(f32),
}

/// What one step did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepReport {
    pub step: Step,
    pub seconds: f32,
    pub kills: u32,
    pub xp_gained: u32,
    /// Time, level, XP and position after the step.
    pub time: f32,
    pub level: u8,
    pub xp: u32,
    pub position: Position,
    /// Mobs killed on the way for quests in the log, by NPC.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub en_route: Vec<EnRouteKills>,
    /// Time and XP of those kills, included in `seconds` and `xp_gained`. The kills are for
    /// other quests, so the planner leaves them out when judging this step.
    #[serde(default)]
    pub en_route_seconds: f32,
    #[serde(default)]
    pub en_route_xp: u32,
    /// Seconds spent travelling (running, flying, boats), part of `seconds`.
    #[serde(default)]
    pub travel_seconds: f32,
    /// When kills roamed between camps: the camps, in the order visited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waypoints: Vec<Position>,
    /// Flights and boat or zeppelin rides taken during the step, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rides: Vec<Ride>,
}

/// A flight, or a boat or zeppelin ride, on the way somewhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Ride {
    /// From one flight master to another. Connecting flights are one ride: the game flies
    /// them in one go.
    Fly { from: TaxiNodeId, to: TaxiNodeId },
    /// A boat or zeppelin, boarded at `from`.
    Transport {
        route: String,
        from: Position,
        to: Position,
    },
}

/// Mobs of one kind killed on the way during a step, because quests in the log need them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnRouteKills {
    pub npc: NpcId,
    pub kills: u32,
    /// The objectives the kills counted for: quest and objective index.
    pub objectives: Vec<(QuestId, usize)>,
}

pub struct Simulator<'w> {
    world: &'w World<'w>,
    settings: Settings,
    model: TimeModel,
    walking: Network,
    riding: Network,
}

/// Running totals within a step.
#[derive(Debug, Default)]
struct Tally {
    /// Expected kills, fractional.
    kills: f32,
    xp: u32,
    /// Kills on the way per NPC, with the objectives they counted for.
    en_route: BTreeMap<NpcId, (u32, BTreeSet<(QuestId, usize)>)>,
    en_route_seconds: f32,
    en_route_xp: u32,
    /// The objective being worked. Mobs that count for it are left for its camp, so they
    /// aren't counted twice.
    busy: Option<(QuestId, usize)>,
    travel_seconds: f32,
    /// Camps visited in order when kills roamed between several.
    waypoints: Vec<Position>,
    rides: Vec<Ride>,
}

/// Split an expected amount into whole units plus a fraction: 2.4 → [1, 1, 0.4].
fn weights(amount: f32) -> impl Iterator<Item = f32> {
    let whole = amount.max(0.0).floor();
    let fraction = amount - whole;
    std::iter::repeat_n(1.0, whole as usize).chain((fraction > 1e-3).then_some(fraction))
}

impl<'w> Simulator<'w> {
    pub fn new(world: &'w World<'w>, settings: Settings, model: TimeModel) -> Self {
        let traveller = |mounted| Traveller {
            faction: settings.race.faction(),
            mounted,
            flights: settings.flights.clone(),
            // Plainsrunning, Forever's Tauren racial. Assumed not to work mounted (verify).
            speed_ramp: settings.race == Race::Tauren && !mounted,
        };
        let walking = Network::new(world.data, model.travel, &traveller(false));
        let riding = Network::new(world.data, model.travel, &traveller(true));
        Self {
            world,
            settings,
            model,
            walking,
            riding,
        }
    }

    pub fn start(&self) -> State {
        State {
            time: 0.0,
            level: self.settings.start_level.max(1),
            xp: 0,
            rested: self.settings.rested,
            position: self.settings.start,
            bind: None,
            hearth_ready_at: 0.0,
            log: Vec::new(),
            completed: BTreeSet::new(),
            trained_level: self.settings.start_level.max(1),
            professions: BTreeSet::new(),
            skills: BTreeMap::new(),
            cleared: Vec::new(),
        }
    }

    /// Run a whole route from the start. On failure, returns the index of the failing step and
    /// why.
    pub fn run(&self, steps: &[Step]) -> Result<(State, Vec<StepReport>), (usize, StepError)> {
        self.run_from(self.start(), steps)
    }

    /// Run a route from a given state, e.g. a character snapshot when re-planning.
    pub fn run_from(
        &self,
        mut state: State,
        steps: &[Step],
    ) -> Result<(State, Vec<StepReport>), (usize, StepError)> {
        let mut reports = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            reports.push(
                self.step(&mut state, step)
                    .map_err(|error| (index, error))?,
            );
        }
        Ok((state, reports))
    }

    /// Apply one step. On error the state is left unchanged.
    pub fn step(&self, state: &mut State, step: &Step) -> Result<StepReport, StepError> {
        let mut next = state.clone();
        let mut tally = Tally::default();
        match step {
            Step::Accept(id) => self.accept(&mut next, *id, &mut tally)?,
            Step::Complete(id) => self.complete(&mut next, *id, &mut tally)?,
            Step::TurnIn(id) => self.turn_in(&mut next, *id, &mut tally)?,
            Step::SetHearth(npc) => self.set_hearth(&mut next, *npc, &mut tally)?,
            Step::Hearth => self.hearth(&mut next)?,
            Step::GoTo(position) => self.go(&mut next, *position, &mut tally)?,
            Step::Train(npc) => self.train(&mut next, *npc, &mut tally)?,
            Step::Learn(npc) => self.learn(&mut next, *npc, &mut tally)?,
            Step::Abandon(id) => {
                let index = next
                    .log
                    .iter()
                    .position(|active| active.id == *id)
                    .ok_or(StepError::NotActive(*id))?;
                next.log.remove(index);
            }
        }
        // A timed quest fails when its clock runs out, so the step is not possible.
        if let Some(expired) = self.expired(&next) {
            return Err(StepError::TimeExpired(expired));
        }
        let seconds = next.time - state.time;
        *state = next;
        Ok(StepReport {
            step: step.clone(),
            seconds,
            kills: tally.kills.round() as u32,
            xp_gained: tally.xp,
            time: state.time,
            level: state.level,
            xp: state.xp,
            position: state.position,
            en_route: tally
                .en_route
                .into_iter()
                .map(|(npc, (kills, objectives))| EnRouteKills {
                    npc,
                    kills,
                    objectives: objectives.into_iter().collect(),
                })
                .collect(),
            en_route_seconds: tally.en_route_seconds,
            en_route_xp: tally.en_route_xp,
            travel_seconds: tally.travel_seconds,
            waypoints: tally.waypoints,
            rides: tally.rides,
        })
    }

    /// A timed quest in the log whose time is up.
    fn expired(&self, state: &State) -> Option<QuestId> {
        state.log.iter().find_map(|active| {
            let limit = self.world.data.quest(active.id)?.time_limit?.value;
            (state.time > active.accepted_at + limit).then_some(active.id)
        })
    }

    /// Whether a timed quest is in the log.
    pub fn timed_active(&self, state: &State) -> bool {
        state.log.iter().any(|active| {
            self.world
                .data
                .quest(active.id)
                .is_some_and(|quest| quest.time_limit.is_some())
        })
    }

    fn network(&self, state: &State) -> &Network {
        if state.level >= self.model.mount_level {
            &self.riding
        } else {
            &self.walking
        }
    }

    /// Travel there, killing mobs that quests in the log need along the running legs.
    fn go(&self, state: &mut State, to: Position, tally: &mut Tally) -> Result<(), StepError> {
        let route = self
            .network(state)
            .route(&state.position, &to)
            .ok_or_else(|| StepError::Unreachable(format!("{to:?}")))?;
        let mut from = state.position;
        let mut flying = false;
        for leg in &route.legs {
            match leg {
                Leg::Run { to: end } => {
                    self.kill_along(state, from, *end, tally);
                    from = *end;
                    flying = false;
                }
                Leg::Fly {
                    from: start,
                    to: node,
                } => {
                    match tally.rides.last_mut() {
                        Some(Ride::Fly { to, .. }) if flying => *to = *node,
                        _ => tally.rides.push(Ride::Fly {
                            from: *start,
                            to: *node,
                        }),
                    }
                    if let Some(node) = self.world.data.taxi_node(*node) {
                        from = node.position;
                    }
                    flying = true;
                }
                Leg::Transport { route, to: end } => {
                    tally.rides.push(Ride::Transport {
                        route: route.clone(),
                        from,
                        to: *end,
                    });
                    from = *end;
                    flying = false;
                }
            }
        }
        state.time += route.seconds;
        tally.travel_seconds += route.seconds;
        state.position = to;
        Ok(())
    }

    /// Kills on a running leg: mobs that quests in the log still need, at most
    /// `en_route_reach` yards off the path, nearest the path first. Each costs its fight plus
    /// the detour there and back.
    fn kill_along(&self, state: &mut State, from: Position, to: Position, tally: &mut Tally) {
        let reach = self.model.en_route_reach;
        if reach <= 0.0 || from.map != to.map {
            return;
        }
        // Spawns killed earlier are back once their respawn time has passed.
        let now = state.time;
        state
            .cleared
            .retain(|cleared| cleared.at + self.respawn(cleared.npc) > now);
        let mut candidates: Vec<(f32, &'w Npc, usize)> = Vec::new();
        for npc in self.wanted_npcs(state) {
            let Some(npc) = self.world.data.npc(npc) else {
                continue;
            };
            if npc.rank.is_elite() && self.settings.group_size < 2 {
                continue;
            }
            for (index, spawn) in npc.spawns.iter().enumerate() {
                let cleared = state
                    .cleared
                    .iter()
                    .any(|cleared| cleared.npc == npc.id && cleared.spawn == index);
                if let Some(offset) = offset_from_segment(&from, &to, spawn)
                    && offset <= reach
                    && !cleared
                {
                    candidates.push((offset, npc, index));
                }
            }
        }
        candidates.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.id.cmp(&b.1.id))
                .then(a.2.cmp(&b.2))
        });
        for (offset, npc, spawn) in candidates {
            let objectives = self.advanced_by(state, npc.id);
            let for_the_camp = tally.busy.is_some_and(|busy| objectives.contains(&busy));
            if objectives.is_empty() || for_the_camp {
                continue;
            }
            let detour = 2.0 * offset * self.model.travel.winding / self.model.travel.run_speed;
            let xp_before = tally.xp;
            let fighting = self.fight(state, npc, 1.0, tally);
            state.time += fighting + detour;
            state.cleared.push(Cleared {
                npc: npc.id,
                spawn,
                at: state.time,
            });
            tally.en_route_seconds += fighting + detour;
            tally.en_route_xp += tally.xp - xp_before;
            let entry = tally.en_route.entry(npc.id).or_default();
            entry.0 += 1;
            entry.1.extend(objectives);
        }
    }

    fn respawn(&self, npc: NpcId) -> f32 {
        self.world
            .data
            .npc(npc)
            .and_then(|npc| npc.respawn)
            .map_or(self.model.default_respawn, |respawn| respawn.value)
    }

    /// Class trainers for this character's class that serve its faction.
    pub fn trainers(&self) -> Vec<NpcId> {
        let faction = self.faction();
        self.world
            .data
            .npcs
            .values()
            .filter(|npc| self.trains_here(npc, faction))
            .map(|npc| npc.id)
            .collect()
    }

    fn faction(&self) -> Faction {
        self.settings.race.faction()
    }

    fn trains_here(&self, npc: &Npc, faction: Faction) -> bool {
        npc.serves(faction)
            && !npc.spawns.is_empty()
            && npc
                .services
                .contains(&Service::ClassTrainer(self.settings.class))
    }

    /// Professions from the settings, not yet learned, that this NPC teaches.
    pub fn teaches(&self, state: &State, npc: &Npc) -> Vec<Profession> {
        if !npc.serves(self.faction()) || npc.spawns.is_empty() {
            return Vec::new();
        }
        self.settings
            .professions
            .iter()
            .copied()
            .filter(|profession| !state.professions.contains(profession))
            .filter(|profession| {
                npc.services
                    .contains(&Service::ProfessionTrainer(profession.skill()))
            })
            .collect()
    }

    /// Trainers that teach a profession still to learn, leaving out professions a quest in the
    /// log or one that can be accepted now gives as a book.
    pub fn profession_trainers(&self, state: &State) -> Vec<NpcId> {
        let from_books: BTreeSet<Profession> = self
            .world
            .data
            .quests
            .values()
            .filter(|quest| !quest.rewards.profession_books.is_empty())
            .filter(|quest| {
                state.log.iter().any(|active| active.id == quest.id)
                    || self.can_accept(state, quest.id).is_ok()
            })
            .filter_map(|quest| self.book_choice(state, quest))
            .map(|book| book.profession)
            .collect();
        self.world
            .data
            .npcs
            .values()
            .filter(|npc| {
                self.teaches(state, npc)
                    .iter()
                    .any(|profession| !from_books.contains(profession))
            })
            .map(|npc| npc.id)
            .collect()
    }

    fn learn(&self, state: &mut State, npc: NpcId, tally: &mut Tally) -> Result<(), StepError> {
        let trainer = self
            .world
            .data
            .npc(npc)
            .ok_or(StepError::NothingToLearn(npc))?;
        let professions = self.teaches(state, trainer);
        if professions.is_empty() {
            return Err(StepError::NothingToLearn(npc));
        }
        let (position, _) = self
            .nearest(state, &trainer.spawns)
            .ok_or_else(|| StepError::Unreachable(trainer.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.model.train_seconds;
        for profession in professions {
            state.professions.insert(profession);
            state.skills.entry(profession).or_insert(1);
        }
        Ok(())
    }

    fn train(&self, state: &mut State, npc: NpcId, tally: &mut Tally) -> Result<(), StepError> {
        let trainer = self
            .world
            .data
            .npc(npc)
            .filter(|trainer| self.trains_here(trainer, self.faction()))
            .ok_or(StepError::NotTrainer(npc))?;
        let (position, _) = self
            .nearest(state, &trainer.spawns)
            .ok_or_else(|| StepError::Unreachable(trainer.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.model.train_seconds;
        state.trained_level = state.level;
        Ok(())
    }

    /// NPCs that could advance an unfinished objective of a quest in the log.
    fn wanted_npcs(&self, state: &State) -> BTreeSet<NpcId> {
        let mut wanted = BTreeSet::new();
        for active in &state.log {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            for (index, objective) in quest.objectives.iter().enumerate() {
                if self.remaining(state, active.id, index, objective) <= DONE_EPSILON {
                    continue;
                }
                match objective {
                    Objective::Kill { npc, .. } => {
                        wanted.insert(*npc);
                    }
                    Objective::KillAny { npcs, .. } => wanted.extend(npcs.iter().copied()),
                    Objective::Collect { item, .. } => {
                        if let Some(item) = self.world.data.item(*item) {
                            wanted.extend(item.sources.iter().filter_map(|source| match source {
                                ItemSource::Drop { npc, .. } => Some(*npc),
                                _ => None,
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
        wanted
    }

    /// Unfinished objectives that killing this NPC advances. Items a vendor sells don't count:
    /// buying them is quicker than hoping for drops.
    fn advanced_by(&self, state: &State, npc: NpcId) -> Vec<(QuestId, usize)> {
        let drops = self.world.npc_drops(npc);
        let mut advanced = Vec::new();
        for active in &state.log {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            for (index, objective) in quest.objectives.iter().enumerate() {
                if self.remaining(state, active.id, index, objective) <= DONE_EPSILON {
                    continue;
                }
                let advances = match objective {
                    Objective::Kill { npc: target, .. } => *target == npc,
                    Objective::KillAny { npcs, .. } => npcs.contains(&npc),
                    Objective::Collect { item, .. } => {
                        let sold = self.world.data.item(*item).is_some_and(|item| {
                            item.sources
                                .iter()
                                .any(|source| matches!(source, ItemSource::Vendor { .. }))
                        });
                        !sold
                            && drops
                                .iter()
                                .any(|(drop, chance)| drop == item && *chance > 0.0)
                    }
                    _ => false,
                };
                if advances {
                    advanced.push((active.id, index));
                }
            }
        }
        advanced
    }

    /// The reachable position with the shortest travel time, and that time.
    fn nearest(&self, state: &State, positions: &[Position]) -> Option<(Position, f32)> {
        let network = self.network(state);
        positions
            .iter()
            .filter_map(|p| Some((*p, network.time(&state.position, p)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn quest(&self, id: QuestId) -> Result<&'w Quest, StepError> {
        self.world.data.quest(id).ok_or(StepError::UnknownQuest(id))
    }

    fn accept(&self, state: &mut State, id: QuestId, tally: &mut Tally) -> Result<(), StepError> {
        let quest = self.can_accept(state, id)?;
        let givers = self.endpoint_positions(&quest.starts);
        if givers.is_empty() {
            // Started by an item: get it first (usually a drop), then use it where it is.
            let item = quest
                .starts
                .iter()
                .find_map(|start| match start {
                    Endpoint::Item(item) => self.world.data.item(*item),
                    _ => None,
                })
                .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
            self.obtain(state, item, 1.0, tally)?;
        } else {
            let (position, _) = self
                .nearest(state, &givers)
                .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
            self.go(state, position, tally)?;
        }
        state.time += self.model.accept_seconds;
        let progress = quest
            .objectives
            .iter()
            .map(|objective| match objective {
                Objective::Collect {
                    materials_for: Some(profession),
                    count,
                    ..
                } if self.settings.materials_on_hand.contains(profession) => f32::from(count.value),
                _ => 0.0,
            })
            .collect();
        state.log.push(ActiveQuest {
            id,
            accepted_at: state.time,
            progress,
        });
        Ok(())
    }

    /// Whether the quest can be accepted in this state (ignoring travel): not done or active,
    /// room in the log, level, race and class, prerequisites, exclusions.
    pub fn can_accept(&self, state: &State, id: QuestId) -> Result<&'w Quest, StepError> {
        let quest = self.quest(id)?;
        if state.completed.contains(&id) {
            return Err(StepError::AlreadyDone(id));
        }
        if state.log.iter().any(|active| active.id == id) {
            return Err(StepError::AlreadyActive(id));
        }
        if state.log.len() >= QUEST_LOG_SIZE {
            return Err(StepError::LogFull);
        }
        if state.level < quest.min_level {
            return Err(StepError::LevelTooLow {
                quest: id,
                needed: quest.min_level,
            });
        }
        if !quest
            .requirements
            .allows(self.settings.race, self.settings.class)
        {
            return Err(StepError::NotAllowed(id));
        }
        // Skill levels aren't modelled: a profession quest needs the profession learned, and
        // only asks for skill 1.
        if let Some(skill) = &quest.requirements.skill {
            let learned = Profession::from_skill(skill.skill)
                .is_some_and(|profession| state.professions.contains(&profession));
            if !learned || skill.min > 1 {
                return Err(StepError::MissingProfession {
                    quest: id,
                    skill: skill.skill,
                });
            }
        }
        let prerequisites = &quest.prerequisites;
        if let Some(&missing) = prerequisites
            .all_of
            .iter()
            .find(|quest| !state.completed.contains(quest))
        {
            return Err(StepError::MissingPrerequisite { quest: id, missing });
        }
        if !prerequisites.any_of.is_empty()
            && !prerequisites
                .any_of
                .iter()
                .any(|quest| state.completed.contains(quest))
        {
            return Err(StepError::MissingPrerequisite {
                quest: id,
                missing: prerequisites.any_of[0],
            });
        }
        if let Some(&by) = prerequisites.exclusive_with.iter().find(|other| {
            state.completed.contains(other) || state.log.iter().any(|active| active.id == **other)
        }) {
            return Err(StepError::Excluded { quest: id, by });
        }
        Ok(quest)
    }

    /// Whether every objective of an active quest is done.
    pub fn is_complete(&self, state: &State, id: QuestId) -> bool {
        let (Some(quest), Some(active)) = (
            self.world.data.quest(id),
            state.log.iter().find(|active| active.id == id),
        ) else {
            return false;
        };
        quest
            .objectives
            .iter()
            .zip(&active.progress)
            .all(|(objective, progress)| *progress >= f32::from(objective.count()) - DONE_EPSILON)
    }

    /// XP per second from grinding same-level normal mobs: the baseline a quest has to beat.
    pub fn grind_rate(&self, level: u8) -> f32 {
        let xp = xp::group_share(xp::mob_xp(level, level, false), self.settings.group_size);
        let seconds = self.model.kill_time(
            self.settings.class,
            self.settings.group_size,
            level,
            f32::from(level),
            false,
        ) + GRIND_SPACING * self.model.travel.winding / self.model.travel.run_speed;
        xp as f32 / seconds
    }

    pub fn world(&self) -> &'w World<'w> {
        self.world
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn model(&self) -> &TimeModel {
        &self.model
    }

    /// The fastest route from the current position, with its legs.
    pub fn route(&self, state: &State, to: &Position) -> Option<travel::Route> {
        self.network(state).route(&state.position, to)
    }

    /// Travel time between two points, with the character's current mount.
    pub fn travel_time(&self, state: &State, from: &Position, to: &Position) -> Option<f32> {
        self.network(state).time(from, to)
    }

    fn endpoint_positions(&self, endpoints: &[Endpoint]) -> Vec<Position> {
        endpoints
            .iter()
            .flat_map(|endpoint| {
                self.world
                    .data
                    .endpoint_positions(*endpoint)
                    .iter()
                    .copied()
            })
            .collect()
    }

    fn complete(&self, state: &mut State, id: QuestId, tally: &mut Tally) -> Result<(), StepError> {
        let quest = self.quest(id)?;
        if !state.log.iter().any(|active| active.id == id) {
            return Err(StepError::NotActive(id));
        }
        for (index, objective) in quest.objectives.iter().enumerate() {
            let remaining = self.remaining(state, id, index, objective);
            if remaining <= DONE_EPSILON {
                continue;
            }
            self.work(state, id, index, objective, remaining, tally)?;
            // The expected work is done; close any rounding gap so the objective counts as
            // complete.
            let left = self.remaining(state, id, index, objective);
            if left > 0.0 {
                self.add_progress(state, id, index, left);
            }
        }
        Ok(())
    }

    fn remaining(&self, state: &State, id: QuestId, index: usize, objective: &Objective) -> f32 {
        state
            .log
            .iter()
            .find(|active| active.id == id)
            .map_or(0.0, |active| {
                f32::from(objective.count()) - active.progress.get(index).copied().unwrap_or(0.0)
            })
    }

    fn work(
        &self,
        state: &mut State,
        id: QuestId,
        index: usize,
        objective: &Objective,
        remaining: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let outer = tally.busy.replace((id, index));
        let result = self.work_on(state, id, index, objective, remaining, tally);
        tally.busy = outer;
        result
    }

    fn work_on(
        &self,
        state: &mut State,
        id: QuestId,
        index: usize,
        objective: &Objective,
        remaining: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        match objective {
            Objective::Kill { npc, .. } => self.kill(state, *npc, remaining, tally),
            Objective::KillAny { npcs, .. } => {
                let npc = npcs
                    .iter()
                    .copied()
                    .min_by(|a, b| {
                        self.spot_cost(state, *a)
                            .total_cmp(&self.spot_cost(state, *b))
                    })
                    .ok_or_else(|| StepError::Unreachable(format!("objective {index} of {id}")))?;
                self.kill(state, npc, remaining, tally)
            }
            Objective::Collect { item, .. } => {
                let item = self
                    .world
                    .data
                    .item(*item)
                    .ok_or_else(|| StepError::Unreachable(item.to_string()))?;
                self.obtain(state, item, remaining, tally)
            }
            Objective::Interact { object, .. } => self.use_object(state, *object, remaining, tally),
            Objective::UseOn { npc, .. } => {
                self.use_on(state, *npc, remaining, tally)?;
                self.add_progress(state, id, index, remaining);
                Ok(())
            }
            Objective::Explore { position, .. } => {
                self.go(state, *position, tally)?;
                self.add_progress(state, id, index, remaining);
                Ok(())
            }
            Objective::Talk { npc } => {
                let spawns = self.world.data.npc(*npc).map(|npc| npc.spawns.clone());
                let (position, _) = spawns
                    .and_then(|spawns| self.nearest(state, &spawns))
                    .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
                self.go(state, position, tally)?;
                state.time += self.model.accept_seconds;
                self.add_progress(state, id, index, remaining);
                Ok(())
            }
            Objective::Skill { profession, level } => {
                if !state.professions.contains(profession) {
                    return Err(StepError::Unreachable(format!(
                        "{} isn't learned",
                        profession.name()
                    )));
                }
                let current = state.skills.get(profession).copied().unwrap_or(1);
                let points = level.saturating_sub(current);
                let per_point = self
                    .model
                    .skill_point_seconds
                    .get(profession)
                    .copied()
                    .unwrap_or(self.model.default_skill_point_seconds);
                state.time += f32::from(points) * per_point;
                state.skills.insert(*profession, current.max(*level));
                self.add_progress(state, id, index, remaining);
                Ok(())
            }
        }
    }

    /// Get `amount` of an item (expected, per group member) from its quickest source: kills
    /// for a drop, uses for an object, or a trip to a vendor. Kills and uses credit every
    /// active quest as usual.
    fn obtain(
        &self,
        state: &mut State,
        item: &model::Item,
        amount: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let group = f32::from(self.settings.group_size.max(1));
        // Each source on its own; take the one expected to be quickest.
        let mut best: Option<(f32, &ItemSource)> = None;
        for source in &item.sources {
            let cost = match source {
                ItemSource::Drop { npc, chance } => {
                    let kills = amount * group / crate::world::expected_chance(&chance.value);
                    self.spot_cost(state, *npc) + kills * self.kill_cost(state, *npc)
                }
                ItemSource::Object { object, chance } => {
                    let uses = amount * group / crate::world::expected_chance(&chance.value);
                    self.object_spot_cost(state, *object) + uses * self.model.interact_seconds
                }
                ItemSource::Vendor { npc } => self
                    .world
                    .data
                    .npc(*npc)
                    .and_then(|npc| self.nearest(state, &npc.spawns))
                    .map_or(f32::INFINITY, |(_, seconds)| {
                        seconds + self.model.buy_seconds
                    }),
            };
            if cost.is_finite() && best.is_none_or(|(current, _)| cost < current) {
                best = Some((cost, source));
            }
        }
        let (_, source) = best.ok_or_else(|| StepError::Unreachable(item.name.clone()))?;
        match source {
            ItemSource::Drop { npc, chance } => {
                let kills = amount * group / crate::world::expected_chance(&chance.value);
                self.kill(state, *npc, kills, tally)
            }
            ItemSource::Object { object, chance } => {
                let uses = amount * group / crate::world::expected_chance(&chance.value);
                self.use_object(state, *object, uses, tally)
            }
            ItemSource::Vendor { npc } => {
                let spawns = self.world.data.npc(*npc).map(|npc| npc.spawns.clone());
                let (position, _) = spawns
                    .and_then(|spawns| self.nearest(state, &spawns))
                    .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
                self.go(state, position, tally)?;
                state.time += self.model.buy_seconds;
                Ok(())
            }
        }
    }

    fn add_progress(&self, state: &mut State, id: QuestId, index: usize, amount: f32) {
        if let Some(active) = state.log.iter_mut().find(|active| active.id == id)
            && let Some(progress) = active.progress.get_mut(index)
        {
            *progress += amount;
        }
    }

    /// Travel time to an NPC's best hotspot; infinite when there is none.
    fn spot_cost(&self, state: &State, npc: NpcId) -> f32 {
        self.best_hotspot(state, self.world.npc_hotspots(npc))
            .map_or(f32::INFINITY, |(_, seconds)| seconds)
    }

    fn object_spot_cost(&self, state: &State, object: ObjectId) -> f32 {
        self.best_hotspot(state, self.world.object_hotspots(object))
            .map_or(f32::INFINITY, |(_, seconds)| seconds)
    }

    /// Prefers big hotspots: travel time minus a minute per spawn beyond the first, so a
    /// nearby single spawn doesn't win over a camp a little further away.
    fn best_hotspot(&self, state: &State, hotspots: &[Hotspot]) -> Option<(Hotspot, f32)> {
        let network = self.network(state);
        hotspots
            .iter()
            .filter_map(|spot| Some((*spot, network.time(&state.position, &spot.center)?)))
            .min_by(|a, b| {
                let score = |(spot, seconds): &(Hotspot, f32)| {
                    seconds - 60.0 * f32::from(spot.count.saturating_sub(1).min(10))
                };
                score(a).total_cmp(&score(b))
            })
    }

    /// Expected seconds per kill of this NPC at the current level, including the walk between
    /// mobs.
    fn kill_cost(&self, state: &State, npc: NpcId) -> f32 {
        let Some(npc) = self.world.data.npc(npc) else {
            return f32::INFINITY;
        };
        let mob_level = (f32::from(npc.level.min) + f32::from(npc.level.max)) / 2.0;
        let spacing = self
            .world
            .npc_hotspots(npc.id)
            .first()
            .map_or(0.0, |spot| spot.spacing);
        self.model.kill_time(
            self.settings.class,
            self.settings.group_size,
            state.level,
            mob_level,
            npc.rank.is_elite(),
        ) * self.npc_factor(npc.id)
            + spacing * self.model.travel.winding / self.model.travel.run_speed
    }

    /// The adjustment for kills of this NPC (1 without one).
    fn npc_factor(&self, npc: NpcId) -> f32 {
        self.model.npc_factor.get(&npc).copied().unwrap_or(1.0)
    }

    /// `kills` is an expected number and can be fractional (1.03 kills for a 97% drop).
    fn kill(
        &self,
        state: &mut State,
        npc: NpcId,
        kills: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let data = self
            .world
            .data
            .npc(npc)
            .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
        let spots = self.world.npc_hotspots(npc);
        let (first, _) = self
            .best_hotspot(state, spots)
            .ok_or_else(|| StepError::Unreachable(data.name.clone()))?;
        self.go(state, first.center, tally)?;
        let respawn = data.respawn.map_or(self.model.default_respawn, |r| r.value);

        // Clear a camp, then either walk to the nearest camp not visited yet or wait for
        // respawns, whichever costs less per kill: spread-out mobs mean roaming, not waiting.
        let mut visited = vec![first];
        let mut remaining = kills;
        loop {
            let spot = visited[visited.len() - 1];
            let count = f32::from(spot.count.max(1));
            let walk = spot.spacing * self.model.travel.winding / self.model.travel.run_speed;
            let here = remaining.min(count);
            state.time += self.fight_many(state, data, here, walk, tally);
            remaining -= here;
            if remaining <= DONE_EPSILON {
                break;
            }
            let waiting = respawn / count;
            let network = self.network(state);
            let next = spots
                .iter()
                .filter(|other| !visited.iter().any(|seen| seen.center == other.center))
                .filter_map(|other| Some((*other, network.time(&spot.center, &other.center)?)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match next {
                Some((next, travel))
                    if travel / f32::from(next.count.max(1)).min(remaining) < waiting =>
                {
                    self.go(state, next.center, tally)?;
                    visited.push(next);
                }
                _ => {
                    // Stay: kills beyond the camp are limited by respawns.
                    let fighting = self.fight_many(state, data, remaining, walk, tally);
                    state.time += fighting.max(remaining * waiting);
                    break;
                }
            }
        }
        if visited.len() > 1 {
            tally
                .waypoints
                .extend(visited.iter().map(|spot| spot.center));
        }
        Ok(())
    }

    /// `kills` expected kills of one NPC, with `walk` seconds between mobs: the time taken.
    fn fight_many(
        &self,
        state: &mut State,
        npc: &Npc,
        kills: f32,
        walk: f32,
        tally: &mut Tally,
    ) -> f32 {
        weights(kills)
            .map(|weight| self.fight(state, npc, weight, tally) + weight * walk)
            .sum()
    }

    /// One kill (or `weight` of an expected one): XP, rested XP and quest credit. Returns the
    /// fighting time, without walking.
    fn fight(&self, state: &mut State, npc: &Npc, weight: f32, tally: &mut Tally) -> f32 {
        let mob_level = (f32::from(npc.level.min) + f32::from(npc.level.max)) / 2.0;
        let elite = npc.rank.is_elite();
        let seconds = weight
            * self.npc_factor(npc.id)
            * self.model.kill_time(
                self.settings.class,
                self.settings.group_size,
                state.level,
                mob_level,
                elite,
            );
        let base = xp::group_share(
            xp::mob_xp(state.level, mob_level.round() as u8, elite),
            self.settings.group_size,
        );
        let base = (base as f32 * weight).round() as u32;
        let rested = base.min(state.rested);
        state.rested -= rested;
        self.gain_xp(state, base + rested, tally);
        tally.kills += weight;
        self.credit_kill(state, npc.id, weight);
        seconds
    }

    /// `uses` is an expected number and can be fractional.
    fn use_object(
        &self,
        state: &mut State,
        object: ObjectId,
        uses: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let (spot, _) = self
            .best_hotspot(state, self.world.object_hotspots(object))
            .ok_or_else(|| StepError::Unreachable(object.to_string()))?;
        self.go(state, spot.center, tally)?;
        let walk = spot.spacing * self.model.travel.winding / self.model.travel.run_speed;
        let mut seconds = uses * (self.model.interact_seconds + walk);
        let count = f32::from(spot.count.max(1));
        if uses > count {
            let respawn = self
                .world
                .data
                .object(object)
                .and_then(|object| object.respawn)
                .map_or(self.model.default_respawn, |r| r.value);
            let extra = uses - count;
            let limited = extra * respawn / count;
            seconds += (limited - extra * (self.model.interact_seconds + walk)).max(0.0);
        }
        state.time += seconds;
        for weight in weights(uses) {
            self.credit_object(state, object, weight);
        }
        Ok(())
    }

    /// Use an item on `uses` creatures where they are densest, without killing them.
    fn use_on(
        &self,
        state: &mut State,
        npc: NpcId,
        uses: f32,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let (spot, _) = self
            .best_hotspot(state, self.world.npc_hotspots(npc))
            .ok_or_else(|| StepError::Unreachable(npc.to_string()))?;
        self.go(state, spot.center, tally)?;
        let walk = spot.spacing * self.model.travel.winding / self.model.travel.run_speed;
        state.time += uses * (self.model.use_on_seconds + walk);
        Ok(())
    }

    /// A kill (or `weight` of an expected one) counts for every active quest that wants the
    /// NPC or its drops.
    fn credit_kill(&self, state: &mut State, npc: NpcId, weight: f32) {
        let group = f32::from(self.settings.group_size.max(1));
        let drops = self.world.npc_drops(npc);
        for active in &mut state.log {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            for (objective, progress) in quest.objectives.iter().zip(active.progress.iter_mut()) {
                let gained = match objective {
                    Objective::Kill { npc: target, .. } if *target == npc => 1.0,
                    Objective::KillAny { npcs, .. } if npcs.contains(&npc) => 1.0,
                    Objective::Collect { item, .. } => drops
                        .iter()
                        .find(|(drop, _)| drop == item)
                        .map_or(0.0, |(_, chance)| chance / group),
                    _ => 0.0,
                };
                *progress = (*progress + gained * weight).min(f32::from(objective.count()));
            }
        }
    }

    fn credit_object(&self, state: &mut State, object: ObjectId, weight: f32) {
        let group = f32::from(self.settings.group_size.max(1));
        let drops = self.world.object_drops(object);
        for active in &mut state.log {
            let Some(quest) = self.world.data.quest(active.id) else {
                continue;
            };
            for (objective, progress) in quest.objectives.iter().zip(active.progress.iter_mut()) {
                let gained = match objective {
                    Objective::Interact { object: target, .. } if *target == object => 1.0,
                    Objective::Collect { item, .. } => drops
                        .iter()
                        .find(|(drop, _)| drop == item)
                        .map_or(0.0, |(_, chance)| chance / group),
                    _ => 0.0,
                };
                *progress = (*progress + gained * weight).min(f32::from(objective.count()));
            }
        }
    }

    fn gain_xp(&self, state: &mut State, amount: u32, tally: &mut Tally) {
        tally.xp += amount;
        state.xp += amount;
        while let Some(needed) = xp::to_next_level(state.level) {
            if state.xp < needed {
                return;
            }
            state.xp -= needed;
            state.level += 1;
        }
        state.xp = 0;
    }

    fn turn_in(&self, state: &mut State, id: QuestId, tally: &mut Tally) -> Result<(), StepError> {
        let quest = self.quest(id)?;
        let index = state
            .log
            .iter()
            .position(|active| active.id == id)
            .ok_or(StepError::NotActive(id))?;
        let done = quest
            .objectives
            .iter()
            .zip(&state.log[index].progress)
            .all(|(objective, progress)| *progress >= f32::from(objective.count()) - DONE_EPSILON);
        if !done {
            return Err(StepError::ObjectivesIncomplete(id));
        }
        let enders = self.endpoint_positions(&quest.ends);
        let (position, _) = self
            .nearest(state, &enders)
            .ok_or_else(|| StepError::Unreachable(quest.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.model.turn_in_seconds;
        // The quest leaves the log here, so check its clock before it does.
        if let Some(limit) = quest.time_limit
            && state.time > state.log[index].accepted_at + limit.value
        {
            return Err(StepError::TimeExpired(id));
        }
        let (base, _) = self.world.quest_xp(id);
        self.gain_xp(state, xp::quest_xp(base, state.level, quest.level), tally);
        state.log.remove(index);
        state.completed.insert(id);
        // A profession book among the rewards: pick one for a profession still to learn and
        // use it.
        if let Some(book) = self.book_choice(state, quest) {
            state.professions.insert(book.profession);
            state.skills.entry(book.profession).or_insert(1);
            state.time += self.model.interact_seconds;
        }
        Ok(())
    }

    /// The profession book to choose from a quest's rewards: the first for a chosen profession
    /// not learned yet.
    pub fn book_choice<'q>(
        &self,
        state: &State,
        quest: &'q Quest,
    ) -> Option<&'q model::ProfessionBook> {
        quest.rewards.profession_books.iter().find(|book| {
            self.settings.professions.contains(&book.profession)
                && !state.professions.contains(&book.profession)
        })
    }

    fn set_hearth(
        &self,
        state: &mut State,
        npc: NpcId,
        tally: &mut Tally,
    ) -> Result<(), StepError> {
        let innkeeper = self
            .world
            .data
            .npc(npc)
            .filter(|npc| npc.services.contains(&Service::Innkeeper))
            .ok_or(StepError::NotInnkeeper(npc))?;
        let (position, _) = self
            .nearest(state, &innkeeper.spawns)
            .ok_or_else(|| StepError::Unreachable(innkeeper.name.clone()))?;
        self.go(state, position, tally)?;
        state.time += self.model.accept_seconds;
        state.bind = Some(position);
        Ok(())
    }

    fn hearth(&self, state: &mut State) -> Result<(), StepError> {
        let bind = state.bind.ok_or(StepError::NoBindPoint)?;
        if state.time < state.hearth_ready_at {
            return Err(StepError::HearthOnCooldown(
                state.hearth_ready_at - state.time,
            ));
        }
        state.time += self.model.hearth_seconds;
        state.position = bind;
        state.hearth_ready_at = state.time + self.model.hearth_cooldown;
        Ok(())
    }
}

/// Distance from a point to the segment `from`–`to`, or `None` on another map.
fn offset_from_segment(from: &Position, to: &Position, point: &Position) -> Option<f32> {
    if point.map != from.map {
        return None;
    }
    let along = [to.x - from.x, to.y - from.y];
    let length_squared = along[0] * along[0] + along[1] * along[1];
    let t = if length_squared < 1.0 {
        0.0
    } else {
        (((point.x - from.x) * along[0] + (point.y - from.y) * along[1]) / length_squared)
            .clamp(0.0, 1.0)
    };
    let nearest = Position::new(from.map, from.x + t * along[0], from.y + t * along[1]);
    nearest.distance(point)
}
