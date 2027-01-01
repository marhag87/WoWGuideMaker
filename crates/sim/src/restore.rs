//! A simulator [`State`] from a character [`Snapshot`], for re-planning from where the player
//! really is.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use model::FactionId;
use model::ItemId;
use model::NpcId;
use model::Objective;
use model::Position;
use model::Quest;
use model::QuestId;
use model::Service;
use model::Snapshot;
use model::SnapshotObjective;
use travel::FlightAccess;

use crate::group::Member;
use crate::group::Members;
use crate::group::MembersError;
use crate::simulator::ActiveQuest;
use crate::simulator::MemberState;
use crate::simulator::Settings;
use crate::simulator::Simulator;
use crate::simulator::Spoiling;
use crate::simulator::State;
use crate::world::World;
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

/// Settings for re-planning: the plan's, with what the snapshot knows better about the main
/// character (race, class, level, rested XP, known flight points) and where it is. The other
/// characters stay as the plan has them, unless the snapshot's race is of another faction: then
/// the main levels alone.
pub fn settings_from(snapshot: &Snapshot, plan: &Settings) -> Settings {
    let main = member_from(snapshot, plan.main());
    let members = std::iter::once(main.clone())
        .chain(plan.members.iter().skip(1).cloned())
        .collect();
    Settings {
        members: Members::new(members).unwrap_or_else(|_| Members::solo(main)),
        start: snapshot.position.unwrap_or(plan.start),
        dungeon_runs: plan.dungeon_runs,
        auction_house: plan.auction_house,
    }
}

/// Settings for re-planning a group: the plan's, with what each character's snapshot knows
/// better (`snapshots` in the settings' order, the main first), and where the main is.
/// Characters without a snapshot stay as the plan has them.
pub fn group_settings_from(
    snapshots: &[Option<&Snapshot>],
    plan: &Settings,
) -> Result<Settings, MembersError> {
    let members = plan
        .members
        .iter()
        .enumerate()
        .map(
            |(index, planned)| match snapshots.get(index).copied().flatten() {
                Some(snapshot) => member_from(snapshot, planned),
                None => planned.clone(),
            },
        )
        .collect();
    Ok(Settings {
        members: Members::new(members)?,
        start: snapshots
            .first()
            .copied()
            .flatten()
            .and_then(|main| main.position)
            .unwrap_or(plan.start),
        dungeon_runs: plan.dungeon_runs,
        auction_house: plan.auction_house,
    })
}

/// A character as its snapshot has it: race, class, level, rested XP and known flight points,
/// as planned where the snapshot doesn't say.
fn member_from(snapshot: &Snapshot, planned: &Member) -> Member {
    Member {
        race: snapshot.race.unwrap_or(planned.race),
        class: snapshot.class.unwrap_or(planned.class),
        start_level: snapshot.level.max(1),
        rested: snapshot.rested,
        flights: if snapshot.flights.is_empty() {
            planned.flights.clone()
        } else {
            FlightAccess::Known(snapshot.flights.clone())
        },
    }
}

/// What planning reads of a pasted character: the flight points OpenMap named
/// ([`Snapshot::flight_names`]) added by id, every flight point of that name (as OpenMap counts
/// them), and those of the flight masters that taught one ([`Snapshot::flight_masters`]), and
/// of the bags and bank only what a plan counts on ([`World::bag_items`]), which
/// keeps a shared guide's link short. Names no flight point has are left out.
pub fn resolved(snapshot: &Snapshot, world: &World) -> Snapshot {
    let named = world
        .data
        .taxi_nodes
        .values()
        .filter(|node| snapshot.flight_names.contains(&node.name))
        .map(|node| node.id);
    let taught = snapshot
        .flight_masters
        .iter()
        .filter_map(|npc| world.data.npc(*npc))
        .flat_map(|npc| &npc.services)
        .filter_map(|service| match service {
            Service::FlightMaster(node) => Some(*node),
            _ => None,
        })
        .filter(|node| world.data.taxi_node(*node).is_some());
    let counted = world.bag_items();
    let kept = |items: &BTreeMap<ItemId, u32>| {
        items
            .iter()
            .filter(|(item, _)| counted.contains(item))
            .map(|(item, count)| (*item, *count))
            .collect()
    };
    Snapshot {
        flights: snapshot
            .flights
            .iter()
            .copied()
            .chain(named)
            .chain(taught)
            .collect(),
        flight_names: BTreeSet::new(),
        flight_masters: BTreeSet::new(),
        bags: kept(&snapshot.bags),
        bank: kept(&snapshot.bank),
        ..snapshot.clone()
    }
}

