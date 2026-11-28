//! Guide output from a simulated route: a readable Markdown guide, and a RestedXP guide addon.
//!
//! The RestedXP format follows the RXPGuides source (github.com/RestedXP/RXPGuides): a guide is
//! one `RXPGuides.RegisterGuide([=[...]=])` call with `#name`/`#group` headers and `step` blocks
//! of `.goto`, `.accept`, `.complete`, `.turnin`, `.home`, `.hs` lines. Mobs killed on the way
//! become a `#sticky` step that stays up until the step it belongs to is done, as in RestedXP's
//! own guides. **Not yet tested in game.** Pure; builds for `wasm32-unknown-unknown`.

mod map;

use std::collections::BTreeSet;
use std::fmt::Write;

pub use exchange::GUIDE_PREFIX;
pub use exchange::decode_game_string;
pub use exchange::encode_game_string;
pub use map::GuideMap;
pub use map::LegKind;
pub use map::MapLeg;
pub use map::MapStep;
pub use map::MapZone;
pub use map::MarkKind;
use model::Dataset;
use model::Endpoint;
use model::Faction;
use model::ItemSource;
use model::Objective;
use model::Position;
use model::QuestId;
use serde::Deserialize;
use serde::Serialize;
use sim::Settings;
use sim::Step;
use sim::StepReport;

/// One step of a guide as people read it. `text` and `on_the_way` mark names with `**bold**`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub number: usize,
    pub text: String,
    pub place: String,
    pub time: String,
    /// Predicted level after the step.
    pub level: u8,
    /// Mobs killed on the way, when there are any.
    pub on_the_way: Option<String>,
    /// Flights and boats to take on the way, when there are any.
    pub travel: Option<String>,
    /// The quest the step is about, if any (for skipping it).
    pub quest: Option<QuestId>,
}

/// Everything a guide is made from.
pub struct Guide<'a> {
    pub dataset: &'a Dataset,
    pub name: &'a str,
    pub settings: &'a Settings,
    /// The simulated route, one report per step.
    pub reports: &'a [StepReport],
    /// Shown with the name ("Tauren Hunter 1-10 v3") so the player can tell guides apart.
    pub version: u32,
    /// Shown after the name instead of `v<version>`: the web app's build, e.g. "b9d50ff".
    pub label: Option<&'a str>,
}

/// A guide longer than this many steps goes to RestedXP in parts, each a guide of its own
/// linked to the next (`#next`). RestedXP crashed the game loading a 2,328-step guide, and
/// pasting its 88 KB guide string froze the game for seconds; RestedXP's own guides are a few
/// hundred steps each.
pub const PART_STEPS: usize = 250;
/// A part ends at a level-up once it has this many steps, when one comes before `PART_STEPS`.
const PART_MIN_STEPS: usize = 150;

/// One RestedXP guide made from a [`Guide`]: all of it, or one part of a long one.
#[derive(Debug, Clone, PartialEq)]
pub struct GuidePart {
    /// Its `#name`: the guide's, with "part 3/11 (14-17)" after it when there are parts.
    pub name: String,
    /// The character level it starts at and ends at.
    pub levels: (u8, u8),
    /// From 1, of `of`.
    pub number: usize,
    pub of: usize,
    /// The guide text RestedXP parses: headers and steps.
    pub text: String,
}

/// The version of a RestedXP guide file written by [`Guide::restedxp`], from its `#version`.
pub fn version_of(guide: &str) -> Option<u32> {
    guide
        .lines()
        .find_map(|line| line.trim().strip_prefix("#version "))
        .and_then(|version| version.trim().parse().ok())
}

/// `1:02:03` or `2:03`.
pub fn clock(seconds: f32) -> String {
    let seconds = seconds.round() as u32;
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{:02}", seconds % 60)
    } else {
        format!("{minutes}:{:02}", seconds % 60)
    }
}

impl Guide<'_> {
    fn quest_name(&self, id: QuestId) -> String {
        self.dataset
            .quest(id)
            .map_or(id.to_string(), |quest| quest.name.clone())
    }

    /// "Elwynn Forest 48.2, 42.9", or world coordinates when no zone contains the point.
    fn place(&self, position: &Position) -> String {
        match self.dataset.zone_at(position) {
            Some((zone, x, y)) => format!("{} {x:.1}, {y:.1}", zone.name),
            None => format!(
                "map {} ({:.0}, {:.0})",
                position.map.0, position.x, position.y
            ),
        }
    }

    /// The level an accept step needs, when the route reaches it only just in time: predicted
    /// levels drift from real ones, so the guide should make the player check.
    fn level_gate(&self, report: &StepReport) -> Option<u8> {
        let Step::Accept(id) = report.step else {
            return None;
        };
        let needed = self.dataset.quest(id)?.min_level;
        (needed > 1 && needed >= report.level).then_some(needed)
    }

    /// " (timed: 10 min, go straight there)" for timed quests.
    fn timed(&self, id: QuestId) -> String {
        self.dataset
            .quest(id)
            .and_then(|quest| quest.time_limit)
            .map(|limit| format!(" (timed: {:.0} min, go straight there)", limit.value / 60.0))
            .unwrap_or_default()
    }

    /// The profession book to choose when turning in a quest, if any: the first for a chosen
    /// profession.
    fn book(&self, id: QuestId) -> Option<&model::ProfessionBook> {
        self.dataset.quest(id).and_then(|quest| {
            quest
                .rewards
                .profession_books
                .iter()
                .find(|book| self.settings.professions.contains(&book.profession))
        })
    }

    /// Why a quest is abandoned, when it needs a skill-up: " (needs First Aid 20, not chosen as
    /// a camping recipe)".
    fn abandon_reason(&self, id: QuestId) -> String {
        self.dataset
            .quest(id)
            .and_then(|quest| {
                quest
                    .objectives
                    .iter()
                    .find_map(|objective| match objective {
                        Objective::Skill { profession, level } => Some(format!(
                            " (needs {} {level}, not chosen as a camping recipe)",
                            profession.name()
                        )),
                        _ => None,
                    })
            })
            .unwrap_or_default()
    }

    /// The chosen professions this trainer teaches: "Mining and Engineering".
    fn learned_at(&self, id: model::NpcId) -> String {
        let services = self
            .dataset
            .npc(id)
            .map(|npc| npc.services.as_slice())
            .unwrap_or_default();
        let names: Vec<&str> = self
            .settings
            .professions
            .iter()
            .filter(|profession| {
                services.contains(&model::Service::ProfessionTrainer(profession.skill()))
            })
            .map(|profession| profession.name())
            .collect();
        names.join(" and ")
    }

    fn npc_name(&self, id: model::NpcId) -> String {
        self.dataset
            .npc(id)
            .map_or(id.to_string(), |npc| npc.name.clone())
    }

    /// The name of the flight point an NPC is the flight master of, without its zone
    /// ("Crossroads, The Barrens" is "Crossroads").
    fn flight_point_name(&self, id: model::NpcId) -> String {
        self.dataset
            .npc(id)
            .and_then(|npc| {
                npc.services.iter().find_map(|service| match service {
                    model::Service::FlightMaster(node) => self.dataset.taxi_node(*node),
                    _ => None,
                })
            })
            .map_or(id.to_string(), |node| {
                node.name
                    .split(',')
                    .next()
                    .unwrap_or(&node.name)
                    .trim()
                    .to_owned()
            })
    }

    /// The objectives a step's kills on the way counted for, in quest and objective order.
    fn en_route_objectives(report: &StepReport) -> BTreeSet<(QuestId, usize)> {
        report
            .en_route
            .iter()
            .flat_map(|kills| kills.objectives.iter().copied())
            .collect()
    }

    /// For a `Complete` step: the kill objectives of its quest that kills on the way finish
    /// before the step's own spot, so the step leaves them to the kills on the way instead of
    /// listing them again.
    fn done_on_the_way(&self, index: usize) -> BTreeSet<usize> {
        match self.reports.get(index).map(|report| &report.step) {
            Some(Step::Complete(id)) => self.finished_on_the_way(*id, index),
            _ => BTreeSet::new(),
        }
    }

    /// The kill objectives of a quest that kills on the way have finished by the end of step
    /// `index`, counted from the quest's accept (or the route's start).
    fn finished_on_the_way(&self, id: QuestId, index: usize) -> BTreeSet<usize> {
        let Some(quest) = self.dataset.quest(id) else {
            return BTreeSet::new();
        };
        let from = self.reports[..index]
            .iter()
            .rposition(|report| report.step == Step::Accept(id))
            .map_or(0, |accept| accept + 1);
        quest
            .objectives
            .iter()
            .enumerate()
            .filter_map(|(objective_index, objective)| {
                let needed = match objective {
                    Objective::Kill { count, .. } | Objective::KillAny { count, .. } => {
                        u32::from(count.value)
                    }
                    _ => return None,
                };
                let killed: u32 = self.reports[from..=index]
                    .iter()
                    .flat_map(|report| &report.en_route)
                    .filter(|kills| kills.objectives.contains(&(id, objective_index)))
                    .map(|kills| kills.kills)
                    .sum();
                (killed >= needed).then_some(objective_index)
            })
            .collect()
    }

    /// Where a hearth at step `index` takes you: the innkeeper the route last set the
    /// hearthstone with, or the zone it ends in (a new character's starting area).
    fn hearth_place(&self, index: usize) -> String {
        let set = self.reports[..index]
            .iter()
            .rev()
            .find_map(|report| match report.step {
                Step::SetHearth(npc) => Some(npc),
                _ => None,
            });
        let zone = self
            .dataset
            .zone_at(&self.reports[index].position)
            .map(|(zone, ..)| zone.name.clone());
        match (set, zone) {
            (Some(npc), Some(zone)) => format!("{} ({zone})", self.npc_name(npc)),
            (Some(npc), None) => self.npc_name(npc),
            (None, Some(zone)) => zone,
            (None, None) => "your hearthstone's inn".to_owned(),
        }
    }

    /// "Hearth to Innkeeper Keldamyr (Teldrassil). On cooldown? Run there instead (about 6
    /// min)."
    fn hearth_text(&self, index: usize) -> String {
        let mut text = format!("Hearth to {}", self.hearth_place(index));
        if let Some(seconds) = self.reports[index].run_instead_seconds {
            let minutes = (seconds / 60.0).round().max(1.0);
            text.push_str(&format!(
                ". On cooldown? Run there instead (about {minutes} min)"
            ));
        }
        text
    }

    /// "Plainstrider (x4) and Battleboar (x2)".
    fn en_route_mobs(&self, report: &StepReport) -> String {
        let mobs: Vec<String> = report
            .en_route
            .iter()
            .map(|kills| format!("{} (x{})", self.npc_name(kills.npc), kills.kills))
            .collect();
        mobs.join(" and ")
    }

    fn summary(&self) -> String {
        let last = self.reports.last();
        let quests = self
            .reports
            .iter()
            .filter(|report| matches!(report.step, Step::TurnIn(_)))
            .count();
        match last {
            Some(last) => format!(
                "Predicted {} to level {}, {quests} quests.",
                clock(last.time),
                last.level
            ),
            None => "Empty route.".to_owned(),
        }
    }

    /// What one objective asks for, e.g. "Kill Kobold Vermin (x10)".
    fn objective_text(&self, objective: &Objective) -> String {
        let data = self.dataset;
        let npc = |id| data.npc(id).map_or(format!("{id}"), |npc| npc.name.clone());
        match objective {
            Objective::Kill { npc: id, count } => format!("Kill {} (x{})", npc(*id), count.value),
            Objective::KillAny { npcs, count } => {
                let names: Vec<String> = npcs.iter().take(3).map(|id| npc(*id)).collect();
                format!("Kill {} (x{})", names.join(" or "), count.value)
            }
            Objective::Collect { item, count, .. } => format!(
                "Collect {} (x{})",
                data.item(*item)
                    .map_or(item.to_string(), |item| item.name.clone()),
                count.value
            ),
            Objective::Interact { object, count } => format!(
                "Use {} (x{})",
                data.object(*object)
                    .map_or(object.to_string(), |object| object.name.clone()),
                count.value
            ),
            Objective::Explore { .. } => "Explore the area".to_owned(),
            Objective::Talk { npc: id } => format!("Talk to {}", npc(*id)),
            Objective::UseOn {
                npc: id,
                item,
                count,
            } => match item.and_then(|item| data.item(item)) {
                Some(item) => format!("Use {} on {} (x{})", item.name, npc(*id), count.value),
                None => format!("Interact with {} (x{})", npc(*id), count.value),
            },
            Objective::Skill { profession, level } => {
                format!("Raise {} to {level}", profession.name())
            }
            Objective::Cast { spell, text } => text
                .as_deref()
                .map(|text| text.trim_end_matches('.').to_owned())
                .unwrap_or_else(|| format!("Cast {spell}")),
        }
    }

    /// The item that starts a quest no NPC or object gives (a dropped map, a letter).
    fn start_item(&self, id: QuestId) -> Option<&model::Item> {
        let quest = self.dataset.quest(id)?;
        let given = quest.starts.iter().any(|start| match start {
            Endpoint::Npc(npc) => self
                .dataset
                .npc(*npc)
                .is_some_and(|npc| !npc.spawns.is_empty()),
            Endpoint::Object(object) => self
                .dataset
                .object(*object)
                .is_some_and(|object| !object.spawns.is_empty()),
            Endpoint::Item(_) => false,
        });
        if given {
            return None;
        }
        quest.starts.iter().find_map(|start| match start {
            Endpoint::Item(item) => self.dataset.item(*item),
            _ => None,
        })
    }

    /// Where an item comes from, e.g. "dropped by Bristleback Quilboar": the source with a
    /// spawn nearest `near` (where the route got it), else the first.
    fn item_source(&self, item: &model::Item, near: Option<&Position>) -> Option<String> {
        let data = self.dataset;
        let distance = |spawns: &[Position]| {
            near.and_then(|near| {
                spawns
                    .iter()
                    .filter_map(|spawn| spawn.distance(near))
                    .min_by(f32::total_cmp)
            })
            .unwrap_or(f32::INFINITY)
        };
        item.sources
            .iter()
            .filter_map(|source| match source {
                ItemSource::Drop { npc, .. } => data
                    .npc(*npc)
                    .map(|npc| (distance(&npc.spawns), format!("dropped by {}", npc.name))),
                ItemSource::Object { object, .. } => data
                    .object(*object)
                    .map(|object| (distance(&object.spawns), format!("from {}", object.name))),
                ItemSource::Vendor { npc } => data
                    .npc(*npc)
                    .map(|npc| (distance(&npc.spawns), format!("sold by {}", npc.name))),
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, text)| text)
    }

    /// The RestedXP line for an objective: `.complete` for the game's own objectives; the
    /// ones the importer adds (a skill-up, its materials) aren't in the game's quest log, so
    /// they get `.skill` and `.collect`, which RestedXP checks on their own.
    fn objective_line(&self, quest: QuestId, index: usize, objective: &Objective) -> String {
        let text = clean(&self.objective_text(objective));
        match objective {
            Objective::Skill { profession, level } => format!(
                ".skill {},{level} >>{text}",
                profession.name().to_lowercase()
            ),
            Objective::Collect {
                item,
                count,
                materials_for: Some(_),
            } => format!(".collect {},{} >>{text}", item.0, count.value),
            _ => format!(".complete {},{} --{text}", quest.0, index + 1),
        }
    }

    fn describe(&self, index: usize) -> String {
        let step = &self.reports[index].step;
        match step {
            Step::Accept(id) => match self.start_item(*id) {
                Some(item) => format!(
                    "Get **{}**{} and use it to accept **{}**{}",
                    item.name,
                    self.item_source(item, None)
                        .map(|source| format!(" ({source})"))
                        .unwrap_or_default(),
                    self.quest_name(*id),
                    self.timed(*id)
                ),
                None => format!("Accept **{}**{}", self.quest_name(*id), self.timed(*id)),
            },
            Step::Complete(id) => {
                let done = self.done_on_the_way(index);
                let objectives = self
                    .dataset
                    .quest(*id)
                    .map(|quest| {
                        quest
                            .objectives
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| !done.contains(index))
                            .map(|(_, objective)| self.objective_text(objective))
                            .fold(Vec::new(), |mut texts: Vec<String>, text| {
                                // Spells to cast share the quest's one text: say it once.
                                if !texts.contains(&text) {
                                    texts.push(text);
                                }
                                texts
                            })
                            .join("; ")
                    })
                    .unwrap_or_default();
                if objectives.is_empty() {
                    // Everything was killed on the way.
                    format!("Finish **{}** on the way", self.quest_name(*id))
                } else {
                    format!("Do **{}**: {objectives}", self.quest_name(*id))
                }
            }
            Step::TurnIn(id) => format!(
                "Turn in **{}**{}",
                self.quest_name(*id),
                self.book(*id)
                    .map(|book| format!(
                        ", choose **{}** and use it to learn {}",
                        book.name,
                        book.profession.name()
                    ))
                    .unwrap_or_default()
            ),
            Step::SetHearth(npc) => format!(
                "Set your hearthstone with **{}**",
                self.dataset
                    .npc(*npc)
                    .map_or(npc.to_string(), |npc| npc.name.clone())
            ),
            Step::Hearth => self.hearth_text(index).replace(
                &format!("Hearth to {}", self.hearth_place(index)),
                &format!("Hearth to **{}**", self.hearth_place(index)),
            ),
            Step::GoTo(_) => "Go".to_owned(),
            Step::Abandon(id) => format!(
                "Abandon **{}**{}",
                self.quest_name(*id),
                self.abandon_reason(*id)
            ),
            Step::Train(npc) => format!("Train your class spells at **{}**", self.npc_name(*npc)),
            Step::FlightPath(npc) => format!(
                "Get the **{}** flight path from **{}**",
                self.flight_point_name(*npc),
                self.npc_name(*npc)
            ),
            Step::Learn(npc) => format!(
                "Learn **{}** at **{}**",
                self.learned_at(*npc),
                self.npc_name(*npc)
            ),
        }
    }

    /// One readable row per step: what both the Markdown guide and the web app show.
    pub fn rows(&self) -> Vec<Row> {
        self.reports
            .iter()
            .enumerate()
            .map(|(index, report)| {
                let gate = self
                    .level_gate(report)
                    .map(|needed| format!(" (needs level {needed})"))
                    .unwrap_or_default();
                let on_the_way = (!report.en_route.is_empty()).then(|| {
                    let quests: BTreeSet<QuestId> = Self::en_route_objectives(report)
                        .into_iter()
                        .map(|(quest, _)| quest)
                        .collect();
                    let quests: Vec<String> = quests
                        .into_iter()
                        .map(|quest| format!("**{}**", self.quest_name(quest)))
                        .collect();
                    format!(
                        "On the way, kill {} for {}",
                        self.en_route_mobs(report),
                        quests.join(", ")
                    )
                });
                Row {
                    number: index + 1,
                    text: format!("{}{gate}", self.describe(index)),
                    place: self.places(report),
                    time: clock(report.time),
                    level: report.level,
                    on_the_way,
                    travel: (!report.rides.is_empty()).then(|| {
                        let rides: Vec<String> = report
                            .rides
                            .iter()
                            .map(|ride| self.ride_text(ride))
                            .collect();
                        format!("Getting there: {}", rides.join(", then "))
                    }),
                    quest: match report.step {
                        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => Some(id),
                        _ => None,
                    },
                }
            })
            .collect()
    }

    /// "Predicted 1:05:30 to level 10, 9 quests."
    pub fn summary_line(&self) -> String {
        self.summary()
    }

    /// A Markdown guide: numbered steps with where, when and the predicted level, in sections
    /// per level.
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# {} ({})\n", self.name, self.tag());
        let _ = writeln!(
            out,
            "{} Generated by WoWGuideMaker from {}.\n",
            self.summary(),
            self.dataset.meta.version
        );
        let mut level = 0;
        for row in self.rows() {
            if row.level != level {
                level = row.level;
                let _ = writeln!(out, "\n## Level {level}\n");
            }
            let _ = writeln!(
                out,
                "{}. {} — {} *({})*",
                row.number, row.text, row.place, row.time
            );
            if let Some(travel) = row.travel {
                let _ = writeln!(out, "   - {travel}");
            }
            if let Some(note) = row.on_the_way {
                let _ = writeln!(out, "   - {note}");
            }
        }
        out
    }

    /// The RestedXP guide file (Lua): each part's guide text in a `RXPGuides.RegisterGuide`
    /// call.
    pub fn restedxp(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "-- {}: generated by WoWGuideMaker. {}\n-- Data: {}.",
            clean(self.name),
            clean(&self.summary()),
            clean(&self.dataset.meta.version)
        );
        let _ = writeln!(
            out,
            "if UnitFactionGroup(\"player\") ~= \"{}\" then return end\n",
            self.faction()
        );
        for part in self.parts() {
            let _ = writeln!(out, "RXPGuides.RegisterGuide([=[");
            out.push_str(&part.text);
            let _ = writeln!(out, "]=])");
        }
        out
    }

    /// Each part as a string to paste into the WoWGuideMaker addon (`/wgm`, Import guide),
    /// which registers it with RestedXP: `WGM1G:` + base64 of the Deflate-compressed guide
    /// text. One string for a guide of up to `PART_STEPS` steps.
    pub fn game_strings(&self) -> Vec<String> {
        self.parts()
            .iter()
            .map(|part| encode_game_string(GUIDE_PREFIX, part.text.as_bytes()))
            .collect()
    }

    /// The steps of each part: the whole route when it has up to `PART_STEPS` steps; else
    /// parts of up to `PART_STEPS`, each ending at a level-up once it has `PART_MIN_STEPS`.
    fn part_ranges(&self) -> Vec<std::ops::Range<usize>> {
        let len = self.reports.len();
        let mut ranges = Vec::new();
        let mut start = 0;
        while len - start > PART_STEPS {
            let level_before = |index: usize| {
                index
                    .checked_sub(1)
                    .map_or(self.settings.start_level, |previous| {
                        self.reports[previous].level
                    })
            };
            // The step after the first level-up past the minimum, or the most a part takes.
            let end = (start + PART_MIN_STEPS..start + PART_STEPS)
                .find(|&index| self.reports[index].level > level_before(index))
                .map_or(start + PART_STEPS, |index| index + 1);
            ranges.push(start..end);
            start = end;
        }
        ranges.push(start..len);
        ranges
    }

    /// The RestedXP guides this guide makes: one, or a part per [`Guide::part_ranges`], each
    /// pointing to the next with `#next`.
    pub fn parts(&self) -> Vec<GuidePart> {
        let ranges = self.part_ranges();
        let of = ranges.len();
        let base = format!("{} {}", clean(self.name), clean(&self.tag()));
        let level_at = |index: usize| {
            index
                .checked_sub(1)
                .map_or(self.settings.start_level.max(1), |previous| {
                    self.reports[previous].level
                })
        };
        let named: Vec<(String, (u8, u8))> = ranges
            .iter()
            .enumerate()
            .map(|(index, range)| {
                let levels = (level_at(range.start), level_at(range.end));
                let name = if of == 1 {
                    base.clone()
                } else {
                    format!(
                        "{base}, part {}/{of} ({}-{})",
                        index + 1,
                        levels.0,
                        levels.1
                    )
                };
                (name, levels)
            })
            .collect();
        ranges
            .into_iter()
            .enumerate()
            .map(|(index, range)| {
                let (name, levels) = named[index].clone();
                let next = named.get(index + 1).map(|(next, _)| next.as_str());
                GuidePart {
                    text: self.guide_text(&name, next, range),
                    name,
                    levels,
                    number: index + 1,
                    of,
                }
            })
            .collect()
    }

    fn faction(&self) -> &'static str {
        match self.settings.race.faction() {
            Faction::Alliance => "Alliance",
            Faction::Horde => "Horde",
        }
    }

    /// The whole guide as one RestedXP guide text, whatever its length (see
    /// [`Guide::parts`] for what goes to RestedXP).
    pub fn restedxp_text(&self) -> String {
        let name = format!("{} {}", clean(self.name), clean(&self.tag()));
        self.guide_text(&name, None, 0..self.reports.len())
    }

    /// The guide text RestedXP parses, for the steps in `range`: headers and steps.
    fn guide_text(&self, name: &str, next: Option<&str>, range: std::ops::Range<usize>) -> String {
        let faction = self.faction();
        let mut out = String::new();
        let _ = writeln!(out, "#classic\n#forever\n<< {faction}");
        let _ = writeln!(out, "#group WoWGuideMaker");
        let _ = writeln!(out, "#name {name}");
        if let Some(next) = next {
            let _ = writeln!(out, "#next {next}");
        }
        let _ = writeln!(out, "#version {}", self.version);
        for (index, report) in self
            .reports
            .iter()
            .enumerate()
            .take(range.end)
            .skip(range.start)
        {
            let label = format!("wgm{}", index + 1);
            if !report.en_route.is_empty() {
                // Shown alongside the next step until it is done: kill these on the way.
                let _ = writeln!(out, "step");
                let _ = writeln!(out, "    #sticky");
                // Objectives these kills finish are left out of the step itself: then the
                // sticky stays until they are done, rather than ending with the step.
                let finished =
                    Self::en_route_objectives(report)
                        .into_iter()
                        .all(|(quest, objective)| {
                            self.finished_on_the_way(quest, index).contains(&objective)
                        });
                if !finished {
                    let _ = writeln!(out, "    #completewith {label}");
                }
                let _ = writeln!(
                    out,
                    "    >>Kill {} en route",
                    clean(&self.en_route_mobs(report))
                );
                for (quest, index) in Self::en_route_objectives(report) {
                    if let Some(objective) = self
                        .dataset
                        .quest(quest)
                        .and_then(|data| data.objectives.get(index))
                    {
                        let _ =
                            writeln!(out, "    {}", self.objective_line(quest, index, objective));
                    }
                }
            }
            // Flights and boats on the way: each its own step at the flight master or dock.
            for ride in &report.rides {
                let _ = writeln!(out, "step");
                match ride {
                    sim::Ride::Fly { from, to } => {
                        if let Some(node) = self.dataset.taxi_node(*from) {
                            let _ = writeln!(out, "    {}", self.goto(&node.position));
                        }
                        let _ = writeln!(
                            out,
                            "    .fly {} >>{}",
                            clean(&self.flight_point(*to)),
                            clean(&self.ride_text(ride))
                        );
                    }
                    sim::Ride::Transport { from, to, .. } => {
                        let _ = writeln!(out, "    {}", self.goto(from));
                        match self.dataset.zone_at(to) {
                            Some((zone, ..)) => {
                                let _ = writeln!(
                                    out,
                                    "    .zone {} >>{}",
                                    zone_name(&zone.name),
                                    clean(&self.ride_text(ride))
                                );
                            }
                            None => {
                                let _ = writeln!(out, "    >>{}", clean(&self.ride_text(ride)));
                            }
                        }
                    }
                }
            }
            let _ = writeln!(out, "step");
            if !report.en_route.is_empty() {
                let _ = writeln!(out, "    #label {label}");
            }
            if !report.waypoints.is_empty() {
                // Kills roam between camps: a waypoint loop, as RestedXP's own guides do.
                let _ = writeln!(out, "    #loop");
                let _ = writeln!(out, "    {},0", self.goto(&report.waypoints[0]));
                for waypoint in &report.waypoints {
                    let _ = writeln!(out, "    {},50,0", self.goto(waypoint));
                }
            } else if !matches!(report.step, Step::Hearth | Step::Abandon(_)) {
                let _ = writeln!(out, "    {}", self.goto(&report.position));
            }
            if let Some(needed) = self.level_gate(report) {
                let _ = writeln!(out, "    .xp {needed} >>Reach level {needed} first");
            }
            for line in self.rxp_lines(index) {
                let _ = writeln!(out, "    {line}");
            }
            let _ = writeln!(
                out,
                "    -- predicted: level {}, {}",
                report.level,
                clock(report.time)
            );
        }
        out
    }

    /// "v3", or the label when there is one.
    fn tag(&self) -> String {
        self.label
            .map_or_else(|| format!("v{}", self.version), str::to_owned)
    }

    /// A flight point's short name: "Thunder Bluff" for "Thunder Bluff, Mulgore".
    fn flight_point(&self, id: model::TaxiNodeId) -> String {
        self.dataset.taxi_node(id).map_or(id.0.to_string(), |node| {
            node.name
                .split(',')
                .next()
                .unwrap_or(&node.name)
                .trim()
                .to_owned()
        })
    }

    /// "Fly from Crossroads to Thunder Bluff", "Take the Grom'gol - Orgrimmar zeppelin".
    fn ride_text(&self, ride: &sim::Ride) -> String {
        match ride {
            sim::Ride::Fly { from, to } => format!(
                "Fly from {} to {}",
                self.flight_point(*from),
                self.flight_point(*to)
            ),
            sim::Ride::Transport { route, to, .. } => {
                let kind = self
                    .dataset
                    .transports
                    .iter()
                    .find(|transport| transport.route == *route)
                    .map_or("boat", |transport| match transport.kind {
                        model::TransportKind::Boat => "boat",
                        model::TransportKind::Zeppelin => "zeppelin",
                        model::TransportKind::Airship => "airship",
                    });
                match self.dataset.zone_at(to) {
                    Some((zone, ..)) => format!("Take the {kind} ({route}) to {}", zone.name),
                    None => format!("Take the {kind} ({route})"),
                }
            }
        }
    }

    /// Where a step happens: its position, or the camps visited in order when kills roamed
    /// ("Mulgore 39.1, 68.7 → 41.0, 70.2").
    fn places(&self, report: &StepReport) -> String {
        if report.waypoints.is_empty() {
            return self.place(&report.position);
        }
        let mut zone = None;
        let mut parts = Vec::new();
        for waypoint in &report.waypoints {
            match self.dataset.zone_at(waypoint) {
                Some((found, x, y)) => {
                    if zone != Some(found.id) {
                        parts.push(format!("{} {x:.1}, {y:.1}", found.name));
                        zone = Some(found.id);
                    } else {
                        parts.push(format!("{x:.1}, {y:.1}"));
                    }
                }
                None => parts.push(self.place(waypoint)),
            }
        }
        parts.join(" → ")
    }

    fn goto(&self, position: &Position) -> String {
        match self.dataset.zone_at(position) {
            Some((zone, x, y)) => format!(".goto {},{x:.2},{y:.2}", zone_name(&zone.name)),
            None => "-- (no zone map for this position)".to_owned(),
        }
    }

    fn rxp_lines(&self, index: usize) -> Vec<String> {
        let step = &self.reports[index].step;
        match step {
            Step::Accept(id) => {
                let accept = format!(
                    ".accept {} >>Accept {}{}",
                    id.0,
                    clean(&self.quest_name(*id)),
                    self.timed(*id)
                );
                match self.start_item(*id) {
                    // Get the item, then use it: that opens the quest to accept.
                    Some(item) => vec![
                        format!(
                            ".collect {},1,{} >>Get {}{}",
                            item.id.0,
                            id.0,
                            clean(&item.name),
                            self.item_source(item, None)
                                .map(|source| format!(" ({})", clean(&source)))
                                .unwrap_or_default()
                        ),
                        format!(
                            ".use {} >>Use {} to start the quest",
                            item.id.0,
                            clean(&item.name)
                        ),
                        accept,
                    ],
                    None => vec![accept],
                }
            }
            Step::Complete(id) => self
                .dataset
                .quest(*id)
                .map(|quest| {
                    let done = self.done_on_the_way(index);
                    let mut lines: Vec<String> = quest
                        .objectives
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| !done.contains(index))
                        .map(|(index, objective)| self.objective_line(*id, index, objective))
                        .collect();
                    // Items used on creatures (a Taming Rod): a button for the item, and the
                    // creature to target.
                    for objective in &quest.objectives {
                        if let Objective::UseOn { npc, item, .. } = objective {
                            lines.push(format!(".target {}", clean(&self.npc_name(*npc))));
                            if let Some(item) = item {
                                lines.push(format!(
                                    ".use {} >>{}",
                                    item.0,
                                    clean(&self.objective_text(objective))
                                ));
                            }
                        }
                    }
                    lines
                })
                .unwrap_or_default(),
            Step::TurnIn(id) => {
                let mut lines = vec![format!(
                    ".turnin {} >>Turn in {}",
                    id.0,
                    clean(&self.quest_name(*id))
                )];
                if let Some(book) = self.book(*id) {
                    lines.push(format!(
                        ">>Choose {}, then use it to learn {}",
                        clean(&book.name),
                        book.profession.name()
                    ));
                    lines.push(format!(".use {} >>Use {}", book.item.0, clean(&book.name)));
                }
                lines
            }
            Step::SetHearth(npc) => vec![format!(
                ".home >>Set your Hearthstone with {}",
                clean(
                    &self
                        .dataset
                        .npc(*npc)
                        .map_or(npc.to_string(), |npc| npc.name.clone())
                )
            )],
            Step::Hearth => vec![format!(".hs >>{}", clean(&self.hearth_text(index)))],
            Step::GoTo(_) => Vec::new(),
            Step::Learn(npc) => vec![
                format!(".target {}", clean(&self.npc_name(*npc))),
                format!(".trainer >>Learn {}", clean(&self.learned_at(*npc))),
            ],
            Step::Train(npc) => vec![
                format!(".target {}", clean(&self.npc_name(*npc))),
                ".trainer >>Train your class spells".to_owned(),
            ],
            Step::FlightPath(npc) => {
                let point = clean(&self.flight_point_name(*npc));
                vec![
                    format!(".target {}", clean(&self.npc_name(*npc))),
                    format!(".fp {point} >>Get the {point} flight path"),
                ]
            }
            Step::Abandon(id) => vec![format!(
                ".abandon {} >>Abandon {}",
                id.0,
                clean(&self.quest_name(*id))
            )],
        }
    }
}