/// Farther apart than this, a group's characters can't be planned as one: the guide tells the
/// player to bring the others to the main.
const APART_YARDS: f32 = 100.0;

/// A hearthstone is set talking to an innkeeper: where the character stood then is within
/// this of them (Freewind Post's two, 2.5 and 3 yards from Innkeeper Abeqwa).
const INN_YARDS: f32 = 20.0;

impl Simulator<'_> {
    /// The state a snapshot describes. Time starts at 0, now.
    pub fn restore(&self, snapshot: &Snapshot) -> Restored {
        self.restore_group(&[Some(snapshot)])
    }

    /// The state a group's snapshots describe, one per character in the settings' order (the
    /// main first; characters without one start as the plan has them). The group is where the
    /// main is. Time starts at 0, now.
    pub fn restore_group(&self, snapshots: &[Option<&Snapshot>]) -> Restored {
        let mut notes = Vec::new();
        let mut counts = Vec::new();
        let mut state = self.start();
        let group = self.settings().members.len() > 1;
        for (index, snapshot) in snapshots.iter().enumerate() {
            let Some(snapshot) = snapshot else {
                continue;
            };
            let Some(character) = state.members.get_mut(index) else {
                notes.push(format!(
                    "{}'s snapshot is one more than the plan's characters; left out",
                    snapshot.character
                ));
                continue;
            };
            let mut own = Vec::new();
            *character = self.restore_member(character.clone(), snapshot, &mut own, &mut counts);
            // In a group, say whose note it is.
            notes.extend(own.into_iter().map(|note| {
                if group {
                    format!("{}: {note}", snapshot.character)
                } else {
                    note
                }
            }));
        }
        let main = snapshots.first().copied().flatten();
        if main.is_some_and(|main| main.position.is_none()) {
            notes.push("no position in the snapshot; using the plan's start".to_owned());
        }
        if let Some(main) = main.and_then(|main| main.position.map(|at| (main, at))) {
            for other in snapshots.iter().skip(1).flatten() {
                let apart = other.position.and_then(|there| there.distance(&main.1));
                if apart.is_some_and(|yards| yards > APART_YARDS) {
                    notes.push(format!(
                        "{} is {:.0} yards from {}: the plan starts with everyone there",
                        other.character,
                        apart.unwrap_or_default(),
                        main.0.character
                    ));
                }
            }
        }
        let given = snapshots.iter().flatten().count();
        if main.is_some() && given < state.members.len() {
            notes.push(if given == 1 {
                "the snapshot is the main character's: the others start as the plan has them"
                    .to_owned()
            } else {
                format!(
                    "{given} snapshots for {} characters: the others start as the plan has them",
                    state.members.len()
                )
            });
        }
        Restored {
            state,
            notes,
            counts,
        }
    }

    /// The innkeeper's spot nearest `at`, within [`INN_YARDS`]: whom a hearthstone set there
    /// was set with.
    fn innkeeper_near(&self, at: &Position) -> Option<Position> {
        self.world()
            .data
            .npcs
            .values()
            .filter(|npc| npc.services.contains(&Service::Innkeeper))
            .flat_map(|npc| &npc.spawns)
            .filter_map(|spawn| Some((*spawn, spawn.distance(at)?)))
            .filter(|(_, yards)| *yards <= INN_YARDS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(spawn, _)| spawn)
    }

    /// Seconds what the quest collects lasts ([`model::Item::spoils`]), the first to go, of
    /// what `progress` says is collected.
    fn spoils(&self, quest: &Quest, progress: &[f32]) -> Option<f32> {
        quest
            .objectives
            .iter()
            .zip(progress)
            .filter_map(|(objective, progress)| match objective {
                Objective::Collect { item, count } if *progress >= f32::from(count.value) => {
                    Some(self.world().data.item(*item)?.spoils?.value)
                }
                _ => None,
            })
            .min_by(f32::total_cmp)
    }

    /// One character's state from its snapshot, on top of its fresh one (`base`), with notes on
    /// what didn't map cleanly.
    fn restore_member(
        &self,
        base: MemberState,
        snapshot: &Snapshot,
        notes: &mut Vec<String>,
        counts: &mut Vec<CountDifference>,
    ) -> MemberState {
        let data = self.world().data;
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
        let mut spoiling = BTreeMap::new();
        for quest in &snapshot.log {
            let Some(known) = data.quest(quest.id) else {
                notes.push(format!(
                    "quest {} ({}) in the log isn't in the dataset; ignored",
                    quest.id.0, quest.title
                ));
                continue;
            };
            let progress = progress(self, known, quest, counts);
            // Time runs from 0 now: a timed quest started `limit − left` seconds ago.
            let accepted_at = match (known.time_limit, quest.time_left) {
                (Some(limit), Some(left)) => left.min(limit.value) - limit.value,
                // What it delivers spoiled ([`model::ItemDuration`]): not in the bags any more.
                (Some(limit), None) if delivery_gone(known, snapshot) => {
                    notes.push(format!(
                        "{} can't be handed in: what it delivers is gone from the bags",
                        quest.title
                    ));
                    -limit.value
                }
                (Some(_), None) => {
                    notes.push(format!(
                        "{} is timed, but the snapshot has no timer: assuming all its time is left",
                        quest.title
                    ));
                    0.0
                }
                (None, _) => 0.0,
            };
            if let Some(lasts) = self.spoils(known, &progress) {
                notes.push(format!(
                    "{}: what it collects lasts {:.0} min, and the snapshot doesn't say how long \
                     you have had it: handed in first",
                    quest.title,
                    lasts / 60.0
                ));
                // Half of it gone: late for anything else first ([`Spoiling::latest`]), and
                // still time for the trip.
                spoiling.insert(
                    quest.id,
                    Spoiling {
                        since: -lasts / 2.0,
                        lasts,
                        noted: 0.0,
                    },
                );
            }
            log.push(ActiveQuest {
                id: quest.id,
                progress,
                accepted_at,
                // Work the data doesn't list, and a standing to reach, are done when the game
                // says so.
                finished: (known.has_tag(model::QuestTag::UnknownWork)
                    || known.requirements.reach_standing.is_some())
                    && quest.complete,
                found: true,
            });
        }
        // The inn, as a plan's own `.home` sets it (the innkeeper's spot), not where the
        // character stood: two characters bound at one inn stood a yard apart, and a group
        // hearths only to one place (the player: "I was told to zep and fly to Freewind Post
        // from Undercity even though I have my HS there").
        let bind = snapshot
            .bind_position
            .map(|at| self.innkeeper_near(&at).unwrap_or(at));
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
        let mut character = base;
        character.level = snapshot.level.max(1);
        character.xp = snapshot.xp;
        character.rested = snapshot.rested;
        character.bind = bind;
        character.hearth_ready_at = snapshot.hearth_cooldown;
        character.log = log;
        character.spoiling = spoiling;
        character.completed = snapshot.completed.clone();
        // Class spells: assume trained up to the current level.
        character.trained_level = character.level;
        character.held = self.held_from(snapshot, notes);
        self.reputation_from(snapshot, &mut character);
        character
    }

    /// Standing with the factions that open a way (Timbermaw Hold): the game's, when the
    /// snapshot has it ([`Snapshot::reputation`], from an addon of 2026-12-07 on), kills beyond
    /// quests (a grind for reputation) included. Else from what the character has done: the
    /// reputation its quests handed in gave, and the kills their objectives and those in the log
    /// took, which may fall short of the game's.
    fn reputation_from(&self, snapshot: &Snapshot, character: &mut MemberState) {
        let world = self.world();
        let kills = |quest: &Quest, done: &dyn Fn(usize, u16) -> f32| -> Vec<(NpcId, f32)> {
            quest
                .objectives
                .iter()
                .enumerate()
                .filter_map(|(index, objective)| match objective {
                    Objective::Kill { npc, count } => Some((*npc, done(index, count.value))),
                    _ => None,
                })
                .collect()
        };
        let mut gained: Vec<(NpcId, f32)> = Vec::new();
        let mut rewards: Vec<(FactionId, i32)> = Vec::new();
        for id in &character.completed {
            let Some(quest) = world.data.quest(*id) else {
                continue;
            };
            rewards.extend(quest.rewards.reputation.iter().copied());
            gained.extend(kills(quest, &|_, count| f32::from(count)));
        }
        for active in &character.log {
            let Some(quest) = world.data.quest(active.id) else {
                continue;
            };
            gained.extend(kills(quest, &|index, _| {
                active.progress.get(index).copied().unwrap_or(0.0)
            }));
        }
        for (faction, standing) in &mut character.reputation {
            if let Some(read) = snapshot.reputation.get(faction) {
                *standing = *read as f32;
                continue;
            }
            *standing += rewards
                .iter()
                .filter(|(of, _)| of == faction)
                .map(|(_, value)| *value as f32)
                .sum::<f32>();
            for (npc, count) in &gained {
                for (of, value) in world.kill_reputation(*npc) {
                    if of == faction {
                        *standing += value * count;
                    }
                }
            }
        }
    }

    /// What the plan counts on having ([`crate::World::bag_items`]) that the snapshot's bags
    /// hold: Gahz'rilla's Mallet of Zul'Farrak isn't fetched again (the player: "Can we tell if
    /// it is already available for a player when planning?"). From the bank only what a boss
    /// is summoned with, or that is made from, kept there between uses, with a note to take it
    /// out: a guide never goes to the bank, and quest items are used where the character is.
    fn held_from(&self, snapshot: &Snapshot, notes: &mut Vec<String>) -> BTreeSet<ItemId> {
        let world = self.world();
        let counted = world.bag_items();
        let summoning = |item: &ItemId| {
            world
                .data
                .dungeons
                .values()
                .flat_map(|dungeon| &dungeon.summons)
                .any(|summon| summon.item == *item || summon.from == *item)
        };
        let carried = snapshot.bags.keys().filter(|item| counted.contains(item));
        let banked: Vec<ItemId> = snapshot
            .bank
            .keys()
            .filter(|item| summoning(item) && !snapshot.bags.contains_key(item))
            .copied()
            .collect();
        for item in &banked {
            let name = world
                .data
                .item(*item)
                .map_or_else(|| item.to_string(), |found| found.name.clone());
            notes.push(format!(
                "the {name} is in the bank: the plan counts on it, so take it out"
            ));
        }
        carried.copied().chain(banked).collect()
    }
}

/// A quest that only delivers something, which the bags don't hold any more (spoiled, or thrown
/// away). Not known from an addon before it listed the bags.
fn delivery_gone(quest: &Quest, snapshot: &Snapshot) -> bool {
    !snapshot.bags.is_empty()
        && quest.objectives.is_empty()
        && !quest.provided_items.is_empty()
        && !quest
            .provided_items
            .iter()
            .any(|item| snapshot.has_item(*item))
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
        // The event's own line, as the quest log shows it ("Erland must reach Rane Yorick").
        Objective::Escort { text, .. } => text.iter().cloned().collect(),
        Objective::Explore { .. } | Objective::Cast { .. } => Vec::new(),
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
        };
        assert!(kind_fits(&kill, "monster"));
        assert!(!kind_fits(&kill, "item"));
        assert!(kind_fits(&collect, "item"));
        assert!(!kind_fits(&collect, "monster"));
        assert!(kind_fits(&collect, "event"), "unclear kinds fit anything");
    }
}