/// Keep text from breaking the guide syntax: no long-string ends, comment markers or newlines,
/// however many of them there are in a row.
fn clean(text: &str) -> String {
    let mut text = text.replace(['\n', '\r'], " ");
    while text.contains("]=]") || text.contains("--") {
        text = text.replace("]=]", "] = ]").replace("--", "-");
    }
    text
}

/// A zone name for `.goto` and `.zone`, whose arguments are separated by commas.
fn zone_name(name: &str) -> String {
    clean(name).replace(',', "")
}

/// The `.toc` for a small addon that loads a RestedXP guide file.
pub fn restedxp_toc(title: &str, guide_file: &str) -> String {
    format!(
        "## Interface: 16001\n\
         ## Title: {}\n\
         ## Notes: Leveling guide generated by WoWGuideMaker. Needs RestedXP.\n\
         ## Dependencies: RXPGuides\n\
         \n\
         {guide_file}\n",
        clean(title)
    )
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Race;
    use sim::Simulator;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use super::*;

    fn route() -> (Dataset, Settings, Vec<StepReport>) {
        let data = model::fixture::thornvale();
        let settings = Settings {
            race: Race::Human,
            class: Class::Warrior,
            group_size: 1,
            flights: FlightAccess::All,
            start: Position::new(MapId(0), 400.0, 400.0),
            start_level: 1,
            rested: 0,
            professions: Default::default(),
            materials_on_hand: Default::default(),
        };
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90001)),
                    Step::TurnIn(QuestId(90001)),
                    Step::Accept(QuestId(90002)),
                    Step::Complete(QuestId(90002)),
                    Step::TurnIn(QuestId(90002)),
                ])
                .expect("route runs")
                .1
        };
        (data, settings, reports)
    }

    #[test]
    fn flights_are_steps_of_their_own() {
        let data = model::fixture::thornvale();
        let settings = Settings {
            start: Position::new(MapId(0), 1400.0, 300.0),
            start_level: 5,
            ..route().1
        };
        let world = World::new(&data);
        // Shipment to Highport: picked up in Brookmere, handed in at Highport.
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::Accept(QuestId(90014)), Step::TurnIn(QuestId(90014))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Flight test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        assert!(
            guide
                .markdown()
                .contains("   - Getting there: Fly from Brookmere to Highport"),
            "{}",
            guide.markdown()
        );
        let lua = guide.restedxp_text();
        let fly = lua
            .find(".fly Highport >>Fly from Brookmere to Highport")
            .expect("a flight step");
        let turn_in = lua.find(".turnin 90014").expect("the turn-in");
        assert!(fly < turn_in, "{lua}");
        assert!(
            lua[..fly].ends_with("step\n    .goto Thornvale,69.00,28.00\n    "),
            "{lua}"
        );
    }

    #[test]
    fn taming_shows_the_rod_and_the_beast() {
        let data = model::fixture::thornvale();
        let settings = Settings {
            class: Class::Hunter,
            start_level: 5,
            ..route().1
        };
        let world = World::new(&data);
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::Accept(QuestId(90025)), Step::Complete(QuestId(90025))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Taming test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        assert!(
            guide
                .markdown()
                .contains("Do **Taming the Wolf**: Use Taming Rod on Young Wolf (x1)")
        );
        let lua = guide.restedxp_text();
        assert!(lua.contains(".target Young Wolf"), "{lua}");
        assert!(
            lua.contains(".use 90314 >>Use Taming Rod on Young Wolf (x1)"),
            "{lua}"
        );
        assert!(!lua.contains("Kill Young Wolf"), "{lua}");
    }

    #[test]
    fn markdown_lists_steps_with_places() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "Thornvale test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let text = guide.markdown();
        assert!(text.starts_with("# Thornvale test"));
        assert!(text.contains("1. Accept **Welcome to Thornvale** — Thornvale 20.0, 40.0"));
        assert!(text.contains("Do **Wolves at the Fence**: Kill Young Wolf (x8)"));
        assert!(text.contains("## Level 2"));
    }

    #[test]
    fn restedxp_guide_has_headers_and_steps() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "1-2 Thornvale",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let lua = guide.restedxp();
        assert!(lua.contains("RXPGuides.RegisterGuide([=["));
        assert!(lua.contains("#name 1-2 Thornvale v1"));
        assert_eq!(version_of(&lua), Some(1));
        assert!(lua.contains("#group WoWGuideMaker"));
        assert!(lua.contains("<< Alliance"));
        assert!(lua.contains(".goto Thornvale,20.00,40.00"));
        assert!(lua.contains(".accept 90001 >>Accept Welcome to Thornvale"));
        assert!(lua.contains(".complete 90002,1 --Kill Young Wolf (x8)"));
        assert!(lua.contains(".turnin 90002 >>Turn in Wolves at the Fence"));
        assert!(lua.trim_end().ends_with("]=])"));
        assert_eq!(lua.matches("\nstep\n").count(), reports.len());
    }

    /// Accepts the wolf quest, then walks through the wolf den on the way to the farm.
    fn route_through_wolves() -> (Dataset, Settings, Vec<StepReport>) {
        let (data, settings, _) = route();
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90001)),
                    Step::TurnIn(QuestId(90001)),
                    Step::Accept(QuestId(90002)),
                    Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
                    Step::Complete(QuestId(90002)),
                ])
                .expect("route runs")
                .1
        };
        (data, settings, reports)
    }

    #[test]
    fn kills_on_the_way_are_shown() {
        let (data, settings, reports) = route_through_wolves();
        let kills = reports[3]
            .en_route
            .first()
            .expect("wolves on the way")
            .kills;
        let guide = Guide {
            dataset: &data,
            name: "Thornvale test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let text = guide.markdown();
        assert!(
            text.contains(&format!(
                "   - On the way, kill Young Wolf (x{kills}) for **Wolves at the Fence**"
            )),
            "{text}"
        );
        let lua = guide.restedxp();
        let sticky = format!(
            "step\n    #sticky\n    #completewith wgm4\n    >>Kill Young Wolf (x{kills}) en \
             route\n    .complete 90002,1 --Kill Young Wolf (x8)\nstep\n    #label wgm4\n"
        );
        assert!(lua.contains(&sticky), "{lua}");
        assert_eq!(lua.matches("\nstep\n").count(), reports.len() + 1);
    }

    #[test]
    fn spells_to_cast_are_named_by_the_quest_text_once() {
        let (data, mut settings, _) = route();
        settings.race = Race::NightElf;
        let rite = QuestId(90026);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Accept(rite), Step::Complete(rite), Step::TurnIn(rite)])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Rite",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let text = guide.markdown();
        assert!(
            text.contains("Do **Moonlit Rite**: Cast Elune's Light and Shadowmeld — "),
            "{text}"
        );
        let lua = guide.restedxp();
        assert!(
            lua.contains(".complete 90026,1 --Cast Elune's Light and Shadowmeld\n"),
            "{lua}"
        );
        assert!(lua.contains(".complete 90026,2 --"), "{lua}");
    }

    #[test]
    fn objectives_finished_on_the_way_are_left_to_the_sticky() {
        let (data, settings, mut reports) = route_through_wolves();
        // All 8 wolves on the way: the quest's own step has nothing left to kill.
        reports[3].en_route.truncate(1);
        reports[3].en_route[0].kills = 8;
        reports[4].en_route.clear();
        let guide = Guide {
            dataset: &data,
            name: "Thornvale test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let lua = guide.restedxp();
        // The sticky stays until the wolves are done, not just until its step is.
        let sticky = "step\n    #sticky\n    >>Kill Young Wolf (x8) en route\n    .complete \
                      90002,1 --Kill Young Wolf (x8)\nstep\n";
        assert!(lua.contains(sticky), "{lua}");
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
        let text = guide.markdown();
        assert!(
            text.contains("Finish **Wolves at the Fence** on the way"),
            "{text}"
        );
    }

    #[test]
    fn accepts_at_the_minimum_level_are_gated() {
        let (data, mut settings, _) = route();
        settings.start_level = 3;
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            // Word from Brookmere needs level 3: exactly the character's level.
            simulator
                .run(&[Step::Accept(QuestId(90015))])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Gate",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        assert!(
            guide
                .markdown()
                .contains("Accept **Word from Brookmere** (needs level 3)")
        );
        assert!(guide.restedxp().contains(
            "    .xp 3 >>Reach level 3 first
    .accept 90015"
        ));
    }

    #[test]
    fn a_hearth_says_where_to_and_how_to_get_there_without_it() {
        let (data, settings, _) = route();
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::SetHearth(model::NpcId(90108)),
                    Step::GoTo(Position::new(MapId(0), 400.0, 400.0)),
                    Step::Hearth,
                ])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Hearth",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let text = guide.markdown();
        assert!(text.contains("Hearth to **Innkeeper Bess"), "{text}");
        assert!(
            text.contains(". On cooldown? Run there instead (about "),
            "{text}"
        );
        let lua = guide.restedxp();
        assert!(lua.contains(".hs >>Hearth to Innkeeper Bess"), "{lua}");
        assert!(
            lua.contains("On cooldown? Run there instead (about "),
            "{lua}"
        );
    }

    #[test]
    fn long_guides_go_to_restedxp_in_linked_parts() {
        let (data, settings, reports) = route();
        // 600 steps, a level every 60: parts end at a level-up once they have 150 steps, and
        // the last 239 fit in one.
        let long: Vec<StepReport> = (0..600)
            .map(|index| {
                let mut report = reports[index % reports.len()].clone();
                report.level = 1 + u8::try_from(index / 60).expect("small");
                report
            })
            .collect();
        let guide = Guide {
            dataset: &data,
            name: "1-11 Thornvale",
            settings: &settings,
            reports: &long,
            version: 2,
            label: None,
        };
        let parts = guide.parts();
        assert_eq!(
            parts.iter().map(|part| part.levels).collect::<Vec<_>>(),
            [(1, 4), (4, 7), (7, 10)]
        );
        assert!(parts.iter().all(|part| part.of == 3));
        assert_eq!(parts[1].name, "1-11 Thornvale v2, part 2/3 (4-7)");
        // Each part names the next; the last names none.
        assert!(
            parts[0]
                .text
                .contains("#next 1-11 Thornvale v2, part 2/3 (4-7)\n")
        );
        assert!(!parts[2].text.contains("#next"));
        for part in &parts {
            let steps = part.text.matches("-- predicted:").count();
            assert!(steps <= PART_STEPS, "{steps}");
            assert!(part.text.contains(&format!("#name {}\n", part.name)));
        }
        // The file registers each part; each part has its own string.
        assert_eq!(
            guide
                .restedxp()
                .matches("RXPGuides.RegisterGuide([=[")
                .count(),
            3
        );
        let strings = guide.game_strings();
        assert_eq!(strings.len(), 3);
        let decoded = decode_game_string(GUIDE_PREFIX, &strings[2]).expect("decodes");
        assert_eq!(String::from_utf8(decoded).expect("UTF-8"), parts[2].text);
        // Every step is in exactly one part.
        let route_steps: usize = parts
            .iter()
            .map(|part| part.text.matches("-- predicted:").count())
            .sum();
        assert_eq!(route_steps, 600);
    }

    #[test]
    fn guide_strings_round_trip() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "1-2 Thornvale",
            settings: &settings,
            reports: &reports,
            version: 3,
            label: None,
        };
        let strings = guide.game_strings();
        assert_eq!(strings.len(), 1, "a short guide is one part");
        let string = &strings[0];
        assert!(string.starts_with(GUIDE_PREFIX));
        let text = String::from_utf8(decode_game_string(GUIDE_PREFIX, string).expect("decodes"))
            .expect("UTF-8");
        assert_eq!(text, guide.restedxp_text());
        assert!(text.contains("#name 1-2 Thornvale v3"));
        assert!(
            guide.restedxp().contains(&text),
            "the file wraps the same text"
        );
        assert_eq!(decode_game_string(GUIDE_PREFIX, "WGM1S:abc"), None);
    }

    #[test]
    fn toc_depends_on_restedxp() {
        let toc = restedxp_toc("WoWGuideMaker Guides", "Guide.lua");
        assert!(toc.contains("## Dependencies: RXPGuides"));
        assert!(toc.ends_with("Guide.lua\n"));
    }

    #[test]
    fn the_guide_file_is_valid_lua() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "1-2 Thornvale",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let lua = guide.restedxp();
        assert!(full_moon::parse(&lua).is_ok(), "{lua}");
    }

    #[test]
    fn item_started_quests_say_where_the_item_is() {
        let data = model::fixture::thornvale();
        let settings = Settings {
            race: Race::Human,
            class: Class::Warrior,
            group_size: 1,
            flights: FlightAccess::All,
            start: Position::new(MapId(0), 1400.0, 300.0),
            start_level: 5,
            rested: 0,
            professions: Default::default(),
            materials_on_hand: Default::default(),
        };
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Accept(QuestId(90019))])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Plans",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let markdown = guide.markdown();
        assert!(
            markdown.contains("Get **Folded Plans** (dropped by Ashgrove Bandit) and use it to accept **Mysterious Plans**"),
            "{markdown}"
        );
        let lua = guide.restedxp();
        let item = data
            .quest(QuestId(90019))
            .and_then(|quest| quest.starts.first().copied());
        let Some(Endpoint::Item(item)) = item else {
            panic!("Mysterious Plans starts from an item");
        };
        assert!(
            lua.contains(&format!(".collect {},1,90019 >>Get Folded Plans", item.0)),
            "{lua}"
        );
        assert!(lua.contains(&format!(
            ".use {} >>Use Folded Plans to start the quest",
            item.0
        )));
        assert!(lua.contains(".accept 90019"));
    }

    #[test]
    fn added_objectives_get_their_own_checks() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "Camping",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
        };
        let skill = Objective::Skill {
            profession: model::Profession::Fishing,
            level: 20,
        };
        assert_eq!(
            guide.objective_line(QuestId(1), 1, &skill),
            ".skill fishing,20 >>Raise Fishing to 20"
        );
        let cloth = Objective::Collect {
            item: model::ItemId(90301),
            count: model::Sourced::new(19, model::Source::Manual),
            materials_for: Some(model::Profession::FirstAid),
        };
        assert!(
            guide
                .objective_line(QuestId(1), 2, &cloth)
                .starts_with(".collect 90301,19 >>Collect")
        );
        let kill = Objective::Kill {
            npc: model::NpcId(90120),
            count: model::Sourced::new(8, model::Source::Fixture),
        };
        assert_eq!(
            guide.objective_line(QuestId(1), 0, &kill),
            ".complete 1,1 --Kill Young Wolf (x8)"
        );
    }

    #[test]
    fn clean_keeps_guide_syntax_intact() {
        assert_eq!(clean("A -- b\nc"), "A - b c");
        assert_eq!(clean("x]=]y"), "x] = ]y");
        assert_eq!(clean("a---b"), "a-b", "runs of dashes too");
        assert_eq!(clean("]=]=]"), "] = ] = ]");
        assert_eq!(
            zone_name("Hillsbrad, the Foothills"),
            "Hillsbrad the Foothills"
        );
        assert!(!restedxp_toc("Name\n## Evil: 1", "Guide.lua").contains("\n## Evil"));
    }
}
