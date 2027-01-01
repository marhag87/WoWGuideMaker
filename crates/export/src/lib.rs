//! Guide output from a simulated route: a readable Markdown guide, and a RestedXP guide addon.
//!
//! The RestedXP format follows the RXPGuides source (github.com/RestedXP/RXPGuides): a guide is
//! one `RXPGuides.RegisterGuide([=[...]=])` call with `#name`/`#group` headers and `step` blocks
//! of `.goto`, `.accept`, `.complete`, `.turnin`, `.home`, `.hs` lines. Mobs killed on the way
//! become a `#sticky` step that stays up until the step it belongs to is done, as in RestedXP's
//! own guides. **Not yet tested in game.** Pure; builds for `wasm32-unknown-unknown`.

mod journey;
mod map;
pub mod zip;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;

pub use exchange::GUIDE_PREFIX;
pub use exchange::decode_game_string;
pub use exchange::encode_game_string;
pub use journey::Journey;
pub use journey::JourneyParts;
pub use journey::MeetingRow;
pub use journey::Together;
pub use map::GuideMap;
pub use map::LegKind;
pub use map::MapLeg;
pub use map::MapStep;
pub use map::MapZone;
pub use map::MarkKind;
use model::Class;
use model::Dataset;
use model::DungeonId;
use model::Endpoint;
use model::Faction;
use model::FactionId;
use model::ItemId;
use model::ItemSource;
use model::NpcId;
use model::Objective;
use model::Position;
use model::QuestId;
use model::Standing;
use serde::Deserialize;
use serde::Serialize;
use sim::Settings;
use sim::Step;
use sim::StepReport;
use sim::WorkArea;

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
    /// Where to finish what kills on the way were expected to do, for when they didn't.
    #[serde(default)]
    pub rest: Option<String>,
    /// Flights and boats to take on the way, when there are any.
    pub travel: Option<String>,
    /// The quest the step is about, if any (for skipping it).
    pub quest: Option<QuestId>,
    /// What the step does with `quest`, for finding its steps.
    #[serde(default)]
    pub doing: Option<Doing>,
    /// The characters the step is for, by their place in the group: those taking part (going
    /// somewhere and the hearthstone are everyone's). Alone: `[0]`.
    #[serde(default)]
    pub members: Vec<usize>,
    /// Each character's level after the step, by their place in the group.
    #[serde(default)]
    pub levels: Vec<u8>,
    /// What kind of quest the step is about, for tags beside it: a dungeon's, a class's.
    #[serde(default)]
    pub tags: Vec<Tag>,
}

/// What kind of quest a step is about, shown as a tag on the step and its mark on the map (the
/// player: "Tags on the steps & map for dungeon and class quests").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tag {
    /// One of a dungeon's quests, the ones the Plan tab lists under it (QuestieDB sorts them
    /// there), or the dungeon's run, or getting the item a boss there is summoned with: the
    /// dungeon's name.
    Dungeon(String),
    /// A quest only some classes can take: a tag for each class among those taking part that
    /// may.
    Class(Class),
}

/// What a step does with its quest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doing {
    Accept,
    Complete,
    TurnIn,
}

impl Doing {
    /// As the steps say it: "Accept", "Do", "Turn in".
    pub fn verb(self) -> &'static str {
        match self {
            Self::Accept => "Accept",
            Self::Complete => "Do",
            Self::TurnIn => "Turn in",
        }
    }
}

/// Everything a guide is made from. For a group, the route is everyone's, and the RestedXP
/// guide is `member`'s (see [`Guide::for_member`]); the Markdown guide is the whole group's.
#[derive(Debug, Clone, Copy)]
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
    /// The character whose RestedXP guide this is, by its place in the settings: 0, the main,
    /// for a solo guide.
    pub member: usize,
    /// What the guide is for when it isn't leveling: "Wailing Caverns". A group's RestedXP
    /// guide is named for it in place of its levels.
    pub title: Option<&'a Title>,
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
    /// Its `#name`: the guide's, with "part 3/11 (14-17)" after it when there are parts; in
    /// a group, short ("Paladin & Mage 14-17 v1 (3/11)", see `Naming`).
    pub name: String,
    /// The character level it starts at and ends at.
    pub levels: (u8, u8),
    /// From 1, of `of`.
    pub number: usize,
    pub of: usize,
    /// The route's steps in it (a group's one guide writes a step that differs once per
    /// character, so its text has more).
    pub steps: usize,
    /// The guide text RestedXP parses: headers and steps.
    pub text: String,
}

impl GuidePart {
    /// The part as a string for the WoWGuideMaker addon's Import guide box: see
    /// [`Guide::game_strings`].
    pub fn game_string(&self) -> String {
        encode_game_string(GUIDE_PREFIX, self.text.as_bytes())
    }

    /// The same part with `line` (see [`set_line`]) as its set line.
    /// The part with `plan` (see [`signed`]) after its set line's fields, in place of any it
    /// had.
    pub(crate) fn with_plan(mut self, plan: &str) -> Self {
        self.text = with_plan(&self.text, plan);
        self
    }

    pub(crate) fn with_set(mut self, line: &str) -> Self {
        let mut text = String::with_capacity(self.text.len() + line.len());
        for each in self.text.split_inclusive('\n') {
            if each.starts_with(SET_PREFIX) {
                text.push_str(SET_PREFIX);
                text.push_str(line);
                text.push('\n');
            } else {
                text.push_str(each);
            }
        }
        self.text = text;
        self
    }
}

/// Starts the comment line that tells the WoWGuideMaker addon which guide a part belongs to,
/// and what all its parts are, so it can show them and keep one guide's parts together.
pub const SET_PREFIX: &str = "-- WoWGuideMaker set: ";

/// Starts the comment line that lists the quests a guide was planned without ("-- WoWGuideMaker
/// skipped: 5621 90017"): the web app writes it into the guides it makes, and the addon hands
/// it back with the character string, so a page that lost its skipped quests gets them back
/// (the player: "Save skipped quests in exports so we don't have to reenter them if we reset
/// the web").
pub const SKIP_PREFIX: &str = "-- WoWGuideMaker skipped: ";

/// The skip line for quests `skip` (see [`SKIP_PREFIX`]), without its newline; `None` when no
/// quest is skipped.
pub fn skip_line(skip: &BTreeSet<QuestId>) -> Option<String> {
    if skip.is_empty() {
        return None;
    }
    let ids: Vec<String> = skip.iter().map(|id| id.0.to_string()).collect();
    Some(format!("{SKIP_PREFIX}{}", ids.join(" ")))
}

/// Tags each step of a group's guide with its place in the plan: the seconds of the plan done
/// together before it and once it's done (`#wgmstep 1534 2134`), the steps someone does alone
/// left out (they take none), so a character waiting for another's errand is where the plan
/// has it. RestedXP keeps any `#tag` line on the step (`step.wgmstep`, the rest of the line),
/// and the addon tells the party where it is from it, to warn when the characters drift apart
/// (the player: "lets give a warning if we're not on the same steps as well, with some
/// leeway"). The end is there so one who just finished a long step isn't called that step's
/// length ahead of one finishing it (the player: "The warning can trigger instantly if a step
/// has long travel next").
pub const STEP_TAG: &str = "#wgmstep";

/// `parts` with the plan's fingerprint (`Guide::plan_fingerprint`) after each set line's
/// fields (" | 3f9a…", see [`set_line`]): the same in every part of one plan, for every
/// character, and different for any other plan, so the addon can warn when a group's
/// characters follow different guides (the player: "The mage was running an old version").
pub(crate) fn signed(parts: Vec<GuidePart>, plan: &str) -> Vec<GuidePart> {
    parts.into_iter().map(|part| part.with_plan(plan)).collect()
}

/// `text` with `plan` after its set line's fields, in place of any it had.
fn with_plan(text: &str, plan: &str) -> String {
    let mut out = String::with_capacity(text.len() + plan.len() + 3);
    for each in text.split_inclusive('\n') {
        if let Some(fields) = each.strip_prefix(SET_PREFIX) {
            let fields: Vec<&str> = fields.trim_end().split(" | ").take(4).collect();
            out.push_str(SET_PREFIX);
            out.push_str(&fields.join(" | "));
            out.push_str(" | ");
            out.push_str(plan);
            out.push('\n');
        } else {
            out.push_str(each);
        }
    }
    out
}

/// A plan's fingerprint: 64-bit FNV-1a of `texts`, in hexadecimal.
pub(crate) fn fingerprint<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for text in texts {
        for byte in text.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// A set line's text after [`SET_PREFIX`]: the guide's name and tag, this part's label and
/// every part's, in order. "Tauren Hunter 1-60 | b9d50ff | 18-24 | 1-12; 12-18; 18-24; ...";
/// a split group's labels say which are alone ("alone 1-10; together 10-12"). [`signed`] puts
/// the plan's fingerprint after them.
pub(crate) fn set_line(name: &str, tag: &str, label: &str, labels: &[String]) -> String {
    format!(
        "{} | {} | {label} | {}",
        clean(name).replace('|', "/"),
        clean(tag).replace('|', "/"),
        labels.join("; ")
    )
}

/// What guides call a character of a group: its class, or race and class when another shares
/// its class ("Orc Rogue"), or the class and a number when they are copies ("Rogue 2").
pub fn member_label(settings: &Settings, index: usize) -> String {
    let members = &settings.members;
    let Some(member) = members.get(index) else {
        return format!("Character {}", index + 1);
    };
    let class = member.class.name();
    if members
        .iter()
        .filter(|other| other.class == member.class)
        .count()
        == 1
    {
        return class.to_owned();
    }
    let same = |other: &&sim::Member| other.class == member.class && other.race == member.race;
    if members.iter().filter(same).count() == 1 {
        return format!("{} {class}", member.race.name());
    }
    let number = members[..=index].iter().filter(same).count();
    format!("{class} {number}")
}

/// What a guide that isn't leveling is for ([`Guide::title`]): its dungeons, by name and how
/// many.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title {
    /// "Wailing Caverns and Razorfen Kraul" ([`dungeons_name`]).
    pub name: String,
    pub dungeons: usize,
}

impl Title {
    /// A guide for these dungeons alone, lowest first.
    pub fn of_dungeons(dungeons: &[&model::Dungeon]) -> Self {
        Title {
            name: dungeons_name(dungeons),
            dungeons: dungeons.len(),
        }
    }
}

/// About how many characters a line of RestedXP's header holds. Its box is 35 pixels high in
/// an 11-point font: two lines, the part's display name over the plan's. At the player's
/// window width a line broke after 32 to 35 characters (2026-12-12: "Paladin & Mage: City of
/// Dalaran," on the first).
const HEADER_LINE: usize = 32;

/// What a guide for dungeons alone is for (`Guide::title`): "Wailing Caverns", "Wailing
/// Caverns and Razorfen Kraul", or wings of one, "Scarlet Monastery: Graveyard and Library".
/// No "now" after it (the player: "Remove now from the texts, it's a vibe not a descriptor").
pub fn dungeons_name(dungeons: &[&model::Dungeon]) -> String {
    if dungeons.len() > 1
        && let Some(prefix) = shared_name(dungeons)
    {
        let wings: Vec<&str> = dungeons
            .iter()
            .filter_map(|dungeon| dungeon.name.split_once(" - ").map(|(_, wing)| wing))
            .collect();
        return format!("{prefix}: {}", listed(&wings, "and"));
    }
    let names: Vec<&str> = dungeons
        .iter()
        .map(|dungeon| dungeon.name.as_str())
        .collect();
    listed(&names, "and")
}

/// "A", "A and B", "A, B and C" (or another `word`).
pub fn listed(items: &[&str], word: &str) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} {word} {last}", first.join(", ")),
    }
}

/// The name wings of one dungeon share, before " - " ("Dire Maul" for "Dire Maul - East" and
/// "Dire Maul - West"), when every one of them has it.
fn shared_name(dungeons: &[&model::Dungeon]) -> Option<String> {
    let mut prefixes = dungeons
        .iter()
        .map(|dungeon| dungeon.name.split_once(" - ").map(|(prefix, _)| prefix));
    let first = prefixes.next()??;
    prefixes
        .all(|prefix| prefix == Some(first))
        .then(|| first.to_owned())
}

/// " (x10)" after what a step counts, nothing for one (the player, of "Kill Forest Moss
/// Creeper (x1) and Gray Bear (x1) en route": "I don't like the (x1), remove it").
fn times(count: u32) -> String {
    if count > 1 {
        format!(" (x{count})")
    } else {
        String::new()
    }
}

/// The name of a group's per-character file: `guide-string` becomes `guide-string-rogue`
/// (alone, it stays as it is).
pub fn member_file(settings: &Settings, index: usize, stem: &str) -> String {
    if settings.members.len() == 1 {
        stem.to_owned()
    } else {
        format!(
            "{stem}-{}",
            member_label(settings, index)
                .to_lowercase()
                .replace(' ', "-")
        )
    }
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
    /// The same guide for another character of the group.
    pub fn for_member(&self, member: usize) -> Self {
        Self { member, ..*self }
    }

    /// How many characters the route is for.
    pub fn group_size(&self) -> usize {
        self.settings.members.len()
    }

    /// What guides call a character of the group: see [`member_label`].
    pub fn member_label(&self, index: usize) -> String {
        member_label(self.settings, index)
    }

    /// Whether a step is this guide's character's: steps are everyone's when nobody is left
    /// out.
    fn is_mine(&self, report: &StepReport) -> bool {
        report
            .members
            .get(self.member)
            .is_none_or(|member| member.took_part)
    }

    /// The characters a step is for, by their place in the group (see [`Row::members`]).
    pub(crate) fn members_of(&self, report: &StepReport) -> Vec<usize> {
        if report.members.is_empty() {
            return (0..self.group_size()).collect();
        }
        report
            .members
            .iter()
            .enumerate()
            .filter(|(_, member)| member.took_part)
            .map(|(index, _)| index)
            .collect()
    }

    /// Each character's level after a step, by their place in the group.
    fn levels_after(&self, report: &StepReport) -> Vec<u8> {
        if report.members.is_empty() {
            return vec![report.level; self.group_size()];
        }
        report.members.iter().map(|member| member.level).collect()
    }

    /// Who a step is for, when it isn't everyone: "Rogue".
    fn only(&self, report: &StepReport) -> Option<String> {
        if report.members.iter().all(|member| member.took_part) {
            return None;
        }
        let who: Vec<String> = report
            .members
            .iter()
            .enumerate()
            .filter(|(_, member)| member.took_part)
            .map(|(index, _)| self.member_label(index))
            .collect();
        Some(who.join(" and "))
    }

    /// This guide's character's level after a step.
    fn level_after(&self, report: &StepReport) -> u8 {
        report
            .members
            .get(self.member)
            .map_or(report.level, |member| member.level)
    }

    /// This guide's character's level before the route.
    fn start_level(&self) -> u8 {
        self.settings
            .members
            .get(self.member)
            .map_or(self.settings.main().start_level, |member| {
                member.start_level
            })
    }

    /// Quests only others in the group do: somebody else accepts, works or hands them in, and
    /// this guide's character never does.
    fn others_quests(&self) -> BTreeSet<QuestId> {
        let mut mine = BTreeSet::new();
        let mut others = BTreeSet::new();
        for report in self.reports {
            let (Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) | Step::Abandon(id)) =
                *report.step.inner()
            else {
                continue;
            };
            if self.is_mine(report) {
                mine.insert(id);
            } else {
                others.insert(id);
            }
        }
        others.difference(&mine).copied().collect()
    }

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
        let Step::Accept(id) = *report.step.inner() else {
            return None;
        };
        let needed = self.dataset.quest(id)?.min_level;
        (needed > 1 && needed >= self.level_after(report)).then_some(needed)
    }

    /// " (timed: 10 min, go straight there)" for timed quests.
    fn timed(&self, id: QuestId) -> String {
        self.dataset
            .quest(id)
            .and_then(|quest| quest.time_limit)
            .map(|limit| format!(" (timed: {:.0} min, go straight there)", limit.value / 60.0))
            .unwrap_or_default()
    }

    fn npc_name(&self, id: model::NpcId) -> String {
        self.dataset
            .npc(id)
            .map_or(id.to_string(), |npc| npc.name.clone())
    }

    /// The standing that lets one through the faction's walls (Timbermaw Hold's tunnels from
    /// Unfriendly), and its name.
    fn gate(&self, faction: FactionId) -> Option<(Standing, String)> {
        let standing = self
            .dataset
            .navigation
            .iter()
            .flat_map(|graph| graph.door_passes())
            .filter_map(|pass| match pass {
                model::Pass::Standing(of, standing) if of == faction => Some(standing),
                _ => None,
            })
            .min()?;
        let name = self
            .dataset
            .reputations
            .iter()
            .find(|reputation| reputation.faction == faction)
            .map_or(faction.to_string(), |reputation| reputation.name.clone());
        Some((standing, name))
    }

    /// "Kill **Deadwood Den Watcher** until Unfriendly with **Timbermaw Hold** (about 4), to go
    /// through its tunnels" ([`Step::Earn`]).
    fn earn_text(&self, npc: NpcId, faction: FactionId, index: usize) -> String {
        let (standing, name) = self.gate(faction).map_or(
            (String::from("high enough"), faction.to_string()),
            |(standing, name)| (standing.name().to_owned(), name),
        );
        let kills = self.reports[index].kills;
        let about = if kills > 0 {
            format!(" (about {kills})")
        } else {
            String::new()
        };
        format!(
            "Kill **{}** until {standing} with **{name}**{about}, to go through its tunnels",
            self.npc_name(npc)
        )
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

    /// A step that goes round two places or more for its quest, people to talk to or spots
    /// to reach: each objective with where the group does it, in the order the simulator went
    /// round (`sim::visit_order`, from where the step started).
    fn visits(&self, index: usize) -> Option<(QuestId, Vec<(usize, Position)>)> {
        let Step::Complete(id) = *self.reports.get(index)?.step.inner() else {
            return None;
        };
        let quest = self.dataset.quest(id)?;
        let pending: Vec<usize> = (0..quest.objectives.len()).collect();
        let from = index
            .checked_sub(1)
            .map_or(self.settings.start, |previous| {
                self.reports[previous].position
            });
        Some((id, sim::visit_order(self.dataset, quest, from, &pending)?))
    }

    /// What comes of the objectives kills on the way to step `index` count for, apart from
    /// those of the quest the step itself completes (when the step is this character's,
    /// `mine`), which the step lists: those a later step does (its quest's own, or more kills
    /// on the way), and those these kills finish with nothing later coming back for them.
    fn after_the_way(
        &self,
        index: usize,
        mine: bool,
        objectives: &Objectives,
    ) -> (Objectives, Objectives) {
        let own = match *self.reports[index].step.inner() {
            Step::Complete(quest) if mine => Some(quest),
            _ => None,
        };
        objectives
            .iter()
            .copied()
            .filter(|(quest, _)| Some(*quest) != own)
            .partition(|(quest, objective)| {
                self.completed_later(*quest, index)
                    || !self.finished_on_the_way(*quest, index).contains(objective)
            })
    }

    /// Whether this character's guide completes quest `id` after step `index`, before turning
    /// it in or dropping it: that step lists all the quest's objectives. Not a step with
    /// nothing left to do ([`nothing_left`]): the guide leaves that out once the objectives
    /// are listed where they were done ([`Guide::done_before`]).
    fn completed_later(&self, id: QuestId, index: usize) -> bool {
        for report in &self.reports[index + 1..] {
            match *report.step.inner() {
                Step::Complete(quest) if quest == id && self.is_mine(report) => {
                    return !nothing_left(report);
                }
                Step::TurnIn(quest) | Step::Abandon(quest) if quest == id => return false,
                _ => {}
            }
        }
        false
    }

    /// The step of their own for kills on the way to step `index` that finish `objectives`
    /// with nothing later coming back for them: on the run where the last of them were
    /// (before a ride, or the step's own spot), at their spots in the order walked.
    fn kill_step(&self, index: usize, objectives: BTreeSet<(QuestId, usize)>) -> Option<KillStep> {
        if objectives.is_empty() {
            return None;
        }
        let report = &self.reports[index];
        let spots: Vec<(usize, Position)> = report
            .en_route
            .iter()
            .filter(|kills| {
                kills
                    .objectives
                    .iter()
                    .any(|objective| objectives.contains(objective))
            })
            .flat_map(|kills| kills.spots.iter().map(|(ride, at)| (*ride as usize, *at)))
            .collect();
        let group = spots
            .iter()
            .map(|(ride, _)| *ride)
            .max()
            .unwrap_or(report.rides.len());
        let path: Vec<Position> = self
            .walk_start(index, group)
            .into_iter()
            .chain(
                report
                    .trail
                    .iter()
                    .filter(|(ride, _)| *ride as usize == group)
                    .map(|(_, at)| *at),
            )
            .collect();
        let mut walked: Vec<(f32, Position)> = spots
            .iter()
            .filter(|(ride, _)| *ride == group)
            .map(|(_, at)| (along(&path, at), *at))
            .collect();
        walked.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut kept: Vec<Position> = Vec::new();
        for (_, at) in walked {
            let near = kept.iter().any(|spot| {
                spot.distance(&at)
                    .is_some_and(|yards| yards <= KILL_SPOT_YARDS)
            });
            if !near {
                kept.push(at);
            }
        }
        Some(KillStep {
            earlier: spots.iter().any(|(ride, _)| *ride < group),
            objectives,
            group,
            spots: kept,
            label: format!("wgm{}k", index + 1),
        })
    }

    /// Where run `group` of step `index` starts: the step before's spot (or the route's
    /// start), or where ride `group - 1` left the group.
    fn walk_start(&self, index: usize, group: usize) -> Option<Position> {
        if group == 0 {
            return Some(
                index
                    .checked_sub(1)
                    .map_or(self.settings.start, |previous| {
                        self.reports[previous].position
                    }),
            );
        }
        match self.reports.get(index)?.rides.get(group - 1)? {
            sim::Ride::Fly { to, .. } => self.dataset.taxi_node(*to).map(|node| node.position),
            sim::Ride::Transport { to, .. } | sim::Ride::Teleport { to, .. } => Some(*to),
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
            .rposition(|report| *report.step.inner() == Step::Accept(id))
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
        let landing = &self.reports[index].position;
        let set = self.reports[..index]
            .iter()
            .rev()
            .find_map(|report| match *report.step.inner() {
                Step::SetHearth(npc) => Some(npc),
                _ => None,
            })
            // Set before the guide (a snapshot's): the innkeeper where it lands, as the
            // simulator takes the inn a snapshot names.
            .or_else(|| {
                self.dataset
                    .npcs
                    .values()
                    .filter(|npc| npc.services.contains(&model::Service::Innkeeper))
                    .find(|npc| {
                        npc.spawns
                            .iter()
                            .any(|spawn| spawn.distance(landing).is_some_and(|yards| yards < 1.0))
                    })
                    .map(|npc| npc.id)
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
        self.mobs_for(report, None)
    }

    /// The mobs killed on the way in a step, as "Worg (x2) and Grizzled Bear": all of
    /// them, or those that count for one of `objectives`.
    fn mobs_for(
        &self,
        report: &StepReport,
        objectives: Option<&BTreeSet<(QuestId, usize)>>,
    ) -> String {
        let mobs: Vec<String> = report
            .en_route
            .iter()
            .filter(|kills| {
                objectives.is_none_or(|wanted| {
                    kills
                        .objectives
                        .iter()
                        .any(|objective| wanted.contains(objective))
                })
            })
            .map(|kills| format!("{}{}", self.npc_name(kills.npc), times(kills.kills)))
            .collect();
        mobs.join(" and ")
    }

    fn summary(&self) -> String {
        let last = self.reports.last();
        let quests = self
            .reports
            .iter()
            .filter(|report| matches!(report.step.inner(), Step::TurnIn(_)))
            .count();
        match last {
            Some(last) if last.members.len() > 1 => {
                let levels: Vec<String> = last
                    .members
                    .iter()
                    .enumerate()
                    .map(|(index, member)| {
                        format!("{} level {}", self.member_label(index), member.level)
                    })
                    .collect();
                format!(
                    "Predicted {} to {}, {quests} quests.",
                    clock(last.time),
                    levels.join(" and ")
                )
            }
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
            Objective::Kill { npc: id, count } => {
                format!("Kill {}{}", npc(*id), times(count.value.into()))
            }
            Objective::KillAny { npcs, count } => {
                let names: Vec<String> = npcs.iter().take(3).map(|id| npc(*id)).collect();
                format!("Kill {}{}", names.join(" or "), times(count.value.into()))
            }
            Objective::Collect { item, count, .. } => format!(
                "Collect {}{}",
                data.item(*item)
                    .map_or(item.to_string(), |item| item.name.clone()),
                times(count.value.into())
            ),
            Objective::Interact { object, count } => format!(
                "Use {}{}",
                data.object(*object)
                    .map_or(object.to_string(), |object| object.name.clone()),
                times(count.value.into())
            ),
            Objective::Explore { item: None, .. } => "Explore the area".to_owned(),
            Objective::Explore {
                item: Some(item), ..
            } => format!(
                "Use {} here",
                data.item(*item)
                    .map_or(item.to_string(), |item| item.name.clone())
            ),
            // The quest log's line: "Escort Miran to the excavation site", "Erland must reach
            // Rane Yorick".
            Objective::Escort { text, .. } => text.as_deref().map_or_else(
                || "Escort them".to_owned(),
                |text| text.trim_end_matches('.').to_owned(),
            ),
            Objective::Talk { npc: id } => format!("Talk to {}", npc(*id)),
            Objective::UseOn {
                npc: id,
                item,
                count,
            } => match item.and_then(|item| data.item(item)) {
                Some(item) => format!(
                    "Use {} on {}{}",
                    item.name,
                    npc(*id),
                    times(count.value.into())
                ),
                None => format!("Interact with {}{}", npc(*id), times(count.value.into())),
            },
            Objective::Cast { spell, text } => text
                .as_deref()
                .map(|text| text.trim_end_matches('.').to_owned())
                .unwrap_or_else(|| format!("Cast {spell}")),
        }
    }

    /// [`Guide::objective_text`] as a step did it: "Buy Jade at the Auction House" for what
    /// it bought there.
    fn work_text(&self, objective: &Objective, report: &StepReport) -> String {
        match objective {
            Objective::Collect { item, count }
                if report.bought.iter().any(|(bought, _)| bought == item) =>
            {
                format!(
                    "Buy {}{} at the Auction House",
                    self.item_name(*item),
                    times(count.value.into())
                )
            }
            _ => format!(
                "{}{}",
                self.objective_text(objective),
                self.spoils_text(objective)
            ),
        }
    }

    /// " (gone 30 min after you loot it, so hand it in before then)", for an item that spoils
    /// ([`model::Item::spoils`]): the Undamaged Venom Sac.
    fn spoils_text(&self, objective: &Objective) -> String {
        let Objective::Collect { item, .. } = objective else {
            return String::new();
        };
        self.dataset
            .item(*item)
            .and_then(|item| item.spoils)
            .map(|lasts| {
                format!(
                    " (gone {:.0} min after you loot it, so hand it in before then)",
                    lasts.value / 60.0
                )
            })
            .unwrap_or_default()
    }

    fn item_name(&self, id: ItemId) -> String {
        self.dataset
            .item(id)
            .map_or_else(|| id.to_string(), |item| item.name.clone())
    }

    /// What a visit to the Auction House ([`Step::Auction`]) buys this guide's character, or,
    /// when none of it is its own, everyone: the objectives it finishes, in log order.
    fn purchases(&self, report: &StepReport) -> Vec<(QuestId, usize)> {
        let mine = report
            .members
            .get(self.member)
            .map(|member| member.finished.as_slice())
            .filter(|finished| !finished.is_empty());
        let mut bought: Vec<(QuestId, usize)> = match mine {
            Some(finished) => finished.to_vec(),
            None => report
                .members
                .iter()
                .flat_map(|member| member.finished.iter().copied())
                .collect(),
        };
        // Not what kills on the way there finished.
        bought.retain(|(quest, index)| {
            self.dataset
                .quest(*quest)
                .and_then(|quest| quest.objectives.get(*index))
                .is_some_and(|objective| {
                    matches!(objective, Objective::Collect { item, .. }
                        if report.bought.iter().any(|(bought, _)| bought == item))
                })
        });
        bought.sort_unstable();
        bought.dedup();
        bought
    }

    /// "Buy at the Auction House: **Jade** (for **Items of Power**)" for [`Step::Auction`].
    fn auction_text(&self, report: &StepReport) -> String {
        let items: Vec<String> = self
            .purchases(report)
            .into_iter()
            .filter_map(|(quest, index)| {
                let Objective::Collect { item, count } =
                    self.dataset.quest(quest)?.objectives.get(index)?
                else {
                    return None;
                };
                Some(format!(
                    "**{}**{} (for **{}**)",
                    self.item_name(*item),
                    times(count.value.into()),
                    self.quest_name(quest)
                ))
            })
            .collect();
        format!("Buy at the Auction House: {}", items.join(", "))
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

    /// The book a quest only hands in ([`model::QuestTag::HandIn`]): its accept is picking it
    /// up.
    fn hand_in_book(&self, id: QuestId) -> Option<&model::Item> {
        let quest = self.dataset.quest(id)?;
        if !quest.has_tag(model::QuestTag::HandIn) {
            return None;
        }
        quest
            .provided_items
            .first()
            .and_then(|item| self.dataset.item(*item))
    }

    /// "Pick up **The Lessons of Ta'zo** (from Mural of Ta'zo) to hand in": a book's accept.
    fn pick_up_text(&self, book: &model::Item, near: &Position) -> String {
        format!(
            "Pick up **{}**{} to hand in",
            book.name,
            self.item_source(book, Some(near))
                .map(|source| format!(" ({source})"))
                .unwrap_or_default()
        )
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
                ItemSource::WorldDrop { .. } => {
                    Some((f32::INFINITY, "a rare drop from any mob".to_owned()))
                }
                // Nobody's to point at: said where the route buys it ([`Guide::work_text`]).
                ItemSource::Auction { .. } => None,
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, text)| text)
    }

    /// The dungeon a boss is summoned in with this item, or with what is made from it, and the
    /// summoning ([`Step::Fetch`]).
    fn summon_by(&self, item: ItemId) -> Option<(&model::Dungeon, &model::Summon)> {
        self.dataset.dungeons.values().find_map(|dungeon| {
            dungeon
                .summons
                .iter()
                .find(|summon| summon.item == item || summon.from == item)
                .map(|summon| (dungeon, summon))
        })
    }

    /// The two steps to a boss's summoning item ([`Step::Fetch`]): "Get the **Sacred Mallet**
    /// (dropped by Qiaga the Keeper). It makes the **Mallet of Zul'Farrak**, which summons
    /// **Gahz'rilla** (Zul'Farrak)", and "Use the **Sacred Mallet** at the Altar of Zul to make
    /// the **Mallet of Zul'Farrak**" (from the bags, when no step of the guide gets it).
    fn fetch_text(&self, item: ItemId, index: usize) -> String {
        let name = |id: ItemId| self.item_name(id);
        let Some((dungeon, summon)) = self.summon_by(item) else {
            return format!("Get **{}**", name(item));
        };
        let boss = format!(
            "**{}** ({})",
            self.npc_name(summon.npc),
            self.dungeon_name(dungeon.id)
        );
        let source = self
            .dataset
            .item(summon.from)
            .and_then(|from| self.item_source(from, Some(&summon.at)))
            .map(|source| format!(" ({source})"))
            .unwrap_or_default();
        if item == summon.from {
            return format!(
                "Get the **{}**{source}. It makes the **{}**, which summons {boss}. One in the \
                 group needs it",
                name(item),
                name(summon.item)
            );
        }
        let looted_here = self.reports[..index]
            .iter()
            .any(|report| *report.step.inner() == Step::Fetch(summon.from));
        let from = match (self.fetched_at_once(summon, index), looted_here) {
            (true, _) => source,
            (false, true) => String::new(),
            (false, false) => " from your bags".to_owned(),
        };
        format!(
            "Use the **{}**{from} at {} to make the **{}**, which summons {boss}. One in the \
             group needs it, and keeps it",
            name(summon.from),
            summon.place,
            name(item)
        )
    }

    /// Whether a step got both a summoning item and what it is made from: a route from before
    /// these were two steps.
    fn fetched_at_once(&self, summon: &model::Summon, index: usize) -> bool {
        let report = &self.reports[index];
        *report.step.inner() == Step::Fetch(summon.item) && !report.from_bags.contains(&summon.from)
    }

    /// "Get **Etched Phial** (dropped by Laughing Sister) first": an item a quest's work needs
    /// before it ([`model::Quest::needs`]), from its source nearest where the step ends.
    fn need_text(&self, item: &model::Item, index: usize) -> String {
        format!(
            "Get **{}**{} first",
            item.name,
            self.item_source(item, Some(&self.reports[index].position))
                .map(|source| format!(" ({source})"))
                .unwrap_or_default()
        )
    }

    /// A button for the quest's item to use at a spot it sends you to (`.use`): Valuable
    /// Vantages' vials on each peak.
    fn use_there(&self, objective: &Objective) -> Option<String> {
        let Objective::Explore {
            item: Some(item), ..
        } = objective
        else {
            return None;
        };
        Some(format!(
            ".use {} >>{}",
            item.0,
            clean(&self.objective_text(objective))
        ))
    }

    /// The RestedXP line for an objective: `.complete`, which checks the game's quest log.
    fn objective_line(&self, quest: QuestId, index: usize, objective: &Objective) -> String {
        let text = clean(&self.objective_text(objective));
        format!(".complete {},{} --{text}", quest.0, index + 1)
    }

    fn describe(&self, index: usize) -> String {
        let step = self.reports[index].step.inner();
        // Nothing to accept: the book is picked up and handed in (the player: "This is a book
        // you only pick up and hand in, you don't accept anything").
        if let Step::Accept(id) = step
            && let Some(book) = self.hand_in_book(*id)
        {
            return self.pick_up_text(book, &self.reports[index].position);
        }
        match step {
            Step::Accept(id) => match self.start_item(*id) {
                // Looted at an earlier kill (Valraxx's Bloody Parchment): used where you are.
                Some(item) if self.reports[index].from_bags.contains(&item.id) => format!(
                    "Use **{}** from your bags{} to accept **{}**{}",
                    item.name,
                    self.item_source(item, None)
                        .map(|source| format!(" ({source})"))
                        .unwrap_or_default(),
                    self.quest_name(*id),
                    self.timed(*id)
                ),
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
                // What the work needs first (The Sacred Flame's Etched Phial), then every
                // objective, those killed on the way too: the step is where they are done if
                // the way didn't.
                let objectives =
                    self.dataset
                        .quest(*id)
                        .map(|quest| {
                            let needs = quest
                                .needs
                                .iter()
                                .filter_map(|item| self.dataset.item(*item))
                                .map(|item| self.need_text(item, index));
                            needs
                                .chain(quest.objectives.iter().map(|objective| {
                                    self.work_text(objective, &self.reports[index])
                                }))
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
                    format!("Do **{}**", self.quest_name(*id))
                } else {
                    format!("Do **{}**: {objectives}", self.quest_name(*id))
                }
            }
            Step::TurnIn(id) => format!("Turn in **{}**", self.quest_name(*id)),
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
            // Back from an errand alone, to where the others wait.
            Step::GoTo(_) if self.reports[index].rejoined => {
                let others: Vec<String> = self.reports[index]
                    .members
                    .iter()
                    .enumerate()
                    .filter(|(_, member)| !member.took_part)
                    .map(|(index, _)| self.member_label(index))
                    .collect();
                format!("Go back to the {}", others.join(" and the "))
            }
            Step::GoTo(_) => "Go".to_owned(),
            Step::Abandon(id) => format!("Abandon **{}**", self.quest_name(*id)),
            Step::Train(npc) => format!("Train your class spells at **{}**", self.npc_name(*npc)),
            Step::FlightPath(npc) => format!(
                "Get the **{}** flight path from **{}**",
                self.flight_point_name(*npc),
                self.npc_name(*npc)
            ),
            Step::Auction(_) => self.auction_text(&self.reports[index]),
            Step::Dungeon(id) => {
                let report = &self.reports[index];
                let mut text = self.dungeon_run_text(&format!("**{}**", self.dungeon_name(*id)));
                let mut quests: Vec<(QuestId, Vec<String>)> = Vec::new();
                for &(quest, objective) in &report.done_inside {
                    let Some(objective) = self
                        .dataset
                        .quest(quest)
                        .and_then(|found| found.objectives.get(objective))
                    else {
                        continue;
                    };
                    let line = format!(
                        "{}{}",
                        self.objective_text(objective),
                        self.spoils_text(objective)
                    );
                    match quests.iter_mut().find(|(id, _)| *id == quest) {
                        Some((_, lines)) if !lines.contains(&line) => lines.push(line),
                        Some(_) => {}
                        None => quests.push((quest, vec![line])),
                    }
                }
                let accept = |quest: QuestId| match self.start_item(quest) {
                    Some(item) => format!(
                        "use **{}**{} to accept **{}**",
                        item.name,
                        self.item_source(item, None)
                            .map(|source| format!(" ({source})"))
                            .unwrap_or_default(),
                        self.quest_name(quest)
                    ),
                    None => format!("accept **{}**", self.quest_name(quest)),
                };
                // Taken on the run and done on it too, it's accepted first: "accept **Willix
                // the Importer** (Help Willix the Importer escape from Razorfen Kraul)".
                if !quests.is_empty() {
                    let done: Vec<String> = quests
                        .iter()
                        .map(|(quest, lines)| {
                            let named = if report.started.contains(quest) {
                                accept(*quest)
                            } else {
                                format!("**{}**", self.quest_name(*quest))
                            };
                            format!("{named} ({})", lines.join("; "))
                        })
                        .collect();
                    text.push_str(&format!(": {}", done.join(", ")));
                }
                for &quest in &report.started {
                    if !quests.iter().any(|(id, _)| *id == quest) {
                        text.push_str(&format!("; {}", accept(quest)));
                    }
                }
                text
            }
            Step::Grind(npc, level) => {
                format!("Grind to level {level}: **{}**", self.npc_name(*npc))
            }
            Step::Earn(npc, faction) => self.earn_text(*npc, *faction, index),
            Step::Fetch(item) => self.fetch_text(*item, index),
            // (`inner` has unwrapped steps done alone.)
            Step::Alone(..) => String::new(),
        }
    }

    fn dungeon_name(&self, id: model::DungeonId) -> String {
        self.dataset
            .dungeon(id)
            .map_or(id.to_string(), |dungeon| dungeon.name.clone())
    }

    /// The dungeon each dungeon quest is tagged with: the one listing it (raids left out). A
    /// quest of no wing in particular is in every wing's list: then the wing the route runs it
    /// in, else the name the wings share ("Stratholme" for "Stratholme - Living" and
    /// "Stratholme - Undead"), else the first.
    pub(crate) fn dungeon_quests(&self) -> BTreeMap<QuestId, String> {
        let mut under: BTreeMap<QuestId, Vec<&model::Dungeon>> = BTreeMap::new();
        for dungeon in self
            .dataset
            .dungeons
            .values()
            .filter(|dungeon| !dungeon.raid)
        {
            for quest in &dungeon.quests {
                under.entry(*quest).or_default().push(dungeon);
            }
        }
        let mut run_in: BTreeMap<QuestId, DungeonId> = BTreeMap::new();
        for report in self.reports {
            if let Step::Dungeon(dungeon) = *report.step.inner() {
                let quests = report.done_inside.iter().map(|(quest, _)| quest);
                for quest in quests.chain(&report.started) {
                    run_in.entry(*quest).or_insert(dungeon);
                }
            }
        }
        under
            .into_iter()
            .filter_map(|(quest, dungeons)| {
                let first = dungeons.first()?;
                let ran = run_in
                    .get(&quest)
                    .and_then(|id| dungeons.iter().find(|dungeon| dungeon.id == *id));
                let name = match ran {
                    Some(dungeon) => dungeon.name.clone(),
                    None => shared_name(&dungeons).unwrap_or_else(|| first.name.clone()),
                };
                Some((quest, name))
            })
            .collect()
    }

    /// A step's tags (see [`Tag`]), with the dungeon quests' names from
    /// [`Guide::dungeon_quests`].
    pub(crate) fn tags(
        &self,
        report: &StepReport,
        dungeon_quests: &BTreeMap<QuestId, String>,
    ) -> Vec<Tag> {
        match *report.step.inner() {
            Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => {
                let mut tags: Vec<Tag> = dungeon_quests
                    .get(&id)
                    .map(|name| Tag::Dungeon(name.clone()))
                    .into_iter()
                    .collect();
                if let Some(quest) = self
                    .dataset
                    .quest(id)
                    .filter(|quest| quest.is_class_quest())
                {
                    let allowed = &quest.requirements.classes;
                    let mut classes: Vec<Class> = self
                        .members_of(report)
                        .into_iter()
                        .filter_map(|member| self.settings.members.get(member))
                        .map(|member| member.class)
                        .filter(|class| allowed.contains(class))
                        .collect();
                    if classes.is_empty() {
                        classes.clone_from(allowed);
                    }
                    classes.sort();
                    classes.dedup();
                    tags.extend(classes.into_iter().map(Tag::Class));
                }
                tags
            }
            Step::Dungeon(id) => vec![Tag::Dungeon(self.dungeon_name(id))],
            Step::Fetch(item) => self
                .summon_by(item)
                .map(|(dungeon, _)| Tag::Dungeon(dungeon.name.clone()))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// "Find a group of five and run Wailing Caverns all the way (about 60 minutes)", for a
    /// dungeon named `name` (`sim::DungeonRuns`).
    fn dungeon_run_text(&self, name: &str) -> String {
        let minutes = self.settings.dungeon_runs.minutes.max(0.0).round() as u32;
        format!("Find a group of five and run {name} all the way (about {minutes} minutes)")
    }

    /// One readable row per step: what both the Markdown guide and the web app show.
    pub fn rows(&self) -> Vec<Row> {
        let dungeon_quests = self.dungeon_quests();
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
                let alone = matches!(report.step, Step::Alone(..));
                let who = self
                    .only(report)
                    .map(|who| {
                        if alone {
                            format!("{who}, alone: ")
                        } else {
                            format!("{who}: ")
                        }
                    })
                    .unwrap_or_default();
                Row {
                    number: index + 1,
                    text: format!("{who}{}{gate}", self.describe(index)),
                    place: self.places(index),
                    time: clock(report.time),
                    level: report.level,
                    on_the_way,
                    rest: self.rest_text(index),
                    travel: (!report.rides.is_empty()).then(|| {
                        let rides: Vec<String> = report
                            .rides
                            .iter()
                            .map(|ride| self.ride_text(ride))
                            .collect();
                        format!("Getting there: {}", rides.join(", then "))
                    }),
                    quest: match *report.step.inner() {
                        Step::Accept(id) | Step::Complete(id) | Step::TurnIn(id) => Some(id),
                        _ => None,
                    },
                    doing: match report.step.inner() {
                        Step::Accept(_) => Some(Doing::Accept),
                        Step::Complete(_) => Some(Doing::Complete),
                        Step::TurnIn(_) => Some(Doing::TurnIn),
                        _ => None,
                    },
                    members: self.members_of(report),
                    levels: self.levels_after(report),
                    tags: self.tags(report, &dungeon_quests),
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
        write_rows(&mut out, self.rows(), "##");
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
        // The group's one guide, or every character's own: all accounts load the same AddOns
        // folder, and each guide shows only for its character.
        let parts = self.group_parts().unwrap_or_else(|| {
            (0..self.group_size())
                .flat_map(|member| self.for_member(member).parts())
                .collect()
        });
        for part in parts {
            let _ = writeln!(out, "RXPGuides.RegisterGuide([=[");
            out.push_str(&part.text);
            let _ = writeln!(out, "]=])");
        }
        out
    }

    /// Each part of this character's guide as a string to paste into the WoWGuideMaker addon
    /// (`/wgm`, Import guide), which registers it with RestedXP: `WGM1G:` + base64 of the
    /// Deflate-compressed guide text. One string for a guide of up to `PART_STEPS` steps.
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
                index.checked_sub(1).map_or(self.start_level(), |previous| {
                    self.level_after(&self.reports[previous])
                })
            };
            // The step after the first level-up past the minimum, or the most a part takes.
            let end = (start + PART_MIN_STEPS..start + PART_STEPS)
                .find(|&index| self.level_after(&self.reports[index]) > level_before(index))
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
        self.parts_named(&self.naming(), &self.shown_for(), None, None)
    }

    /// The group's one RestedXP guide, for every character in it: what everyone does once, and
    /// a step that differs (one's training, its wait in the other's guide) once per character,
    /// shown only to it (`step << Mage`). For a group whose characters RestedXP can tell apart
    /// by class, or race and class, or whose every step is the same for everyone (five Orc
    /// Warlocks together all the way); `None` alone or otherwise: then a guide each.
    pub fn group_parts(&self) -> Option<Vec<GuidePart>> {
        let tags = self.member_tags().or_else(|| self.alike_tags())?;
        let main = self.for_member(0);
        let naming = Naming::Group {
            who: main.group_who(),
            tag: clean(&main.tag()),
            title: main.title.map(cleaned),
        };
        let faction = main.faction();
        let mut shown: Vec<String> = Vec::new();
        for tag in &tags {
            let tag = format!("{faction} {tag}");
            if !shown.contains(&tag) {
                shown.push(tag);
            }
        }
        let shown_for = shown.join("/");
        Some(main.parts_shared(&naming, &shown_for, &tags))
    }

    /// [`Guide::group_parts`] as strings for the addon's Import guide box.
    pub fn group_game_strings(&self) -> Option<Vec<String>> {
        Some(
            self.group_parts()?
                .iter()
                .map(|part| encode_game_string(GUIDE_PREFIX, part.text.as_bytes()))
                .collect(),
        )
    }

    /// How RestedXP tells each character apart (`<<`): its class ("Mage"), or its race and
    /// class ("Undead Mage") when another shares the class. `None` alone, or when two can't
    /// be told apart.
    fn member_tags(&self) -> Option<Vec<String>> {
        let members = &self.settings.members;
        if members.len() < 2 {
            return None;
        }
        let distinct = |tags: &[String]| {
            tags.iter()
                .enumerate()
                .all(|(index, tag)| !tags[..index].contains(tag))
        };
        let classes: Vec<String> = members
            .iter()
            .map(|member| member.class.name().to_owned())
            .collect();
        if distinct(&classes) {
            return Some(classes);
        }
        let races: Vec<String> = members
            .iter()
            .map(|member| {
                Some(format!(
                    "{} {}",
                    rxp_race(member.race)?,
                    member.class.name()
                ))
            })
            .collect::<Option<_>>()?;
        distinct(&races).then_some(races)
    }

    /// For a group RestedXP can't tell apart ([`Guide::member_tags`]: copies, five Orc
    /// Warlocks) whose every step reads the same in each character's guide, but for the
    /// predicted levels: each one's class. One guide fits them all, as nothing in it is for
    /// one of them alone, and a guide each was five strings to copy where one would do.
    fn alike_tags(&self) -> Option<Vec<String>> {
        let members = &self.settings.members;
        if members.len() < 2 {
            return None;
        }
        let range = 0..self.reports.len();
        let main = self.for_member(0).report_chunks(range.clone());
        let alike = (1..members.len()).all(|member| {
            let chunks = self.for_member(member).report_chunks(range.clone());
            chunks.len() == main.len()
                && chunks
                    .iter()
                    .zip(&main)
                    .all(|(chunk, main)| doing(chunk) == doing(main))
        });
        alike.then(|| {
            members
                .iter()
                .map(|member| member.class.name().to_owned())
                .collect()
        })
    }

    /// Each route step's text in `range` in this character's guide, its header left out.
    fn report_chunks(&self, range: std::ops::Range<usize>) -> Vec<String> {
        let header = Header {
            name: "",
            display: None,
            subgroup: None,
            next: None,
            shown_for: "",
            meet: None,
            set: None,
        };
        let text = self.steps_text(&header, range, true);
        let mut chunks: Vec<String> = Vec::new();
        for line in text.lines() {
            if line == REPORT_MARK {
                chunks.push(String::new());
            } else if let Some(chunk) = chunks.last_mut() {
                chunk.push_str(line);
                chunk.push('\n');
            }
        }
        chunks
    }

    /// The group's guide text for the route steps in `range`: a step the same in every
    /// character's guide once (its predicted level the main's), else each character's own,
    /// shown only to it.
    fn shared_text(
        &self,
        header: &Header<'_>,
        range: std::ops::Range<usize>,
        tags: &[String],
    ) -> String {
        let mut out = String::new();
        self.write_header(&mut out, header);
        let chunks: Vec<Vec<String>> = (0..self.group_size())
            .map(|member| self.for_member(member).report_chunks(range.clone()))
            .collect();
        for index in 0..range.len() {
            let main = &chunks[0][index];
            let same = chunks[1..]
                .iter()
                .all(|other| doing(&other[index]) == doing(main));
            if same {
                out.push_str(main);
                continue;
            }
            for (member, chunk) in chunks.iter().enumerate() {
                for line in chunk[index].lines() {
                    if line == "step" {
                        let _ = writeln!(out, "step << {}", tags[member]);
                    } else {
                        let _ = writeln!(out, "{line}");
                    }
                }
            }
        }
        out
    }

    /// [`Guide::parts`], named by `naming` and shown for `shown_for`, the last part going on
    /// to `then` (`#next`) and its last step saying `meet` when given.
    fn parts_named(
        &self,
        naming: &Naming,
        shown_for: &str,
        then: Option<&str>,
        meet: Option<&str>,
    ) -> Vec<GuidePart> {
        self.parts_with(naming, shown_for, then, meet, &|header, range| {
            self.guide_text(header, range)
        })
    }

    /// The group's guide in parts (see [`Guide::group_parts`]), each character told apart by
    /// `tags`.
    fn parts_shared(&self, naming: &Naming, shown_for: &str, tags: &[String]) -> Vec<GuidePart> {
        self.parts_with(naming, shown_for, None, None, &|header, range| {
            self.shared_text(header, range, tags)
        })
    }

    /// [`Guide::parts_named`] with each part's text from `text`.
    fn parts_with(
        &self,
        naming: &Naming,
        shown_for: &str,
        then: Option<&str>,
        meet: Option<&str>,
        text: &dyn Fn(&Header<'_>, std::ops::Range<usize>) -> String,
    ) -> Vec<GuidePart> {
        let ranges = self.part_ranges();
        let of = ranges.len();
        let level_at = |index: usize| {
            index
                .checked_sub(1)
                .map_or(self.start_level().max(1), |previous| {
                    self.level_after(&self.reports[previous])
                })
        };
        let named: Vec<(String, (u8, u8))> = ranges
            .iter()
            .enumerate()
            .map(|(index, range)| {
                let levels = (level_at(range.start), level_at(range.end));
                let name = naming.name(levels, (of > 1).then_some((index + 1, of)));
                (name, levels)
            })
            .collect();
        let shown: Vec<String> = named
            .iter()
            .enumerate()
            .map(|(index, (_, levels))| {
                naming.display(*levels, (of > 1).then_some((index + 1, of)))
            })
            .collect();
        // Each part's label for the addon: its levels.
        let labels: Vec<String> = named
            .iter()
            .map(|(_, (low, high))| format!("{low}-{high}"))
            .collect();
        let tag = self.tag();
        let whole = (
            named.first().map_or(0, |(_, (low, _))| *low),
            named.last().map_or(0, |(_, (_, high))| *high),
        );
        let plan = naming.plan(whole);
        let parts = ranges
            .into_iter()
            .enumerate()
            .map(|(index, range)| {
                let (name, levels) = named[index].clone();
                let next = named.get(index + 1).map(|(next, _)| next.as_str()).or(then);
                let set = set_line(self.name, &tag, &labels[index], &labels);
                let header = Header {
                    name: &name,
                    display: Some(&shown[index]),
                    subgroup: Some(&plan),
                    next,
                    shown_for,
                    meet,
                    set: Some(&set),
                };
                GuidePart {
                    steps: range.len(),
                    text: text(&header, range),
                    name,
                    levels,
                    number: index + 1,
                    of,
                }
            })
            .collect();
        signed(parts, &self.plan_fingerprint())
    }

    /// The plan's fingerprint (see [`signed`]): of its name, tag, version and data, and every
    /// route step, so the same for every character's guide of one plan (two Hunters get one
    /// each), and another for any other plan.
    fn plan_fingerprint(&self) -> String {
        let mut plan = format!(
            "{}\n{}\n{}\n{:?}\n{}\n",
            self.name,
            self.tag(),
            self.version,
            self.title.map(|title| title.name.as_str()),
            self.dataset.meta.version
        );
        for report in self.reports {
            let _ = writeln!(
                plan,
                "{:?} {} {}",
                report.step,
                report.time.to_bits(),
                report.level
            );
        }
        fingerprint(std::iter::once(plan.as_str()))
    }

    fn faction(&self) -> &'static str {
        match self.settings.members.faction() {
            Faction::Alliance => "Alliance",
            Faction::Horde => "Horde",
        }
    }

    /// The whole guide as one RestedXP guide text, whatever its length (see
    /// [`Guide::parts`] for what goes to RestedXP).
    pub fn restedxp_text(&self) -> String {
        let start = self.start_level().max(1);
        let end = self
            .reports
            .last()
            .map_or(start, |report| self.level_after(report));
        let naming = self.naming();
        let name = naming.name((start, end), None);
        let display = naming.display((start, end), None);
        let plan = naming.plan((start, end));
        let shown_for = self.shown_for();
        let label = format!("{start}-{end}");
        let set = set_line(self.name, &self.tag(), &label, std::slice::from_ref(&label));
        let header = Header {
            name: &name,
            display: Some(&display),
            subgroup: Some(&plan),
            next: None,
            shown_for: &shown_for,
            meet: None,
            set: Some(&set),
        };
        with_plan(
            &self.guide_text(&header, 0..self.reports.len()),
            &self.plan_fingerprint(),
        )
    }

    /// How the RestedXP guides are named: alone, the guide's name and tag ("Tauren Hunter 1-10
    /// v3"); in a group, the group with this character first and its own levels, kept short
    /// for RestedXP's header ("Paladin & Mage 14-19 7c4fc4b+").
    fn naming(&self) -> Naming {
        let tag = clean(&self.tag());
        if self.group_size() > 1 {
            Naming::Group {
                who: self.group_who(),
                tag,
                title: self.title.map(cleaned),
            }
        } else {
            Naming::Solo {
                name: clean(self.name),
                tag,
                title: self.title.map(cleaned),
            }
        }
    }

    /// The group, this guide's character first: "Paladin & Mage", "Druid, Rogue & Mage".
    fn group_who(&self) -> String {
        let labels: Vec<String> = std::iter::once(self.member)
            .chain((0..self.group_size()).filter(|&index| index != self.member))
            .map(|index| clean(&self.member_label(index)))
            .collect();
        match labels.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} & {last}", rest.join(", ")),
            _ => labels.concat(),
        }
    }

    /// Whom a RestedXP guide shows for (`<<`): the faction, and in a group the character's
    /// class when no one else in it has that class **(verify in game)**.
    fn shown_for(&self) -> String {
        let faction = self.faction();
        let members = &self.settings.members;
        match members.get(self.member) {
            Some(member)
                if members.len() > 1
                    && members
                        .iter()
                        .filter(|other| other.class == member.class)
                        .count()
                        == 1 =>
            {
                format!("{faction} {}", member.class.name())
            }
            _ => faction.to_owned(),
        }
    }

    /// The guide text RestedXP parses, for the steps in `range`: headers and steps.
    fn guide_text(&self, header: &Header<'_>, range: std::ops::Range<usize>) -> String {
        let mut out = String::new();
        self.write_header(&mut out, header);
        out.push_str(&self.steps_text(header, range, false));
        out
    }

    fn write_header(&self, out: &mut String, header: &Header<'_>) {
        let _ = writeln!(out, "#classic\n#forever\n<< {}", header.shown_for);
        let _ = writeln!(out, "#group WoWGuideMaker");
        if let Some(subgroup) = header.subgroup {
            let _ = writeln!(out, "#subgroup {subgroup}");
        }
        let _ = writeln!(out, "#name {}", header.name);
        if let Some(display) = header.display {
            let _ = writeln!(out, "#displayname {display}");
        }
        if let Some(next) = header.next {
            let _ = writeln!(out, "#next {next}");
        }
        let _ = writeln!(out, "#version {}", self.version);
        if let Some(set) = header.set {
            let _ = writeln!(out, "{SET_PREFIX}{set}");
        }
    }

    /// The steps of the route's steps in `range`, as this character's guide has them; with
    /// `marked`, each route step's begin with a `REPORT_MARK` line, to tell them apart.
    fn steps_text(
        &self,
        header: &Header<'_>,
        range: std::ops::Range<usize>,
        marked: bool,
    ) -> String {
        let others_quests = self.others_quests();
        let last = self.reports.len().checked_sub(1);
        let first = range.start;
        let mut out = String::new();
        // Steps whose work an earlier step does along with its own, by that step: the last
        // of them.
        let mut joined: BTreeMap<usize, usize> = BTreeMap::new();
        let mut done_through: Option<usize> = None;
        // Objectives of this character's quests a step's work finished along with its own,
        // listed in it (see `Guide::finished_too`), or kills on the way finished, listed in a
        // step on the walk.
        let mut shown: BTreeSet<(QuestId, usize)> = BTreeSet::new();
        for (index, report) in self
            .reports
            .iter()
            .enumerate()
            .take(range.end)
            .skip(range.start)
        {
            let _ = writeln!(out, "{REPORT_MARK}");
            if done_through.is_some_and(|through| index <= through) {
                continue;
            }
            let label = format!("wgm{}", index + 1);
            let mine = self.is_mine(report);
            if mine && self.done_before(report, &shown) {
                continue;
            }
            // Someone else's step alone: this character waits where the group is. Until it is
            // back, when that ends an errand: a box to tick then, so this guide waits for it.
            if !mine && matches!(report.step, Step::Alone(..)) {
                if report.rejoined {
                    let _ = writeln!(out, "step");
                    let _ = writeln!(out, "    {}", self.goto(&report.position));
                    let _ = writeln!(
                        out,
                        "    +{}: {}",
                        clean(&self.only(report).unwrap_or_default()),
                        clean(&self.describe(index).replace("**", ""))
                    );
                    let _ = writeln!(
                        out,
                        "    -- predicted: level {}, {}",
                        self.level_after(report),
                        clock(report.time)
                    );
                }
                continue;
            }
            // Kills on the way, for this character's quests (the others' can't be tracked
            // here). Those for the step's own quest are in the step. Those a later step does
            // (its quest's own, or more kills on the way) get a reminder alongside the walk
            // that ends with the step (`#completewith`). Those these kills finish, with
            // nothing later coming back for them, get a step of their own on the walk, where
            // they are (the player, of a reminder that stayed: "Why is this not its own step
            // if we're not coming back?").
            let en_route: BTreeSet<(QuestId, usize)> = Self::en_route_objectives(report)
                .into_iter()
                .filter(|(quest, _)| !others_quests.contains(quest))
                .collect();
            let (ending, kept) = if mine || !matches!(report.step, Step::Abandon(_)) {
                self.after_the_way(index, mine, &en_route)
            } else {
                Default::default()
            };
            shown.extend(kept.iter().copied());
            let kill_step = self.kill_step(index, kept);
            let labelled = !ending.is_empty();
            if labelled {
                self.write_reminder(&mut out, report, &ending, &label);
            }
            if let Some(kill_step) = kill_step.as_ref().filter(|step| step.earlier) {
                // Some were before a ride: a reminder until the step for them.
                self.write_reminder(&mut out, report, &kill_step.objectives, &kill_step.label);
            }
            // Flights and boats on the way: each its own step at the flight master or dock,
            // after the walk's elevators and zone borders on the way to it.
            for (group, ride) in report.rides.iter().enumerate() {
                self.write_walk(&mut out, index, group);
                if let Some(kill_step) = kill_step.as_ref().filter(|step| step.group == group) {
                    self.write_kill_step(&mut out, report, kill_step);
                }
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
                    // An NPC's teleport may stay in the zone: done on arriving, as RestedXP's
                    // own guides write a teleport ahead.
                    sim::Ride::Transport { route, from, to }
                        if self.transport_npc(route).is_some() =>
                    {
                        let _ = writeln!(out, "    {}", self.goto(from));
                        let _ = writeln!(
                            out,
                            "    {},20 >>{}",
                            self.goto(to),
                            clean(&self.ride_text(ride))
                        );
                        if let Some(npc) = self.transport_npc(route) {
                            let _ = writeln!(out, "    .target {}", clean(&npc));
                        }
                    }
                    sim::Ride::Transport { from, to, .. } => {
                        let _ = writeln!(out, "    {}", self.goto(from));
                        match self.dataset.zone_at(to) {
                            Some((zone, ..)) => {
                                let _ = writeln!(
                                    out,
                                    "    .zone {} >>{}",
                                    zone.id.0,
                                    clean(&self.ride_text(ride))
                                );
                            }
                            None => {
                                let _ = writeln!(out, "    >>{}", clean(&self.ride_text(ride)));
                            }
                        }
                    }
                    // Cast from wherever the group is.
                    sim::Ride::Teleport { to, .. } => match self.dataset.zone_at(to) {
                        Some((zone, ..)) => {
                            let _ = writeln!(
                                out,
                                "    .zone {} >>{}",
                                zone.id.0,
                                clean(&self.ride_text(ride))
                            );
                        }
                        None => {
                            let _ = writeln!(out, "    >>{}", clean(&self.ride_text(ride)));
                        }
                    },
                }
            }
            // The walk to the step's own spot: its elevators and zone borders (Undercity to
            // Brill).
            if !matches!(report.step.inner(), Step::Hearth | Step::Abandon(_)) {
                self.write_walk(&mut out, index, report.rides.len());
            }
            if let Some(kill_step) = kill_step
                .as_ref()
                .filter(|step| step.group == report.rides.len())
            {
                self.write_kill_step(&mut out, report, kill_step);
            }
            if !mine {
                // Someone else's step: where the group goes, and a box to tick when they're
                // done (a `+` line), so this guide waits for them. A step of only `.goto` and
                // `>>` text would count as done at once. Dropping a quest needs no trip.
                if matches!(report.step.inner(), Step::Abandon(_)) {
                    continue;
                }
                let _ = writeln!(out, "step");
                if labelled {
                    let _ = writeln!(out, "    #label {label}");
                }
                let _ = writeln!(out, "    {}", self.goto(&report.position));
                let who = self.only(report).unwrap_or_default();
                let _ = writeln!(
                    out,
                    "    +{}: {}",
                    clean(&who),
                    clean(&self.describe(index).replace("**", ""))
                );
                let _ = writeln!(
                    out,
                    "    -- predicted: level {}, {}",
                    self.level_after(report),
                    clock(report.time)
                );
                continue;
            }
            // People to talk to around a camp (Touring the Grounds) and spots to reach
            // (Valuable Vantages' peaks): a step each, with its own arrow, in the order the
            // group goes round.
            if let Some((id, visits)) = self.visits(index)
                && let Some(quest) = self.dataset.quest(id)
            {
                for (number, (objective, spot)) in visits.iter().enumerate() {
                    let _ = writeln!(out, "step");
                    if number == 0 {
                        if labelled {
                            let _ = writeln!(out, "    #label {label}");
                        }
                        if let Some(needed) = self.level_gate(report) {
                            let _ = writeln!(out, "    .xp {needed} >>Reach level {needed} first");
                        }
                    }
                    let _ = writeln!(out, "    {}", self.goto(spot));
                    let Some(visit) = quest.objectives.get(*objective) else {
                        continue;
                    };
                    if let Objective::Talk { npc } = visit {
                        let _ = writeln!(out, "    .target {}", clean(&self.npc_name(*npc)));
                    }
                    let _ = writeln!(out, "    {}", self.objective_line(id, *objective, visit));
                    if let Some(line) = self.use_there(visit) {
                        let _ = writeln!(out, "    {line}");
                    }
                }
                if let Some(meet) = header.meet.filter(|_| Some(index) == last) {
                    let _ = writeln!(out, "    >>{}", clean(meet));
                }
                let _ = writeln!(
                    out,
                    "    -- predicted: level {}, {}",
                    self.level_after(report),
                    clock(report.time)
                );
                continue;
            }
            // The work of the steps right after it done on the same ground, in this step too.
            let through = self.worked_with(index, range.end);
            let too = self.finished_too(index, through);
            // A step for each place it is done at.
            let mut stops = self.stops(index..=through);
            let told = !stops.is_empty();
            if !told {
                stops.push(Stop::default());
            }
            let too_at: Vec<usize> = too
                .iter()
                .map(|done| self.stop_of(&stops, index..=through, *done))
                .collect();
            // What kills on the way left is finished last: a reminder until there.
            let rest = stops
                .iter()
                .position(|stop| stop.spare)
                .filter(|&rest| rest > 0);
            let rest_label = format!("{label}r");
            if let Some(rest) = rest {
                self.write_rest_reminder(&mut out, &stops[rest..], &rest_label);
            }
            for (number, stop) in stops.iter().enumerate() {
                let _ = writeln!(out, "step");
                if number == 0 && labelled {
                    let _ = writeln!(out, "    #label {label}");
                }
                if Some(number) == rest {
                    let _ = writeln!(out, "    #label {rest_label}");
                }
                let spots = if told {
                    spread(&stop.spots)
                } else {
                    self.work_spots(index..=through)
                };
                match spots.as_slice() {
                    _ if matches!(report.step.inner(), Step::Hearth | Step::Abandon(_)) => {}
                    [] => {
                        let _ = writeln!(out, "    {}", self.goto(&report.position));
                    }
                    [spot] => {
                        let _ = writeln!(out, "    {}", self.goto(spot));
                    }
                    // Kills roam between camps.
                    spots => self.write_loop(&mut out, spots),
                }
                if let Some(needed) = self.level_gate(report).filter(|_| number == 0) {
                    let _ = writeln!(out, "    .xp {needed} >>Reach level {needed} first");
                }
                let lines = if told {
                    self.stop_lines(stop)
                } else {
                    (index..=through)
                        .flat_map(|step| self.rxp_lines(step))
                        .collect()
                };
                for line in lines {
                    let _ = writeln!(out, "    {line}");
                }
                for ((quest, objective), _) in
                    too.iter().zip(&too_at).filter(|(_, at)| **at == number)
                {
                    for line in self.finished_lines(*quest, *objective, index..=through) {
                        let _ = writeln!(out, "    {line}");
                    }
                }
            }
            shown.extend(too);
            if let Some(meet) = header.meet.filter(|_| Some(through) == last) {
                let _ = writeln!(out, "    >>{}", clean(meet));
            }
            let _ = writeln!(
                out,
                "    -- predicted: level {}, {}",
                self.level_after(&self.reports[through]),
                clock(self.reports[through].time)
            );
            if through > index {
                joined.insert(index, through);
                done_through = Some(through);
            }
        }
        self.placed(&out, first, marked, &joined)
    }

    /// The last of the route steps from `index` on, before `end`, that this character's guide
    /// does in one step: `index` itself, or the work steps right after it done on the same
    /// ground as one before (see [`same_ground`]), with nothing to say on the way between (no
    /// ride, elevator, door, zone border or kills on the way). The player, of A Message in
    /// Blood's farmhands and Food for the Taking's Feed Satchels, the satchels lying among
    /// the farmhands, as a step each: "Feed Satchels and kills should be the same step. They
    /// are in the exact same area".
    fn worked_with(&self, index: usize, end: usize) -> usize {
        // This character's work for a quest at camps or spots, not people to talk to in turn.
        let works = |step: usize| {
            let report = &self.reports[step];
            matches!(report.step, Step::Complete(_))
                && self.is_mine(report)
                && !report.areas.is_empty()
                && self.visits(step).is_none()
        };
        if !works(index) {
            return index;
        }
        let mut areas: Vec<WorkArea> = self.reports[index].areas.clone();
        let mut last = index;
        while last + 1 < end && works(last + 1) {
            let next = &self.reports[last + 1];
            let there = next
                .areas
                .iter()
                .any(|area| areas.iter().any(|seen| area.shares_ground(seen)));
            if !there
                || !next.rides.is_empty()
                || !next.en_route.is_empty()
                || !self.passages(last + 1, 0).is_empty()
            {
                break;
            }
            areas.extend(next.areas.iter().copied());
            last += 1;
        }
        last
    }

    /// The objectives of this character's other quests that the work of route steps `index`
    /// to `through` finished too, by the mobs it killed and the loot it took (Unfriendly
    /// Competition's 10 Eastsea Buccaneers and 10 Musketeers, all killed while looting
    /// Smuggler's Paradise's 8 Smuggled Goods from them), for the step doing that work to
    /// list. The player, of the pirates' kills as a step of their own five steps on, after
    /// the hand-ins: "Why isn't Smuggled Goods and Eastsea kills on the same step?". Not those
    /// kills on the way finished (they have a reminder or a step of their own on the walk),
    /// nor those finished by a fight on the way there (Zalazane, met on the way to a raptor's
    /// eggs: his head was listed with the eggs), nor those of the quests the steps work on,
    /// which they list already.
    fn finished_too(&self, index: usize, through: usize) -> Vec<(QuestId, usize)> {
        let steps = &self.reports[index..=through];
        let working = |report: &StepReport| self.is_mine(report) && !report.areas.is_empty();
        if !steps.iter().all(working) {
            return Vec::new();
        }
        let own: BTreeSet<QuestId> = steps
            .iter()
            .filter_map(|report| match *report.step.inner() {
                Step::Complete(quest) => Some(quest),
                _ => None,
            })
            .collect();
        let mut too: Vec<(QuestId, usize)> = Vec::new();
        for report in steps {
            let on_the_way = Self::en_route_objectives(report);
            let Some(member) = report.members.get(self.member) else {
                continue;
            };
            for done in &member.finished {
                if !own.contains(&done.0)
                    && !on_the_way.contains(done)
                    && !too.contains(done)
                    && self.did_with_its_work(report, *done)
                {
                    too.push(*done);
                }
            }
        }
        too
    }

    /// Whether a step's own work can have finished an objective of another quest: it hunted a
    /// mob that counts for it, or the objective takes no mob (its objects lie where it worked).
    fn did_with_its_work(&self, report: &StepReport, (id, index): (QuestId, usize)) -> bool {
        let Some(wanted) = self
            .dataset
            .quest(id)
            .and_then(|quest| quest.objectives.get(index))
        else {
            return false;
        };
        let from_mobs = match wanted {
            Objective::Kill { .. } | Objective::KillAny { .. } => true,
            Objective::Collect { item, .. } => self.dataset.item(*item).is_some_and(|item| {
                !item
                    .sources
                    .iter()
                    .any(|source| matches!(source, ItemSource::Object { .. }))
            }),
            _ => false,
        };
        !from_mobs
            || report
                .hunted
                .iter()
                .any(|(npc, _)| self.counts_for(*npc, wanted))
    }

    /// The lines of objective `objective` of quest `id` that route steps `steps` finished along
    /// with their own work ([`Guide::finished_too`]): its `.complete` line and the mobs they
    /// killed for it.
    fn finished_lines(
        &self,
        id: QuestId,
        objective: usize,
        steps: std::ops::RangeInclusive<usize>,
    ) -> Vec<String> {
        let Some(wanted) = self
            .dataset
            .quest(id)
            .and_then(|quest| quest.objectives.get(objective))
        else {
            return Vec::new();
        };
        let mut found: Vec<NpcId> = Vec::new();
        for (npc, _) in self.reports[steps].iter().flat_map(|report| &report.hunted) {
            if self.counts_for(*npc, wanted) && !found.contains(npc) {
                found.push(*npc);
            }
        }
        let mut lines = vec![self.objective_line(id, objective, wanted)];
        lines.extend(self.mob_lines(wanted, &found));
        lines
    }

    /// Whether route step `report` works on a quest whose every objective earlier steps
    /// finished and listed (`shown`: by their work, see [`Guide::finished_too`], or by kills
    /// on the way, in a step on the walk), with nothing left for it to do ([`nothing_left`]).
    /// The guide leaves it out.
    fn done_before(&self, report: &StepReport, shown: &BTreeSet<(QuestId, usize)>) -> bool {
        let Step::Complete(id) = *report.step.inner() else {
            return false;
        };
        nothing_left(report)
            && self.dataset.quest(id).is_some_and(|quest| {
                !quest.objectives.is_empty()
                    && (0..quest.objectives.len()).all(|objective| shown.contains(&(id, objective)))
            })
    }

    /// Where steps `steps` worked, for the one step doing them all when their reports don't
    /// say which part where ([`Guide::stops`]): each one's camps when its kills roamed, else
    /// where it ended; but those within `LOOP_YARDS` of one before.
    fn work_spots(&self, steps: std::ops::RangeInclusive<usize>) -> Vec<Position> {
        let spots: Vec<Position> = self.reports[steps]
            .iter()
            .flat_map(|report| {
                if report.waypoints.is_empty() {
                    std::slice::from_ref(&report.position)
                } else {
                    report.waypoints.as_slice()
                }
            })
            .copied()
            .collect();
        spread(&spots)
    }

    /// `text`, with a `REPORT_MARK` line before each route step's from `first` on, with each
    /// step's place in a group's plan ([`STEP_TAG`]) after its `step` line, and the marks kept
    /// only when `marked`. A route step that does the work of those after it up to the one
    /// `joined` gives (see [`Guide::worked_with`]) takes their place in the plan too.
    fn placed(
        &self,
        text: &str,
        first: usize,
        marked: bool,
        joined: &BTreeMap<usize, usize>,
    ) -> String {
        let together = (self.group_size() > 1).then(|| {
            let mut spans = self.together_spans();
            for (&index, &through) in joined {
                if let Some(&(_, end)) = spans.get(through)
                    && let Some(span) = spans.get_mut(index)
                {
                    span.1 = end;
                }
            }
            spans
        });
        let mut out = String::with_capacity(text.len() + text.len() / 8);
        let mut index: Option<usize> = None;
        for line in text.lines() {
            if line == REPORT_MARK {
                index = Some(index.map_or(first, |index| index + 1));
                if marked {
                    let _ = writeln!(out, "{line}");
                }
                continue;
            }
            let _ = writeln!(out, "{line}");
            if line == "step"
                && let Some((start, end)) = together
                    .as_ref()
                    .zip(index)
                    .and_then(|(together, index)| together.get(index))
            {
                let _ = writeln!(out, "    {STEP_TAG} {start} {end}");
            }
        }
        out
    }

    /// For each route step, the seconds of the plan done together before it and once it's
    /// done: every step's but those someone does alone, while the others wait (they take none).
    fn together_spans(&self) -> Vec<(u32, u32)> {
        let mut seconds = 0.0_f32;
        self.reports
            .iter()
            .map(|report| {
                let start = seconds.round() as u32;
                if !matches!(report.step, Step::Alone(..)) {
                    seconds += report.seconds;
                }
                (start, seconds.round() as u32)
            })
            .collect()
    }

    /// A waypoint loop round `spots`, as RestedXP's own guides do where kills roam.
    fn write_loop(&self, out: &mut String, spots: &[Position]) {
        let Some(first) = spots.first() else {
            return;
        };
        let _ = writeln!(out, "    #loop");
        let _ = writeln!(out, "    {},0", self.goto(first));
        for spot in spots {
            let _ = writeln!(out, "    {},{LOOP_YARDS},0", self.goto(spot));
        }
    }

    /// The `.complete` lines of `objectives`, each with the mobs killed for it on the way to
    /// `report`'s step.
    fn write_objectives(&self, out: &mut String, report: &StepReport, objectives: &Objectives) {
        for (quest, index) in objectives.iter().copied() {
            if let Some(objective) = self
                .dataset
                .quest(quest)
                .and_then(|data| data.objectives.get(index))
            {
                let _ = writeln!(out, "    {}", self.objective_line(quest, index, objective));
                let found: Vec<NpcId> = report
                    .en_route
                    .iter()
                    .filter(|kills| kills.objectives.contains(&(quest, index)))
                    .map(|kills| kills.npc)
                    .collect();
                for line in self.mob_lines(objective, &found) {
                    let _ = writeln!(out, "    {line}");
                }
            }
        }
    }

    /// The mobs the route killed for objective `objective` of quest `id` by the end of step
    /// `index`, counted from the quest's accept: on the way, and by the step's own work (for
    /// an item, the mob the simulator chose to loot it from).
    fn killed_for(&self, id: QuestId, objective: usize, index: usize) -> Vec<NpcId> {
        let from = self.reports[..index]
            .iter()
            .rposition(|report| *report.step.inner() == Step::Accept(id))
            .map_or(0, |accept| accept + 1);
        let mut found = Vec::new();
        for report in &self.reports[from..=index] {
            let on_the_way = report
                .en_route
                .iter()
                .filter(|kills| kills.objectives.contains(&(id, objective)))
                .map(|kills| kills.npc);
            let hunted = report
                .hunted
                .iter()
                .filter(|(_, objectives)| objectives.contains(&(id, objective)))
                .map(|(npc, _)| *npc);
            for npc in on_the_way.chain(hunted) {
                if !found.contains(&npc) {
                    found.push(npc);
                }
            }
        }
        found
    }

    /// The mobs to kill for an objective, for RestedXP's list of them beside the guide:
    /// `.mob`, or `.unitscan` for a named one (the one to kill, the one carrying the one
    /// item, rare, or at most two spawns), which also calls out when it is near. Hidden markers the game counts by stay out. Each is tied to the objective's line before it (`+`), so it leaves
    /// the list once the objective is done, as in RestedXP's own guides (the player: "It
    /// helps a lot when looking for named mobs"). A kill objective's own mobs, those of a
    /// choice that the route killed (or the first few); an item's, those the route killed
    /// for it (`found`).
    fn mob_lines(&self, objective: &Objective, found: &[NpcId]) -> Vec<String> {
        let mobs: Vec<NpcId> = match objective {
            Objective::Kill { npc, .. } => vec![*npc],
            Objective::KillAny { npcs, .. } => {
                let killed: Vec<NpcId> = npcs
                    .iter()
                    .filter(|npc| found.contains(npc))
                    .copied()
                    .collect();
                if killed.is_empty() {
                    npcs.clone()
                } else {
                    killed
                }
            }
            Objective::Collect { .. } => found.to_vec(),
            _ => Vec::new(),
        };
        // The one to kill (Farmer Getz, whatever his spawns), or the one carrying the one item
        // (Besseleth's Fang, 88%; Venture Co. Operators drop their blueprints 29% of the time).
        let one = |npc: NpcId| match objective {
            Objective::Kill { count, .. } => count.value == 1,
            Objective::Collect { item, count } if count.value == 1 => {
                self.dataset.item(*item).is_some_and(|item| {
                    item.sources.iter().any(|source| match source {
                        ItemSource::Drop { npc: from, chance } => {
                            *from == npc && chance.value.chance >= NAMED_DROP
                        }
                        _ => false,
                    })
                })
            }
            _ => false,
        };
        mobs.into_iter()
            .filter_map(|npc| self.dataset.npc(npc))
            .filter(|npc| !marker(&npc.name))
            .take(MOB_LIST)
            .map(|npc| {
                let named = one(npc.id)
                    || matches!(npc.rank, model::Rank::Rare | model::Rank::RareElite)
                    || (1..=NAMED_SPAWNS).contains(&npc.spawns.len());
                let kind = if named { "unitscan" } else { "mob" };
                format!(".{kind} +{}", clean(&npc.name))
            })
            .collect()
    }

    /// A reminder shown alongside the steps up to the one labelled `until`: kill these on the
    /// way, for `objectives`.
    fn write_reminder(
        &self,
        out: &mut String,
        report: &StepReport,
        objectives: &BTreeSet<(QuestId, usize)>,
        until: &str,
    ) {
        let _ = writeln!(out, "step");
        let _ = writeln!(out, "    #sticky");
        let _ = writeln!(out, "    #completewith {until}");
        let _ = writeln!(
            out,
            "    >>Kill {} en route",
            clean(&self.mobs_for(report, Some(objectives)))
        );
        self.write_objectives(out, report, objectives);
    }

    /// The same for what `stops` finish, up to the first of them, labelled `until`: kills on
    /// the way still count until then. The mobs at the places themselves first, then those the
    /// route killed for it, the last first: the ones nearest here.
    fn write_rest_reminder(&self, out: &mut String, stops: &[Stop], until: &str) {
        let mut mobs: Vec<NpcId> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        for (&(index, objective), near) in stops.iter().flat_map(|stop| &stop.rest) {
            let Step::Complete(id) = *self.reports[index].step.inner() else {
                continue;
            };
            let Some(wanted) = self
                .dataset
                .quest(id)
                .and_then(|quest| quest.objectives.get(objective))
            else {
                continue;
            };
            let mut found = near.clone();
            for npc in self.killed_for(id, objective, index).into_iter().rev() {
                if !found.contains(&npc) {
                    found.push(npc);
                }
            }
            if found.is_empty() {
                continue;
            }
            lines.push(self.objective_line(id, objective, wanted));
            lines.extend(self.mob_lines(wanted, &found));
            for npc in found {
                if !mobs.contains(&npc) {
                    mobs.push(npc);
                }
            }
        }
        if lines.is_empty() {
            return;
        }
        let _ = writeln!(out, "step");
        let _ = writeln!(out, "    #sticky");
        let _ = writeln!(out, "    #completewith {until}");
        let _ = writeln!(
            out,
            "    >>Kill {} en route",
            clean(&self.names(&mobs, "and"))
        );
        for line in lines {
            let _ = writeln!(out, "    {line}");
        }
    }

    /// The step of their own for kills on the way that nothing later comes back for.
    fn write_kill_step(&self, out: &mut String, report: &StepReport, step: &KillStep) {
        let _ = writeln!(out, "step");
        if step.earlier {
            let _ = writeln!(out, "    #label {}", step.label);
        }
        match step.spots.as_slice() {
            [] => {}
            [spot] => {
                let _ = writeln!(out, "    {}", self.goto(spot));
            }
            spots => self.write_loop(out, spots),
        }
        let _ = writeln!(
            out,
            "    >>Kill {}",
            clean(&self.mobs_for(report, Some(&step.objectives)))
        );
        self.write_objectives(out, report, &step.objectives);
    }

    /// Steps of their own on the walk before a step's spot or ride, where the way passes from
    /// one place to another and the arrow alone, pointing straight at the step, doesn't show
    /// how: "Take the elevator" where one is boarded, "Open the door with the Key to Searing
    /// Gorge" at a locked door, and "Out of Undercity into Tirisfal Glades" where the walk
    /// crosses into another zone (a city's gate, a pass). Not every turn: "It would be enough
    /// with "take elevator", "take zeppelin", "enter city", "exit city", "enter cave", "exit
    /// cave"". Before a flight only the elevators and doors: "Flying with flight master
    /// already has one" (its step's arrow).
    fn write_walk(&self, out: &mut String, index: usize, group: usize) {
        let flight = matches!(
            self.reports
                .get(index)
                .and_then(|report| report.rides.get(group)),
            Some(sim::Ride::Fly { .. })
        );
        for (spot, passage) in self.passages(index, group) {
            let goto = self.goto(&spot);
            if !goto.starts_with(".goto") {
                continue;
            }
            match passage {
                Passage::Elevator => {
                    let _ = writeln!(out, "step");
                    let _ = writeln!(out, "    {goto},{ELEVATOR_YARDS} >>Take the elevator");
                }
                Passage::Door { key } => {
                    let _ = writeln!(out, "step");
                    let _ = writeln!(
                        out,
                        "    {goto},{ELEVATOR_YARDS} >>{}",
                        clean(&format!("Open the door with the {key}"))
                    );
                }
                Passage::Border { from, to } if !flight => {
                    let _ = writeln!(out, "step");
                    let _ = writeln!(
                        out,
                        "    {goto},{BORDER_YARDS} >>{}",
                        clean(&format!("Out of {from} into {to}"))
                    );
                }
                Passage::Border { .. } => {}
            }
        }
    }

    /// Where run `group` of step `index` (the walk to ride `group`, or after the last ride to
    /// the step's spot, up to its first camp) passes from one place to another, in order:
    /// where it boards an elevator, and where it crosses into another zone and stays there for
    /// `BORDER_STAY` yards (zones are told by their spawns, so a way along a border wavers),
    /// unless that is within `BORDER_CLEAR` yards of the walk's ends (the step is right there)
    /// or of an elevator (which says as much).
    fn passages(&self, index: usize, group: usize) -> Vec<(Position, Passage)> {
        let (Some(report), Some(start)) = (self.reports.get(index), self.walk_start(index, group))
        else {
            return Vec::new();
        };
        let mut points: Vec<Position> = report
            .trail
            .iter()
            .filter(|(ride, _)| *ride as usize == group)
            .map(|(_, at)| *at)
            .collect();
        // At work: only the way there, up to the first camp, not the running between camps.
        if group == report.rides.len()
            && let Some(cut) = points.iter().position(|at| {
                report.areas.iter().any(|area| {
                    area.center
                        .distance(at)
                        .is_some_and(|distance| distance <= area.radius)
                })
            })
        {
            points.truncate(cut + 1);
        }
        let path: Vec<Position> = std::iter::once(start).chain(points).collect();
        // Points along the way every `BORDER_SAMPLE` yards or less, each with the yards walked
        // to it; and where elevators are boarded or locked doors opened, with the yards walked
        // to them.
        let mut samples = vec![(start, 0.0)];
        let mut elevators = Vec::new();
        let mut walked = 0.0;
        for pair in path.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if report.elevators.contains(&(from, to)) {
                elevators.push((from, walked, Passage::Elevator));
            }
            if let Some((.., key)) = report
                .doors
                .iter()
                .find(|(near, far, _)| (*near, *far) == (from, to))
            {
                let key = self
                    .dataset
                    .item(*key)
                    .map_or_else(|| format!("key ({key})"), |item| item.name.clone());
                elevators.push((from, walked, Passage::Door { key }));
            }
            let length = from.distance(&to).unwrap_or(0.0);
            let count = (length / BORDER_SAMPLE).ceil().max(1.0) as usize;
            for step in 1..=count {
                let part = step as f32 / count as f32;
                let at = Position::new(
                    to.map,
                    from.x + (to.x - from.x) * part,
                    from.y + (to.y - from.y) * part,
                );
                samples.push((at, walked + length * part));
            }
            walked += length;
        }
        let zones: Vec<Option<model::UiMapId>> = samples
            .iter()
            .map(|(at, _)| self.dataset.zone_at(at).map(|(zone, ..)| zone.id))
            .collect();
        let near = |yards: f32, places: &[(Position, f32, Passage)]| {
            places
                .iter()
                .any(|(_, at, _)| (at - yards).abs() <= BORDER_CLEAR)
        };
        let name =
            |zone: model::UiMapId| self.dataset.zones.get(&zone).map(|zone| zone.name.clone());
        let mut passages: Vec<(f32, Position, Passage)> = elevators
            .iter()
            .map(|(at, yards, passage)| (*yards, *at, passage.clone()))
            .collect();
        let mut current = zones.iter().flatten().next().copied();
        for (sample, zone) in zones.iter().enumerate() {
            let Some(zone) = *zone else {
                continue;
            };
            if Some(zone) == current {
                continue;
            }
            // In the zone (or none) for `BORDER_STAY` yards from here, or to the walk's end.
            let (spot, yards) = samples[sample];
            let stays = samples[sample..]
                .iter()
                .zip(&zones[sample..])
                .take_while(|((_, at), _)| *at <= yards + BORDER_STAY)
                .all(|(_, found)| found.is_none_or(|found| found == zone));
            if !stays {
                continue;
            }
            let left = current.replace(zone);
            if yards < BORDER_CLEAR || walked - yards < BORDER_CLEAR || near(yards, &elevators) {
                continue;
            }
            if let (Some(from), Some(to)) = (left.and_then(name), name(zone)) {
                passages.push((yards, spot, Passage::Border { from, to }));
            }
        }
        passages.sort_by(|a, b| a.0.total_cmp(&b.0));
        passages
            .into_iter()
            .map(|(_, spot, passage)| (spot, passage))
            .collect()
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

    /// What a transport route is: a boat unless the dataset says otherwise.
    fn transport_kind(&self, route: &str) -> model::TransportKind {
        self.dataset
            .transports
            .iter()
            .find(|transport| transport.route == route)
            .map_or(model::TransportKind::Boat, |transport| transport.kind)
    }

    /// The NPC talked to for a transport route, where no portal is stepped into
    /// ([`model::Transport::npc`]): their name.
    fn transport_npc(&self, route: &str) -> Option<String> {
        self.dataset
            .transports
            .iter()
            .find(|transport| transport.route == route)
            .and_then(|transport| transport.npc)
            .map(|npc| self.npc_name(npc))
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
                let kind = match self.transport_kind(route) {
                    model::TransportKind::Boat => "boat",
                    model::TransportKind::Zeppelin => "zeppelin",
                    model::TransportKind::Airship => "airship",
                    // Step in: it goes one place only. Or ask its NPC.
                    model::TransportKind::Portal => {
                        if let Some(npc) = self.transport_npc(route) {
                            return format!("Talk to {npc} to be teleported to {route}");
                        }
                        return match self.dataset.zone_at(to) {
                            Some((zone, ..)) => format!("Take the portal to {}", zone.name),
                            None => format!("Take the portal ({route})"),
                        };
                    }
                };
                match self.dataset.zone_at(to) {
                    Some((zone, ..)) => format!("Take the {kind} ({route}) to {}", zone.name),
                    None => format!("Take the {kind} ({route})"),
                }
            }
            // A mage's portal, for the whole group: "Portal to Undercity".
            sim::Ride::Teleport { spell, .. } if spell.starts_with("Portal") => {
                spell.replacen(':', " to", 1)
            }
            sim::Ride::Teleport { spell, .. } => format!("Cast {spell}"),
        }
    }

    /// "If the kills on the way weren't enough: Collect Beast Entrails (x15) from Mature
    /// Paletusk — Riverglades 72.1, 30.5": the places to finish parts of step `index`'s quest
    /// that nothing was expected to be left of.
    fn rest_text(&self, index: usize) -> Option<String> {
        let Step::Complete(id) = *self.reports[index].step.inner() else {
            return None;
        };
        let quest = self.dataset.quest(id)?;
        let parts: Vec<String> = self
            .stops(index..=index)
            .iter()
            .filter(|stop| stop.spare)
            .map(|stop| {
                let work: Vec<String> = stop
                    .rest
                    .iter()
                    .filter_map(|((_, objective), mobs)| {
                        let objective = quest.objectives.get(*objective)?;
                        let text = self.objective_text(objective);
                        Some(match objective {
                            Objective::Collect { .. } if !mobs.is_empty() => {
                                format!("{text} from {}", self.names(mobs, "or"))
                            }
                            _ => text,
                        })
                    })
                    .collect();
                format!(
                    "{} — {}",
                    work.join("; "),
                    self.places_of(&spread(&stop.spots))
                )
            })
            .collect();
        (!parts.is_empty()).then(|| {
            format!(
                "If the kills on the way weren't enough: {}",
                parts.join("; ")
            )
        })
    }

    /// Where a step happens: its position, or the camps visited in order when kills roamed
    /// ("Mulgore 39.1, 68.7 → 41.0, 70.2").
    fn places(&self, index: usize) -> String {
        let report = &self.reports[index];
        // Every place a quest's parts are done at, not only the last.
        let stops = self.stops(index..=index);
        let worked: Vec<Position> = stops
            .iter()
            .filter(|stop| !stop.spare)
            .flat_map(|stop| spread(&stop.spots))
            .collect();
        if !worked.is_empty() {
            return self.places_of(&worked);
        }
        if report.waypoints.is_empty() {
            return self.place(&report.position);
        }
        self.places_of(&report.waypoints)
    }

    /// These points in order, the zone's name where it changes.
    fn places_of(&self, points: &[Position]) -> String {
        let mut zone = None;
        let mut parts = Vec::new();
        for waypoint in points {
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

    /// A point as RestedXP's own Forever guides give one: the zone's map number and the
    /// continent, then world coordinates (y before x, as RestedXP reads them): `.goto
    /// 1439/1,533.43,6399.55` is Laird in Auberdine. Not the zone's name: RestedXP looks names
    /// up in a table of its own, which lacks Forever's Riverglades, Mount Hyjal and Shen'dralas,
    /// and skipped a step there it couldn't place (the player: "Step 20 was to go to
    /// riverglades, but restedxp skipped it").
    fn goto(&self, position: &Position) -> String {
        match self.dataset.zone_at(position) {
            Some((zone, ..)) => format!(
                ".goto {}/{},{:.2},{:.2}",
                zone.id.0, position.map.0, position.y, position.x
            ),
            None => "-- (no zone map for this position)".to_owned(),
        }
    }

    /// What quest `id`'s work at step `index` needs first (The Sacred Flame's Etched Phial):
    /// ticked once looted, and kept ticked once the work has used it up (tied to every
    /// objective, flag 4: done when they are), with the mobs it was hunted from.
    fn needs_lines(&self, id: QuestId, index: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let Some(quest) = self.dataset.quest(id) else {
            return lines;
        };
        let objectives = ((1_u32 << quest.objectives.len().min(8)) - 1).max(1);
        for item in quest
            .needs
            .iter()
            .filter_map(|item| self.dataset.item(*item))
        {
            lines.push(format!(
                ".collect {},1,{},{objectives},4 >>{}",
                item.id.0,
                id.0,
                clean(&self.need_text(item, index).replace("**", ""))
            ));
            let found: Vec<NpcId> = self.reports[index]
                .hunted
                .iter()
                .map(|(npc, _)| *npc)
                .filter(|npc| {
                    item.sources.iter().any(
                        |source| matches!(source, ItemSource::Drop { npc: from, .. } if from == npc),
                    )
                })
                .collect();
            let wanted = Objective::Collect {
                item: item.id,
                count: model::Sourced::new(1, model::Source::Heuristic),
            };
            lines.extend(self.mob_lines(&wanted, &found));
        }
        lines
    }

    /// The lines of `objectives` of quest `id`, worked at step `index`: each one's `.complete`
    /// with its mobs, then the items to use. At `stop`: those it finishes list the mobs there
    /// ([`Stop::rest`]), and say to kill them for the rest when that is all it is for.
    fn quest_lines(
        &self,
        id: QuestId,
        objectives: impl IntoIterator<Item = usize>,
        index: usize,
        stop: &Stop,
    ) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let Some(quest) = self.dataset.quest(id) else {
            return lines;
        };
        let report = &self.reports[index];
        let objectives: Vec<(usize, &Objective)> = objectives
            .into_iter()
            .filter_map(|index| Some((index, quest.objectives.get(index)?)))
            .collect();
        for &(objective_index, objective) in &objectives {
            let text = self.work_text(objective, report);
            if text != self.objective_text(objective) {
                lines.push(format!(">>{}", clean(&text)));
            }
            let rest = stop.rest.get(&(index, objective_index));
            if let Some(mobs) = rest
                && stop.spare
                && matches!(objective, Objective::Collect { .. })
                && !mobs.is_empty()
            {
                lines.push(format!(
                    ">>Kill {} for the rest",
                    clean(&self.names(mobs, "or"))
                ));
            }
            lines.push(self.objective_line(id, objective_index, objective));
            let found = match rest {
                Some(mobs) => mobs.clone(),
                None => self.killed_for(id, objective_index, index),
            };
            lines.extend(self.mob_lines(objective, &found));
        }
        // Items used on creatures (a Taming Rod): a button for the item, and the creature to
        // target. Items used at a spot (Valuable Vantages' vials): a button.
        for (_, objective) in objectives {
            if let Some(line) = self.use_there(objective) {
                lines.push(line);
            }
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
    }

    /// "Mature Paletusk or Plains Coyote" (`word` "or"): the first few of these mobs' names.
    fn names(&self, mobs: &[NpcId], word: &str) -> String {
        let names: Vec<&str> = mobs
            .iter()
            .filter_map(|npc| self.dataset.npc(*npc))
            .filter(|npc| !marker(&npc.name))
            .take(MOB_LIST)
            .map(|npc| npc.name.as_str())
            .collect();
        listed(&names, word)
    }

    /// The places route steps `steps` work at, for a guide step each: a quest's parts done far
    /// apart (Voodoo Dues' two mobs, 420 yards from each other) and the place to finish one
    /// that kills on the way were expected to do ([`sim::ObjectiveWork::spare`]), last, once
    /// every chance to do it on the way is past. Parts on the same ground, or within
    /// [`APART_YARDS`], share a place, whichever of the steps they are of. Empty when the
    /// steps' reports don't say (not a quest's work).
    fn stops(&self, steps: std::ops::RangeInclusive<usize>) -> Vec<Stop> {
        let mut stops: Vec<Stop> = Vec::new();
        for index in steps.clone() {
            let report = &self.reports[index];
            let Step::Complete(id) = *report.step.inner() else {
                return Vec::new();
            };
            for work in &report.work {
                if work.spare && !self.counted_on(id, work.objective, index) {
                    continue;
                }
                let mut stop = Stop {
                    work: vec![(index, work.objective)],
                    spots: work.spots.clone(),
                    areas: work.areas.clone(),
                    spare: work.spare,
                    rest: BTreeMap::new(),
                };
                if let Some(objective) = work.objective.filter(|_| work.spare) {
                    stop.rest.insert((index, objective), work.mobs.clone());
                }
                // Into the first place it is at, with the others it is at too.
                let mut kept: Vec<Stop> = Vec::new();
                let mut joined: Option<usize> = None;
                for other in stops {
                    match joined {
                        _ if !other.near(&stop) => kept.push(other),
                        Some(at) => kept[at].join(other),
                        None => {
                            joined = Some(kept.len());
                            kept.push(other);
                        }
                    }
                }
                match joined {
                    Some(at) => kept[at].join(stop),
                    None => kept.push(stop),
                }
                stops = kept;
            }
        }
        stops.sort_by_key(|stop| stop.spare);
        // What no place has (done before the guide starts, or to buy): with the first.
        let listed: BTreeSet<(usize, Option<usize>)> = stops
            .iter()
            .flat_map(|stop| stop.work.iter().copied())
            .collect();
        if let Some(first) = stops.first_mut() {
            for index in steps {
                let Step::Complete(id) = *self.reports[index].step.inner() else {
                    continue;
                };
                let Some(quest) = self.dataset.quest(id) else {
                    continue;
                };
                first.work.extend(
                    std::iter::once(None)
                        .filter(|_| !quest.needs.is_empty())
                        .chain((0..quest.objectives.len()).map(Some))
                        .map(|objective| (index, objective))
                        .filter(|work| !listed.contains(work)),
                );
            }
        }
        for stop in &mut stops {
            stop.work.sort_unstable();
        }
        stops
    }

    /// Whether the plan did objective `objective` of quest `id` by step `index`, rather than
    /// the character having it done when the guide starts: then the plan's kills may come
    /// short.
    fn counted_on(&self, id: QuestId, objective: Option<usize>, index: usize) -> bool {
        objective.is_some_and(|objective| {
            self.reports[..=index].iter().any(|report| {
                report
                    .members
                    .iter()
                    .any(|member| member.finished.contains(&(id, objective)))
            })
        })
    }

    /// The lines of what is done at `stop`.
    fn stop_lines(&self, stop: &Stop) -> Vec<String> {
        let mut lines = Vec::new();
        let steps: BTreeSet<usize> = stop.work.iter().map(|(index, _)| *index).collect();
        for index in steps {
            let Step::Complete(id) = *self.reports[index].step.inner() else {
                continue;
            };
            let here = || {
                stop.work
                    .iter()
                    .filter(move |(step, _)| *step == index)
                    .map(|(_, objective)| *objective)
            };
            if here().any(|objective| objective.is_none()) {
                lines.extend(self.needs_lines(id, index));
            }
            lines.extend(self.quest_lines(id, here().flatten(), index, stop));
        }
        lines
    }

    /// The place among `stops` where steps `steps` killed for objective `objective` of
    /// another quest, `quest` ([`Guide::finished_too`]): the last whose work hunted a mob that
    /// counts for it, else the last one worked.
    fn stop_of(
        &self,
        stops: &[Stop],
        steps: std::ops::RangeInclusive<usize>,
        (quest, objective): (QuestId, usize),
    ) -> usize {
        let worked = stops
            .iter()
            .rposition(|stop| !stop.spare)
            .unwrap_or_default();
        let Some(wanted) = self
            .dataset
            .quest(quest)
            .and_then(|quest| quest.objectives.get(objective))
        else {
            return worked;
        };
        let mut found = None;
        for index in steps {
            let report = &self.reports[index];
            for (_, during) in report
                .hunted
                .iter()
                .filter(|(npc, _)| self.counts_for(*npc, wanted))
            {
                let at = stops.iter().rposition(|stop| {
                    stop.work.iter().any(|&(step, objective)| {
                        step == index
                            && objective.is_some_and(|objective| {
                                during.iter().any(|&(id, worked)| {
                                    Step::Complete(id) == *report.step.inner()
                                        && worked == objective
                                })
                            })
                    })
                });
                found = found.max(at);
            }
        }
        found.unwrap_or(worked)
    }

    /// Whether killing `npc` counts for an objective, or may drop its item.
    fn counts_for(&self, npc: NpcId, wanted: &Objective) -> bool {
        match wanted {
            Objective::Kill { npc: target, .. } => *target == npc,
            Objective::KillAny { npcs, .. } => npcs.contains(&npc),
            Objective::Collect { item, .. } => self.dataset.item(*item).is_some_and(|item| {
                item.sources.iter().any(
                    |source| matches!(source, ItemSource::Drop { npc: from, .. } if *from == npc),
                )
            }),
            _ => false,
        }
    }

    fn rxp_lines(&self, index: usize) -> Vec<String> {
        let step = self.reports[index].step.inner();
        // The book in the bags, without the quest's id: RestedXP would offer it as an item to
        // use to start a quest.
        if let Step::Accept(id) = step
            && let Some(book) = self.hand_in_book(*id)
        {
            return vec![format!(
                ".collect {},1 >>{}",
                book.id.0,
                clean(
                    &self
                        .pick_up_text(book, &self.reports[index].position)
                        .replace("**", "")
                )
            )];
        }
        match step {
            Step::Accept(id) => {
                let accept = format!(
                    ".accept {} >>Accept {}{}",
                    id.0,
                    clean(&self.quest_name(*id)),
                    self.timed(*id)
                );
                match self.start_item(*id) {
                    // Looted at an earlier kill: only used.
                    Some(item) if self.reports[index].from_bags.contains(&item.id) => vec![
                        format!(
                            ".use {} >>Use {} to start the quest",
                            item.id.0,
                            clean(&item.name)
                        ),
                        accept,
                    ],
                    // Get the item, then use it: that opens the quest to accept. The mobs it
                    // was hunted from are listed to target (the player: "Mirage Mirror doesn't
                    // have a target").
                    Some(item) => {
                        let found: Vec<NpcId> = self.reports[index]
                            .hunted
                            .iter()
                            .map(|(npc, _)| *npc)
                            .filter(|npc| {
                                item.sources.iter().any(|source| {
                                    matches!(source, ItemSource::Drop { npc: from, .. } if from == npc)
                                })
                            })
                            .collect();
                        let wanted = Objective::Collect {
                            item: item.id,
                            count: model::Sourced::new(1, model::Source::Heuristic),
                        };
                        let mut lines = vec![format!(
                            ".collect {},1,{} >>Get {}{}",
                            item.id.0,
                            id.0,
                            clean(&item.name),
                            self.item_source(item, None)
                                .map(|source| format!(" ({})", clean(&source)))
                                .unwrap_or_default()
                        )];
                        lines.extend(self.mob_lines(&wanted, &found));
                        lines.push(format!(
                            ".use {} >>Use {} to start the quest",
                            item.id.0,
                            clean(&item.name)
                        ));
                        lines.push(accept);
                        lines
                    }
                    None => vec![accept],
                }
            }
            Step::Complete(id) => {
                let objectives = self
                    .dataset
                    .quest(*id)
                    .map_or(0, |quest| quest.objectives.len());
                let mut lines = self.needs_lines(*id, index);
                lines.extend(self.quest_lines(*id, 0..objectives, index, &Stop::default()));
                lines
            }
            Step::TurnIn(id) => vec![format!(
                ".turnin {} >>Turn in {}",
                id.0,
                clean(&self.quest_name(*id))
            )],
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
            // Back from an errand alone: the arrow, and who to go back to.
            Step::GoTo(_) if self.reports[index].rejoined => {
                vec![format!(
                    ">>{}",
                    clean(&self.describe(index).replace("**", ""))
                )]
            }
            // (`inner` has unwrapped steps done alone.)
            Step::GoTo(_) | Step::Alone(..) => Vec::new(),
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
            // Each ticked once it is in the bags: bought, and fetched from the mailbox.
            Step::Auction(npc) => {
                let report = &self.reports[index];
                let mut lines = vec![format!(".target {}", clean(&self.npc_name(*npc)))];
                for (quest, objective_index) in self.purchases(report) {
                    if let Some(objective) = self
                        .dataset
                        .quest(quest)
                        .and_then(|quest| quest.objectives.get(objective_index))
                    {
                        lines.push(format!(
                            ">>{} (for {})",
                            clean(&self.work_text(objective, report)),
                            clean(&self.quest_name(quest))
                        ));
                        lines.push(self.objective_line(quest, objective_index, objective));
                    }
                }
                lines
            }
            Step::Abandon(id) => vec![format!(
                ".abandon {} >>Abandon {}",
                id.0,
                clean(&self.quest_name(*id))
            )],
            // As RestedXP's own guides grind: done at the level, the mob listed beside it.
            Step::Grind(npc, level) => vec![
                format!(".xp {level} >>Grind to level {level}"),
                format!(".mob {}", clean(&self.npc_name(*npc))),
            ],
            // Ticked once the standing is reached: RestedXP's `.reputation <faction>,<standing>`.
            Step::Earn(npc, faction) => {
                let standing = self
                    .gate(*faction)
                    .map_or(Standing::Neutral, |(standing, _)| standing);
                vec![
                    format!(
                        ".reputation {},{} >>{}",
                        faction.0,
                        standing.name().to_lowercase(),
                        clean(&self.earn_text(*npc, *faction, index).replace("**", ""))
                    ),
                    format!(".mob {}", clean(&self.npc_name(*npc))),
                ]
            }
            // Ticked once the item is in the bags: what the summoning item is made from, with
            // the mobs it was looted from, then the summoning item, with a button for that.
            Step::Fetch(item) => {
                let mut lines = vec![format!(
                    ".collect {},1 >>{}",
                    item.0,
                    clean(&self.fetch_text(*item, index).replace("**", ""))
                )];
                if let Some((_, summon)) = self.summon_by(*item) {
                    if *item == summon.item {
                        lines.push(format!(".use {}", summon.from.0));
                    }
                    if *item == summon.from || self.fetched_at_once(summon, index) {
                        let wanted = Objective::Collect {
                            item: summon.from,
                            count: model::Sourced::new(1, model::Source::Heuristic),
                        };
                        let found: Vec<NpcId> = self.reports[index]
                            .hunted
                            .iter()
                            .map(|(npc, _)| *npc)
                            .collect();
                        lines.extend(self.mob_lines(&wanted, &found));
                    }
                }
                lines
            }
            // Done once every objective inside is, and the quests started inside are taken: each
            // accepted before its own work on the run (Willix the Importer's escort).
            Step::Dungeon(id) => {
                let report = &self.reports[index];
                let mut lines = vec![format!(
                    ">>{}",
                    self.dungeon_run_text(&clean(&self.dungeon_name(*id)))
                )];
                let accept = |quest: QuestId, lines: &mut Vec<String>| {
                    if let Some(item) = self.start_item(quest) {
                        lines.push(format!(
                            ".use {} >>Use {} to start the quest",
                            item.id.0,
                            clean(&item.name)
                        ));
                    }
                    lines.push(format!(
                        ".accept {} >>Accept {}",
                        quest.0,
                        clean(&self.quest_name(quest))
                    ));
                };
                let mut accepted: Vec<QuestId> = Vec::new();
                for &(quest, index) in &report.done_inside {
                    if let Some(objective) = self
                        .dataset
                        .quest(quest)
                        .and_then(|found| found.objectives.get(index))
                    {
                        if report.started.contains(&quest) && !accepted.contains(&quest) {
                            accept(quest, &mut lines);
                            accepted.push(quest);
                        }
                        lines.push(self.objective_line(quest, index, objective));
                        lines.extend(self.mob_lines(objective, &[]));
                    }
                }
                for &quest in &report.started {
                    if !accepted.contains(&quest) {
                        accept(quest, &mut lines);
                    }
                }
                lines
            }
        }
    }
}

/// Marks where each route step's text starts, while a group's guide is put together (see
/// `Guide::report_chunks`). Never in a guide.
const REPORT_MARK: &str = "\u{1}report";

/// RestedXP's name for a race (`<<`), as the client's `UnitRace` gives it (RestedXP reads
/// "Undead" as its "Scourge"); `None` for Skyborne, whose name it may not know.
fn rxp_race(race: model::Race) -> Option<&'static str> {
    use model::Race;
    match race {
        Race::Human => Some("Human"),
        Race::Dwarf => Some("Dwarf"),
        Race::Gnome => Some("Gnome"),
        Race::NightElf => Some("NightElf"),
        Race::Orc => Some("Orc"),
        Race::Troll => Some("Troll"),
        Race::Tauren => Some("Tauren"),
        Race::Undead => Some("Undead"),
        Race::SkyborneAlliance | Race::SkyborneHorde => None,
    }
}

/// What a RestedXP guide text is called and where it goes on to.
struct Header<'h> {
    name: &'h str,
    /// What RestedXP shows for it (`#displayname`, [`Naming::display`]): in its header, over
    /// the plan, and in the plan's submenu.
    display: Option<&'h str>,
    /// The plan the part belongs to (`#subgroup`): RestedXP lists a plan's parts in a submenu
    /// of their own, and shows it as the guide window's title.
    subgroup: Option<&'h str>,
    /// The guide after it (`#next`).
    next: Option<&'h str>,
    /// Whom it shows for (`<<`).
    shown_for: &'h str,
    /// Said on the last step: a split group's run to meet.
    meet: Option<&'h str>,
    /// The set line, after [`SET_PREFIX`] (see [`set_line`]).
    set: Option<&'h str>,
}

/// How a guide's RestedXP parts are named (`#name`). Names tell the parts apart: RestedXP
/// keeps its progress by name, and `#next` points to one.
enum Naming {
    /// Alone: the guide's name and tag, and ", part 2/3 (4-7)" for a part. The title is in
    /// the name, for [`Naming::plan`].
    Solo {
        name: String,
        tag: String,
        title: Option<Title>,
    },
    /// In a group, short enough for RestedXP's header: "Paladin & Mage 14-19 7c4fc4b+", the
    /// levels this character's own, and " (1/2)" for a part. With a title, it instead of the
    /// levels: "Paladin & Mage: Wailing Caverns 7c4fc4b+".
    Group {
        who: String,
        tag: String,
        title: Option<Title>,
    },
}

/// A title safe in the guide syntax ([`clean`]).
fn cleaned(title: &Title) -> Title {
    Title {
        name: clean(&title.name),
        dungeons: title.dungeons,
    }
}

/// The plan's name on its line of RestedXP's header ([`Naming::plan`]): `whole`, or, when it is
/// longer than [`HEADER_LINE`] and its title names several dungeons, with them counted instead:
/// "Paladin & Mage: 6 dungeons". Listed, six wrapped over five lines and covered the first
/// steps (the player: "Name is too long"). The parts' `#name`s keep the list: RestedXP keeps
/// its progress by name, and two plans for as many dungeons would share one.
fn header_line(whole: String, title: Option<&Title>) -> String {
    match title {
        Some(title) if title.dungeons > 1 && whole.chars().count() > HEADER_LINE => {
            whole.replacen(&title.name, &format!("{} dungeons", title.dungeons), 1)
        }
        _ => whole,
    }
}

impl Naming {
    /// The name of a part from level `levels.0` to `levels.1`: `part` is its number and how
    /// many there are, when there are several.
    fn name(&self, levels: (u8, u8), part: Option<(usize, usize)>) -> String {
        match (self, part) {
            (Naming::Solo { name, tag, .. }, None) => format!("{name} {tag}"),
            (Naming::Solo { name, tag, .. }, Some((number, of))) => {
                format!(
                    "{name} {tag}, part {number}/{of} ({}-{})",
                    levels.0, levels.1
                )
            }
            (
                Naming::Group {
                    who,
                    tag,
                    title: Some(title),
                },
                part,
            ) => match part {
                None => format!("{who}: {} {tag}", title.name),
                Some((number, of)) => format!("{who}: {} {tag} ({number}/{of})", title.name),
            },
            (Naming::Group { who, tag, .. }, None) => {
                format!("{who} {}-{} {tag}", levels.0, levels.1)
            }
            (Naming::Group { who, tag, .. }, Some((number, of))) => {
                format!("{who} {}-{} {tag} ({number}/{of})", levels.0, levels.1)
            }
        }
    }
}

impl Naming {
    /// The plan its parts belong to, for RestedXP's submenu (`#subgroup`), from level
    /// `levels.0` to `levels.1`: "Paladin & Mage 27-37", "Paladin & Mage: Wailing Caverns",
    /// the guide's name alone; several dungeons counted when listing them is too long for the
    /// header ([`header_line`]). A dungeon guide's is whose it is and its dungeons, a solo
    /// one's too: not "(from level 19)" after them, which the part's levels above it give. Without the version tag: the parts' names keep it, and a new
    /// plan for the same characters joins the same submenu until the old one goes (the player:
    /// "A way to clean up guides, this gets very confusing").
    fn plan(&self, levels: (u8, u8)) -> String {
        match self {
            Naming::Solo {
                name,
                title: Some(title),
                ..
            } => {
                let whose = name
                    .find(&title.name)
                    .map_or(name.as_str(), |at| &name[..at + title.name.len()]);
                header_line(whose.to_owned(), Some(title))
            }
            Naming::Solo { name, .. } => name.clone(),
            Naming::Group {
                who,
                title: Some(title),
                ..
            } => header_line(format!("{who}: {}", title.name), Some(title)),
            Naming::Group { who, .. } => format!("{who} {}-{}", levels.0, levels.1),
        }
    }

    /// What RestedXP shows for a part (`#displayname`), in its header over the plan
    /// ([`Naming::plan`]) and in the plan's submenu: its levels and tag, and " (1/3)" for a
    /// part: "27-31 5ce1b3a (1/3)". The plan below it says whose guide it is (the player, of
    /// "Paladin & Mage 27-31 5ce1b3a (1/3)" over "Paladin & Mage 27-37": "The guide names are
    /// really long again"). The `#name` stays whole: RestedXP keeps its progress by it, and
    /// `#next` and the addon find a part by it.
    fn display(&self, levels: (u8, u8), part: Option<(usize, usize)>) -> String {
        let (Naming::Solo { tag, .. } | Naming::Group { tag, .. }) = self;
        let (low, high) = levels;
        match part {
            None => format!("{low}-{high} {tag}"),
            Some((number, of)) => format!("{low}-{high} {tag} ({number}/{of})"),
        }
    }
}

/// Guide rows as Markdown, with a heading (`heading`, e.g. "##") at each new level.
fn write_rows(out: &mut String, rows: Vec<Row>, heading: &str) {
    let mut level = 0;
    for row in rows {
        if row.level != level {
            level = row.level;
            let _ = writeln!(out, "\n{heading} Level {level}\n");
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
        if let Some(note) = row.rest {
            let _ = writeln!(out, "   - {note}");
        }
    }
}

/// Where a walk passes from one place to another (see `Guide::passages`).
#[derive(Debug, Clone, PartialEq)]
enum Passage {
    /// An elevator is boarded here.
    Elevator,
    /// A locked door is opened here, with the key (its name).
    Door { key: String },
    /// The walk crosses from zone `from` into zone `to` here.
    Border { from: String, to: String },
}

/// How close (yards) counts as there for an elevator's step: RestedXP's `.goto` radius.
const ELEVATOR_YARDS: u16 = 8;
/// The same for a zone border's step.
const BORDER_YARDS: u16 = 20;
/// Zones are looked up along a walk at least this often (yards), by [`Dataset::zone_at`]: the
/// terrain's areas where the import read them, else the spawns of 50-yard cells.
const BORDER_SAMPLE: f32 = 10.0;
/// A walk crosses into a zone when it stays there this far (yards).
const BORDER_STAY: f32 = 60.0;
/// A border this near (yards) a walk's ends or an elevator gets no step of its own.
const BORDER_CLEAR: f32 = 40.0;
/// At most this many mobs per objective in RestedXP's list of mobs to kill.
const MOB_LIST: usize = 5;
/// A mob with at most this many spawns is a named one, to watch for (`.unitscan`).
const NAMED_SPAWNS: usize = 2;
/// A mob carrying a quest's one item at least this often is a named one too.
const NAMED_DROP: f32 = 0.5;
/// Kills on the way this close to a spot already in their step share its arrow.
const KILL_SPOT_YARDS: f32 = 30.0;
/// How close (yards) counts as there for a waypoint of a `#loop`. A step doing the work of
/// several (see `Guide::worked_with`) goes round their spots but those this close to one
/// before.
const LOOP_YARDS: u16 = 50;
/// A quest's parts done further apart than this (yards), and not on the same ground, are a
/// step each in RestedXP, with their own arrow (see `Guide::stops`).
const APART_YARDS: f32 = 100.0;

/// Quest objectives: quest and objective index.
type Objectives = BTreeSet<(QuestId, usize)>;

/// Whether a route step did nothing: no time, camp, spot, ride or kills on the way. A quest's
/// work step is so when earlier steps did all of it.
fn nothing_left(report: &StepReport) -> bool {
    report.seconds <= 0.0
        && report.areas.is_empty()
        && report.en_route.is_empty()
        && report.rides.is_empty()
}

/// `spots` in order, but those within `LOOP_YARDS` of one before.
fn spread(spots: &[Position]) -> Vec<Position> {
    let mut kept: Vec<Position> = Vec::new();
    for spot in spots {
        let near = kept.iter().any(|seen| {
            seen.distance(spot)
                .is_some_and(|yards| yards <= f32::from(LOOP_YARDS))
        });
        if !near {
            kept.push(*spot);
        }
    }
    kept
}

/// A place where route steps' work is done, for a guide step of its own ([`Guide::stops`]).
#[derive(Debug, Clone, Default)]
struct Stop {
    /// What is done there: route step, and objective of its quest (`None`: getting what the
    /// quest's work needs first).
    work: Vec<(usize, Option<usize>)>,
    /// Where the group stands, in the order visited.
    spots: Vec<Position>,
    areas: Vec<WorkArea>,
    /// Only to finish what kills on the way were expected to do.
    spare: bool,
    /// Those objectives here (route step and objective), with the mobs to kill for each.
    rest: BTreeMap<(usize, usize), Vec<NpcId>>,
}

impl Stop {
    /// Whether two places are one: on the same ground, or within `APART_YARDS`.
    fn near(&self, other: &Stop) -> bool {
        self.areas
            .iter()
            .any(|area| other.areas.iter().any(|seen| area.shares_ground(seen)))
            || self.spots.iter().any(|spot| {
                other.spots.iter().any(|seen| {
                    seen.distance(spot)
                        .is_some_and(|yards| yards <= APART_YARDS)
                })
            })
    }

    fn join(&mut self, other: Stop) {
        self.work.extend(other.work);
        self.spots.extend(other.spots);
        self.areas.extend(other.areas);
        self.rest.extend(other.rest);
        self.spare &= other.spare;
    }
}

/// A step of its own for kills on the way that nothing later comes back for, on run `group`
/// of the walk (a ride's number, as `StepReport::trail` counts them), at `spots`.
struct KillStep {
    objectives: BTreeSet<(QuestId, usize)>,
    group: usize,
    spots: Vec<Position>,
    /// Some were on an earlier run, before a ride: a reminder from the walk's start until
    /// this step, labelled `label`.
    earlier: bool,
    label: String,
}

/// A hidden NPC the game counts kills or visits by, not a mob to look for: Valuable
/// Vantages' three "Credit"s (its vantage points), "PvP Mine Credit Marker", "[DNT] Kill
/// Credit: Place Explosives".
fn marker(name: &str) -> bool {
    name.starts_with("[DNT]")
        || name
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "Credit")
}

/// How far along `path` the point nearest `at` is, in yards walked.
fn along(path: &[Position], at: &Position) -> f32 {
    let mut best = (f32::INFINITY, 0.0);
    let mut walked = 0.0;
    for pair in path.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let length = from.distance(&to).unwrap_or(0.0);
        let part = if length < 1.0 {
            0.0
        } else {
            (((at.x - from.x) * (to.x - from.x) + (at.y - from.y) * (to.y - from.y))
                / (length * length))
                .clamp(0.0, 1.0)
        };
        let nearest = Position::new(
            from.map,
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        );
        let offset = nearest.distance(at).unwrap_or(f32::INFINITY);
        if offset < best.0 {
            best = (offset, walked + length * part);
        }
        walked += length;
    }
    best.1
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

/// What a step's text in a guide says to do: its lines but the predicted level, which is each
/// character's own.
fn doing(chunk: &str) -> Vec<&str> {
    chunk
        .lines()
        .filter(|line| !line.trim_start().starts_with("-- predicted:"))
        .collect()
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::MapId;
    use model::Race;
    use model::UiMapId;
    use sim::Member;
    use sim::Members;
    use sim::Simulator;
    use sim::TimeModel;
    use sim::World;
    use testresult::TestResult;
    use travel::FlightAccess;

    use super::*;

    fn route() -> (Dataset, Settings, Vec<StepReport>) {
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All,
                start_level: 1,
                rested: 0,
            },
            Position::new(MapId(0), 400.0, 400.0),
        );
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
    fn teleports_are_cast_where_the_group_is() {
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                class: Class::Mage,
                start_level: 5,
                ..route().1.main().clone()
            },
            Position::new(MapId(0), 1400.0, 300.0),
        );
        let world = World::new(&data);
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::Accept(QuestId(90014)), Step::TurnIn(QuestId(90014))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Teleport test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert!(
            guide
                .markdown()
                .contains("   - Getting there: Cast Teleport: Highport"),
            "{}",
            guide.markdown()
        );
        // No .goto first: it's cast right where the group is.
        let lua = guide.restedxp_text();
        assert!(
            lua.contains("step\n    .zone 9002 >>Cast Teleport: Highport\n"),
            "{lua}"
        );
    }

    #[test]
    fn a_mages_portal_for_the_group_says_where_to() {
        let data = model::fixture::thornvale();
        let (_, mut settings, _) = pair_route();
        let character = |class: Class| Member {
            class,
            flights: FlightAccess::None,
            start_level: 6,
            ..settings.main().clone()
        };
        settings.members = Members::new(vec![character(Class::Warrior), character(Class::Mage)])
            .expect("one faction");
        let world = World::new(&data);
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::GoTo(Position::new(MapId(0), 6000.0, 2000.0))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Group portal test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert!(
            guide
                .markdown()
                .contains("   - Getting there: Portal to Highport\n"),
            "{}",
            guide.markdown()
        );
        let lua = guide.restedxp_text();
        assert!(lua.contains(".zone 9002 >>Portal to Highport\n"), "{lua}");
    }

    #[test]
    fn portals_are_stepped_into() {
        let mut data = model::fixture::thornvale();
        // A portal from Magistrate Corwin's square in Brookmere to Highport's docks.
        data.transports.push(model::Transport {
            kind: model::TransportKind::Portal,
            route: "Brookmere - Highport portal".to_owned(),
            from: Position::new(MapId(0), 1410.0, 300.0),
            to: Position::new(MapId(0), 6000.0, 2010.0),
            faction: None,
            faction_source: None,
            npc: None,
            loading_screen: false,
        });
        let settings = Settings::solo(
            Member {
                class: Class::Warrior,
                flights: FlightAccess::None,
                start_level: 5,
                ..route().1.main().clone()
            },
            Position::new(MapId(0), 1400.0, 300.0),
        );
        let world = World::new(&data);
        // Shipment to Highport, from Corwin to Dockmaster Pell.
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::Accept(QuestId(90014)), Step::TurnIn(QuestId(90014))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Portal test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert!(
            guide
                .markdown()
                .contains("   - Getting there: Take the portal to Highport"),
            "{}",
            guide.markdown()
        );
        // Walked to, then stepped into.
        let lua = guide.restedxp_text();
        assert!(
            lua.contains(
                ".zone 9002 >>Take the portal to Highport
"
            ),
            "{lua}"
        );
        // On the map, a jump like a teleport's, not a sailing line.
        let map = guide.map();
        let legs: Vec<&map::MapLeg> = map.steps.iter().flat_map(|step| &step.path).collect();
        assert!(
            legs.iter().any(|leg| leg.kind == map::LegKind::Hearth
                && leg.to == Position::new(MapId(0), 6000.0, 2010.0)),
            "{legs:?}"
        );
        assert!(!legs.iter().any(|leg| leg.kind == map::LegKind::Sail));
    }

    #[test]
    fn an_npc_teleport_says_whom_to_talk_to() {
        let mut data = model::fixture::thornvale();
        // Tinker Fizzwick at the abbey teleports to Highport's docks.
        data.transports.push(model::Transport {
            kind: model::TransportKind::Portal,
            route: "Highport's docks".to_owned(),
            from: Position::new(MapId(0), 420.0, 420.0),
            to: Position::new(MapId(0), 6000.0, 2010.0),
            faction: None,
            faction_source: None,
            npc: Some(model::NpcId(90127)),
            loading_screen: false,
        });
        let settings = Settings::solo(
            Member {
                class: Class::Warrior,
                flights: FlightAccess::None,
                start_level: 5,
                ..route().1.main().clone()
            },
            Position::new(MapId(0), 400.0, 400.0),
        );
        let world = World::new(&data);
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[Step::GoTo(Position::new(MapId(0), 6000.0, 2010.0))])
            .expect("route runs")
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Teleport test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let text = "Talk to Tinker Fizzwick to be teleported to Highport's docks";
        assert!(guide.markdown().contains(text), "{}", guide.markdown());
        // To the NPC, then done on arriving.
        let lua = guide.restedxp_text();
        let step = lua
            .split("\nstep\n")
            .find(|step| step.contains(text))
            .ok_or_else(|| lua.clone())
            .expect("a step for the teleport");
        let lines: Vec<&str> = step.lines().map(str::trim).collect();
        assert!(lines[0].starts_with(".goto "), "{step}");
        assert!(lines[1].ends_with(&format!(",20 >>{text}")), "{step}");
        assert!(lines.contains(&".target Tinker Fizzwick"), "{step}");
    }

    #[test]
    fn flights_are_steps_of_their_own() {
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                start_level: 5,
                ..route().1.main().clone()
            },
            Position::new(MapId(0), 1400.0, 300.0),
        );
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
            member: 0,
            title: None,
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
            lua[..fly].ends_with("step\n    .goto 9001/0,280.00,1380.00\n    "),
            "{lua}"
        );
    }

    #[test]
    fn taming_shows_the_rod_and_the_beast() {
        let data = model::fixture::thornvale();
        let settings = Settings {
            members: Members::solo(Member {
                class: Class::Hunter,
                start_level: 5,
                ..route().1.main().clone()
            }),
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
            member: 0,
            title: None,
        };
        assert!(
            guide
                .markdown()
                .contains("Do **Taming the Wolf**: Use Taming Rod on Young Wolf —")
        );
        let lua = guide.restedxp_text();
        assert!(lua.contains(".target Young Wolf"), "{lua}");
        assert!(
            lua.contains(".use 90314 >>Use Taming Rod on Young Wolf\n"),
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
            member: 0,
            title: None,
        };
        let text = guide.markdown();
        assert!(text.starts_with("# Thornvale test"));
        assert!(text.contains("1. Accept **Welcome to Thornvale** — Thornvale 20.0, 40.0"));
        assert!(text.contains("Do **Wolves at the Fence**: Kill Young Wolf (x8)"));
        assert!(text.contains("## Level 2"));
    }

    /// A Warrior (the main) and a Mage at the abbey, each taking its class quest, the mage
    /// training at its trainer.
    fn pair_route() -> (Dataset, Settings, Vec<StepReport>) {
        let data = model::fixture::thornvale();
        let character = |class: Class| Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 4,
            rested: 0,
        };
        let settings = Settings {
            members: Members::new(vec![character(Class::Warrior), character(Class::Mage)])
                .expect("one faction"),
            start: Position::new(MapId(0), 400.0, 400.0),
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90009)),
                    Step::Accept(QuestId(90010)),
                    Step::Train(model::NpcId(90106)),
                    Step::Accept(QuestId(90001)),
                    Step::TurnIn(QuestId(90001)),
                ])
                .expect("route runs")
                .1
        };
        (data, settings, reports)
    }

    /// An item that spoils is said to where it is looted, in both formats, so nobody stops for
    /// something else with the Undamaged Venom Sac in the bags.
    #[test]
    fn a_guide_says_how_long_an_item_that_spoils_lasts() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Rogue,
                flights: FlightAccess::All,
                start_level: 22,
                rested: 0,
            },
            Position::new(MapId(0), 6000.0, 2000.0),
        );
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        let quest = QuestId(90051);
        let reports = simulator
            .run(&[
                Step::Accept(quest),
                Step::Complete(quest),
                Step::TurnIn(quest),
            ])
            .map_err(|(_, error)| error)?
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Highport rogue",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        for text in [guide.markdown(), guide.restedxp()] {
            assert!(
                text.contains(
                    "Collect Lurker Venom Gland (gone 10 min after you loot it, so hand it in \
                     before then)"
                ),
                "{text}"
            );
        }
        Ok(())
    }

    /// What the guide says of a rare drop is where to buy it, for the quest that asks for it,
    /// on a visit of its own and in the quest's work alike.
    #[test]
    fn a_guide_says_what_to_buy_at_the_auction_house() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Mage,
                flights: FlightAccess::All,
                start_level: 22,
                rested: 0,
            },
            Position::new(MapId(0), 400.0, 400.0),
        );
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        let quest = QuestId(90050);
        let guides = |steps: &[Step]| -> TestResult<(String, String)> {
            let reports = simulator.run(steps).map_err(|(_, error)| error)?.1;
            let guide = Guide {
                dataset: &data,
                name: "Thornvale mage",
                settings: &settings,
                reports: &reports,
                version: 1,
                label: None,
                member: 0,
                title: None,
            };
            Ok((guide.markdown(), guide.restedxp()))
        };
        let (markdown, restedxp) = guides(&[
            Step::Accept(quest),
            Step::Auction(model::NpcId(90137)),
            Step::Complete(quest),
            Step::TurnIn(quest),
        ])?;
        assert!(
            markdown.contains("Buy at the Auction House: **Green Jade** (for **Stones of Power**)"),
            "{markdown}"
        );
        for line in [
            ".target Auctioneer Tamsin",
            ">>Buy Green Jade at the Auction House (for Stones of Power)",
        ] {
            assert!(restedxp.contains(line), "{line}: {restedxp}");
        }
        // Bought on the way to the rest of its work, without a visit of its own.
        let (markdown, restedxp) = guides(&[
            Step::Accept(quest),
            Step::Complete(quest),
            Step::TurnIn(quest),
        ])?;
        for guide in [markdown, restedxp] {
            assert!(
                guide.contains("Buy Green Jade at the Auction House"),
                "{guide}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_group_gets_one_guide_with_each_ones_steps_shown_to_it() -> TestResult {
        let (data, settings, reports) = pair_route();
        let guide = Guide {
            dataset: &data,
            name: "Thornvale pair",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert_eq!(
            (guide.member_label(0), guide.member_label(1)),
            ("Warrior".to_owned(), "Mage".to_owned())
        );
        // The Markdown guide: every step once, naming who does it when not everyone does.
        let markdown = guide.markdown();
        assert!(
            markdown.contains("Warrior: Accept **Steel and Resolve**"),
            "{markdown}"
        );
        assert!(markdown.contains("Mage: Accept **Arcane Study**"));
        assert!(markdown.contains("Mage: Train your class spells at **Lyra Ashwick**"));
        assert!(
            markdown.contains(". Accept **Welcome to Thornvale**"),
            "everyone's"
        );
        assert!(markdown.contains("Warrior level 4 and Mage level 4"));
        // RestedXP: the group's one guide, shown for both, named short with the main first.
        let lua = guide.restedxp();
        assert!(lua.contains("#name Warrior & Mage 4-4 v1\n"), "{lua}");
        assert!(lua.contains("#displayname 4-4 v1\n"), "{lua}");
        assert!(lua.contains("#subgroup Warrior & Mage 4-4\n"), "{lua}");
        assert!(lua.contains("<< Alliance Warrior/Alliance Mage\n"));
        assert_eq!(lua.matches("RXPGuides.RegisterGuide").count(), 1);
        let parts = guide.group_parts().ok_or("one guide for both")?;
        assert_eq!(parts.len(), 1);
        let group = &parts[0].text;
        // Everyone's steps once; one's own step shown to it, its wait to the other (`+`: a box
        // to tick, so the guide waits).
        assert_eq!(
            group
                .matches(".accept 90001 >>Accept Welcome to Thornvale")
                .count(),
            1
        );
        assert!(
            group.contains("step << Warrior\n    #wgmstep ")
                && group.contains("step << Mage\n    #wgmstep "),
            "{group}"
        );
        // Every step says where it is in the plan done together, from before it to once it's
        // done, in order, for the addon to tell the party (the player: "lets give a warning if
        // we're not on the same steps as well, with some leeway"). A route step's own steps
        // (its rides, then it) share its span, and the next starts where it ends.
        let mut places: Vec<(u32, u32)> = Vec::new();
        for place in group
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("#wgmstep "))
        {
            let (start, end) = place.split_once(' ').ok_or(place.to_owned())?;
            places.push((start.parse()?, end.parse()?));
        }
        assert_eq!(
            places.len(),
            group
                .lines()
                .filter(|line| *line == "step" || line.starts_with("step <<"))
                .count(),
            "{group}"
        );
        assert!(
            places.iter().all(|(start, end)| start <= end)
                && places
                    .windows(2)
                    .all(|pair| pair[0] == pair[1] || pair[0].1 == pair[1].0),
            "{places:?}"
        );
        assert!(places.iter().any(|(start, end)| start < end), "{places:?}");
        // One plan, one fingerprint: the group's guide's, and each character's own.
        let plan = |parts: Vec<GuidePart>| -> Option<String> {
            parts.first().and_then(|part| {
                part.text
                    .lines()
                    .find_map(|line| line.strip_prefix(SET_PREFIX))
                    .and_then(|fields| fields.split(" | ").nth(4))
                    .map(str::to_owned)
            })
        };
        let shared = plan(guide.group_parts().ok_or("one guide for both")?);
        assert!(shared.is_some());
        assert_eq!(plan(guide.parts()), shared);
        assert_eq!(plan(guide.for_member(1).parts()), shared);
        assert!(places.last().is_some_and(|(start, _)| *start > 0));
        let shown = |tag: &str, line: &str| {
            group
                .split("\nstep")
                .any(|step| step.starts_with(&format!(" << {tag}\n")) && step.contains(line))
        };
        assert!(shown("Warrior", ".accept 90009 >>Accept Steel and Resolve"));
        assert!(shown("Mage", "+Warrior: Accept Steel and Resolve"));
        assert!(shown("Mage", ".accept 90010 >>Accept Arcane Study"));
        assert!(shown("Warrior", "+Mage: Accept Arcane Study"));
        assert!(shown("Mage", ".trainer >>Train your class spells"));
        let strings = guide.group_game_strings().ok_or("one string")?;
        assert_eq!(strings.len(), 1);
        let text =
            String::from_utf8(decode_game_string(GUIDE_PREFIX, &strings[0]).ok_or("decodes")?)?;
        assert!(text.contains("#name Warrior & Mage 4-4 v1\n"));
        // Each character's own guide, as for a group RestedXP can't tell apart: own steps as
        // usual; the other's as where to go and a box to tick when they're done (`+`): text
        // alone (`>>`) would count as done at once. Every step in both.
        let warrior = guide.restedxp_text();
        let mage = guide.for_member(1).restedxp_text();
        assert!(warrior.contains(".accept 90009 >>Accept Steel and Resolve"));
        assert!(!warrior.contains(".accept 90010"));
        assert!(warrior.contains("\n    +Mage: Accept Arcane Study\n"));
        assert!(warrior.contains("\n    +Mage: Train your class spells at Lyra Ashwick"));
        assert!(!warrior.contains(">>Mage:"));
        assert!(mage.contains(".accept 90010 >>Accept Arcane Study"));
        assert!(mage.contains(".trainer >>Train your class spells"));
        assert!(mage.contains("\n    +Warrior: Accept Steel and Resolve\n"));
        for text in [&warrior, &mage] {
            assert_eq!(text.matches("\nstep\n").count(), reports.len());
            assert!(text.contains(".accept 90001 >>Accept Welcome to Thornvale"));
        }
        let strings = guide.for_member(1).game_strings();
        let text =
            String::from_utf8(decode_game_string(GUIDE_PREFIX, &strings[0]).ok_or("decodes")?)?;
        assert!(text.contains("#name Mage & Warrior 4-4 v1\n"));
        Ok(())
    }

    #[test]
    fn a_group_rested_xp_cant_tell_apart_gets_a_guide_each() {
        let (data, settings, reports) = pair_route();
        let mage = settings.members[1].clone();
        let twins = Settings {
            members: sim::Members::copies(mage.clone(), 2),
            start: settings.start,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let guide = |settings| Guide {
            dataset: &data,
            name: "Twins",
            settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert!(guide(&twins).group_parts().is_none());
        assert_eq!(
            guide(&twins)
                .restedxp()
                .matches("RXPGuides.RegisterGuide")
                .count(),
            2
        );
        // Two mages of different races: told apart by race and class.
        let mixed = Settings {
            members: sim::Members::new(vec![
                mage.clone(),
                sim::Member {
                    race: model::Race::Dwarf,
                    ..mage
                },
            ])
            .expect("one faction"),
            start: settings.start,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let parts = guide(&mixed).group_parts().expect("told apart by race");
        assert!(
            parts[0]
                .text
                .contains("<< Alliance Human Mage/Alliance Dwarf Mage\n")
        );
    }

    /// Copies RestedXP can't tell apart, doing every step together: one guide for all of them
    /// (the player, of five Orc Warlocks given a guide each: "check why this is giving me 10
    /// guides instead of 2 shared").
    #[test]
    fn copies_doing_everything_together_share_one_guide() -> TestResult {
        let data = model::fixture::thornvale();
        let mage = Member {
            race: Race::Human,
            class: Class::Mage,
            flights: FlightAccess::All,
            start_level: 4,
            rested: 0,
        };
        let settings = Settings {
            members: Members::copies(mage, 3),
            start: Position::new(MapId(0), 400.0, 400.0),
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        };
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        let (_, reports) = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::Accept(QuestId(90010)),
                Step::TurnIn(QuestId(90001)),
            ])
            .map_err(|(index, error)| format!("step {index}: {error:?}"))?;
        let guide = Guide {
            dataset: &data,
            name: "Triplets",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let parts = guide.group_parts().ok_or("one guide for all three")?;
        assert_eq!(parts.len(), 1);
        let text = &parts[0].text;
        assert!(text.contains("<< Alliance Mage\n"), "{text}");
        assert!(!text.contains("step << "), "nothing for one alone: {text}");
        assert_eq!(
            text.matches(".accept 90010 >>Accept Arcane Study").count(),
            1
        );
        assert_eq!(
            guide.restedxp().matches("RXPGuides.RegisterGuide").count(),
            1
        );
        assert_eq!(
            guide.group_game_strings().map(|strings| strings.len()),
            Some(1)
        );
        Ok(())
    }

    #[test]
    fn a_dungeon_now_guide_is_named_for_it() {
        let (data, settings, reports) = pair_route();
        let title = Title {
            name: "The Hollow Barrow".to_owned(),
            dungeons: 1,
        };
        let guide = Guide {
            dataset: &data,
            name: "Thornvale pair: The Hollow Barrow",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: Some(&title),
        };
        let lua = guide.restedxp();
        assert!(
            lua.contains("#name Warrior & Mage: The Hollow Barrow v1\n"),
            "{lua}"
        );
    }

    #[test]
    fn steps_alone_are_in_that_characters_guide_only() {
        let (data, settings, _) = pair_route();
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Alone(1, Box::new(Step::GoTo(highport))), Step::Hearth])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Thornvale pair",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        assert!(
            guide.markdown().contains("Mage, alone: Go"),
            "{}",
            guide.markdown()
        );
        let mage = guide.for_member(1).restedxp_text();
        assert!(mage.contains(">>Cast Teleport: Highport"), "{mage}");
        let warrior = guide.restedxp_text();
        assert!(!warrior.contains("Teleport"), "{warrior}");
        // The warrior waits where they're bound, so only the mage hearths back: the warrior's
        // guide has a box to tick while it does.
        assert_eq!(warrior.matches("\nstep\n").count(), 1, "just the hearth");
        assert!(warrior.contains("+Mage: Hearth"), "{warrior}");
        // The mage's errand alone isn't time the group spends together: the warrior waiting
        // for its hearth is where the mage is in the plan, so the addon doesn't call them
        // apart while it's away.
        for text in [&mage, &warrior] {
            let places: Vec<&str> = text
                .lines()
                .filter_map(|line| line.trim_start().strip_prefix("#wgmstep "))
                .collect();
            assert!(
                !places.is_empty() && places.iter().all(|place| place.starts_with("0 ")),
                "{text}"
            );
        }
        // The web page shows a character's steps alone by who each row and map step is for:
        // the mage's trip and its hearth back are the mage's.
        let rows = guide.rows();
        assert_eq!(
            rows.iter()
                .map(|row| row.members.clone())
                .collect::<Vec<_>>(),
            [vec![1], vec![1]]
        );
        assert_eq!(rows[0].levels.len(), 2);
        let map = guide.map();
        assert_eq!(map.steps[0].members, [1]);
        assert_eq!(map.steps[1].members, [1]);
    }

    #[test]
    fn an_errand_alone_ends_back_with_the_others() {
        let (data, settings, _) = pair_route();
        let highport = Position::new(MapId(0), 6000.0, 2000.0);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Alone(1, Box::new(Step::GoTo(highport))),
                    Step::Alone(1, Box::new(Step::GoTo(settings.start))),
                ])
                .expect("route runs")
                .1
        };
        assert!(reports[1].rejoined);
        let guide = Guide {
            dataset: &data,
            name: "Thornvale pair",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let markdown = guide.markdown();
        assert!(
            markdown.contains("Mage, alone: Go back to the Warrior"),
            "{markdown}"
        );
        // The mage teleports there and flies back.
        let mage = guide.for_member(1).restedxp_text();
        assert!(mage.contains(">>Cast Teleport: Highport"), "{mage}");
        assert!(mage.contains(".fly "), "{mage}");
        assert!(
            mage.contains(
                "
    >>Go back to the Warrior
"
            ),
            "{mage}"
        );
        // The warrior waits where it is, with a box to tick once the mage is back, so its
        // guide doesn't go on without it.
        let warrior = guide.restedxp_text();
        assert!(!warrior.contains("Teleport"), "{warrior}");
        assert!(!warrior.contains(".fly "), "{warrior}");
        assert_eq!(
            warrior
                .matches(
                    "
step
"
                )
                .count(),
            1,
            "{warrior}"
        );
        assert!(
            warrior.contains("+Mage: Go back to the Warrior"),
            "{warrior}"
        );
    }

    #[test]
    fn characters_sharing_a_class_are_told_apart() {
        let (data, settings, reports) = route();
        let warrior = settings.main().clone();
        let names = |members: Vec<Member>| {
            let settings = Settings {
                members: Members::new(members).expect("one faction"),
                ..settings.clone()
            };
            let guide = Guide {
                dataset: &data,
                name: "pair",
                settings: &settings,
                reports: &reports,
                version: 1,
                label: None,
                member: 0,
                title: None,
            };
            (0..settings.members.len())
                .map(|index| guide.member_label(index))
                .collect::<Vec<_>>()
        };
        let dwarf = Member {
            race: Race::Dwarf,
            ..warrior.clone()
        };
        assert_eq!(
            names(vec![warrior.clone(), dwarf]),
            ["Human Warrior", "Dwarf Warrior"]
        );
        assert_eq!(
            names(vec![warrior.clone(), warrior]),
            ["Warrior 1", "Warrior 2"]
        );
    }

    #[test]
    fn group_guides_are_named_short_with_their_character_first() -> TestResult {
        let (data, settings, reports) = route();
        let warrior = settings.main().clone();
        let with = |class| Member {
            class,
            ..warrior.clone()
        };
        let settings = Settings {
            members: Members::new(vec![
                warrior.clone(),
                with(Class::Mage),
                with(Class::Priest),
            ])?,
            ..settings.clone()
        };
        let guide = Guide {
            dataset: &data,
            name: "A long name for a group of three 1-60 (from levels 1, 1 and 1)",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: Some("7c4fc4b+"),
            member: 0,
            title: None,
        };
        assert_eq!(guide.for_member(1).group_who(), "Mage, Warrior & Priest");
        let group = guide.naming();
        assert_eq!(
            group.name((14, 19), Some((1, 2))),
            "Warrior, Mage & Priest 14-19 7c4fc4b+ (1/2)"
        );
        assert_eq!(
            group.name((14, 24), None),
            "Warrior, Mage & Priest 14-24 7c4fc4b+"
        );
        let solo = Naming::Solo {
            name: "Tauren Hunter 1-60".to_owned(),
            tag: "v3".to_owned(),
            title: None,
        };
        assert_eq!(
            solo.name((12, 20), Some((2, 5))),
            "Tauren Hunter 1-60 v3, part 2/5 (12-20)"
        );
        // Shown short: the plan above says whose.
        assert_eq!(
            group.display((14, 19), Some((1, 2))),
            "14-19 7c4fc4b+ (1/2)"
        );
        assert_eq!(group.display((14, 24), None), "14-24 7c4fc4b+");
        assert_eq!(solo.display((12, 20), Some((2, 5))), "12-20 v3 (2/5)");
        Ok(())
    }

    #[test]
    fn a_header_too_short_for_the_dungeons_counts_them() {
        let six = Title {
            name: "City of Dalaran, Razorfen Kraul, Scarlet Monastery - Graveyard, Scarlet \
                   Monastery - Library, Scarlet Monastery - Armory and Scarlet Monastery - \
                   Cathedral"
                .to_owned(),
            dungeons: 6,
        };
        let group = Naming::Group {
            who: "Paladin & Mage".to_owned(),
            tag: "ad3875a".to_owned(),
            title: Some(six.clone()),
        };
        assert_eq!(group.plan((35, 37)), "Paladin & Mage: 6 dungeons");
        // The part's name keeps the list: RestedXP keeps its progress by it.
        assert_eq!(
            group.name((35, 37), None),
            format!("Paladin & Mage: {} ad3875a", six.name)
        );
        let solo = Naming::Solo {
            name: format!("Human Paladin: {} (from level 35)", six.name),
            tag: "ad3875a".to_owned(),
            title: Some(six),
        };
        assert_eq!(solo.plan((35, 37)), "Human Paladin: 6 dungeons");
        // Nor the level a re-planned solo guide starts from, as a group's: the part's own
        // levels are above it.
        let wailing = Naming::Solo {
            name: "Tauren Hunter: Wailing Caverns (from level 19)".to_owned(),
            tag: "ad3875a".to_owned(),
            title: Some(Title {
                name: "Wailing Caverns".to_owned(),
                dungeons: 1,
            }),
        };
        assert_eq!(wailing.plan((19, 21)), "Tauren Hunter: Wailing Caverns");
        // Names that fit stay, and so does one dungeon, whatever its length: nothing to count.
        let fits = |name: &str, dungeons| Naming::Group {
            who: "Paladin & Mage".to_owned(),
            tag: "ad3875a".to_owned(),
            title: Some(Title {
                name: name.to_owned(),
                dungeons,
            }),
        };
        assert_eq!(
            fits("Wailing Caverns", 1).plan((17, 20)),
            "Paladin & Mage: Wailing Caverns"
        );
        assert_eq!(
            fits("Scarlet Monastery - Graveyard", 1).plan((30, 32)),
            "Paladin & Mage: Scarlet Monastery - Graveyard"
        );
        assert_eq!(
            fits("Scarlet Monastery: Graveyard and Library", 2).plan((30, 32)),
            "Paladin & Mage: 2 dungeons"
        );
    }

    #[test]
    fn people_to_talk_to_get_a_step_each_in_the_order_visited() -> TestResult {
        let (data, settings, _) = route();
        let settings = Settings::solo(
            Member {
                race: Race::Dwarf,
                ..settings.main().clone()
            },
            settings.start,
        );
        let rounds = QuestId(90028);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(rounds),
                    Step::Complete(rounds),
                    Step::TurnIn(rounds),
                ])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Rounds",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let text = guide.restedxp_text();
        // The abbey's two first, then Brookmere: a step each, with its own arrow.
        let at = |name: &str| {
            text.find(&format!(".target {name}\n"))
                .ok_or(name.to_owned())
        };
        let (orin, tomas, corwin) = (
            at("Deputy Orin")?,
            at("Brother Tomas")?,
            at("Magistrate Corwin")?,
        );
        assert!(orin < tomas && tomas < corwin, "{text}");
        assert_eq!(
            text.matches("\nstep\n").count(),
            reports.len() + 2,
            "{text}"
        );
        for objective in 1..=3 {
            assert!(text.contains(&format!(".complete 90028,{objective} --Talk to ")));
        }
        Ok(())
    }

    #[test]
    fn a_grind_says_the_level_and_the_mob() -> TestResult {
        let (data, settings, _) = route();
        let settings = Settings::solo(
            Member {
                start_level: 3,
                ..settings.main().clone()
            },
            settings.start,
        );
        let kobolds = model::NpcId(90121);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Grind(kobolds, 4)])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Kobolds",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let text = guide.restedxp_text();
        let grind = text
            .split("\nstep\n")
            .find(|step| step.contains(".xp 4"))
            .ok_or_else(|| text.clone())?;
        for line in [".xp 4 >>Grind to level 4", ".mob Kobold Laborer"] {
            assert!(grind.contains(line), "{line} missing from {grind}");
        }
        assert!(grind.contains(".goto "), "{grind}");
        let markdown = guide.markdown();
        assert!(
            markdown.contains("Grind to level 4: **Kobold Laborer**"),
            "{markdown}"
        );
        Ok(())
    }

    #[test]
    fn a_dungeon_run_lists_what_it_does_inside_and_the_quests_it_starts() -> TestResult {
        let (data, settings, _) = route();
        let settings = Settings::solo(
            Member {
                start_level: 6,
                ..settings.main().clone()
            },
            settings.start,
        );
        let barrow = model::DungeonId(9101);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90029)),
                    Step::TurnIn(QuestId(90029)),
                    Step::Accept(QuestId(90030)),
                    Step::Accept(QuestId(90031)),
                    Step::Dungeon(barrow),
                    Step::TurnIn(QuestId(90032)),
                ])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Barrow",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let text = guide.restedxp_text();
        let run = text
            .split("\nstep\n")
            .find(|step| step.contains("run The Hollow Barrow"))
            .ok_or_else(|| text.clone())?;
        for line in [
            ".goto 9001/0,800.00,200.00",
            ">>Find a group of five and run The Hollow Barrow all the way (about 60 minutes)",
            ".complete 90030,1 --Kill Old Grimtusk\n    .unitscan +Old Grimtusk\n",
            ".complete 90031,1 --",
            ".use 90316 >>Use Tarnished Locket to start the quest",
            ".accept 90032 >>Accept The Tarnished Locket",
        ] {
            assert!(run.contains(line), "{line} missing from {run}");
        }
        let markdown = guide.markdown();
        assert!(
            markdown.contains(
                "Find a group of five and run **The Hollow Barrow** all the way (about 60 \
                 minutes): **Into the Barrow** (Kill Old Grimtusk), **Ghoul Dust** \
                 (Collect Ghoul Dust (x6))"
            ),
            "{markdown}"
        );
        assert!(
            markdown.contains("to accept **The Tarnished Locket**"),
            "{markdown}"
        );
        // Given inside and done on the run, accepted before its own work (Willix the
        // Importer's escort).
        assert!(
            markdown.contains(", accept **Out of the Barrow** (Lead Digger Pell out of the"),
            "{markdown}"
        );
        let accept = run.find(".accept 90047 >>Accept Out of the Barrow");
        let escort = run.find(".complete 90047,1");
        assert!(accept.is_some() && accept < escort, "{run}");
        // With the time a plan file sets.
        let quick = Settings {
            dungeon_runs: sim::DungeonRuns { minutes: 40.0 },
            ..settings.clone()
        };
        let text = Guide {
            settings: &quick,
            ..guide
        }
        .restedxp_text();
        assert!(
            text.contains(
                ">>Find a group of five and run The Hollow Barrow all the way (about 40 minutes)"
            ),
            "{text}"
        );
        Ok(())
    }

    #[test]
    fn a_summoning_item_is_got_in_two_steps() -> TestResult {
        let (data, settings, _) = route();
        let settings = Settings::solo(
            Member {
                start_level: 7,
                ..settings.main().clone()
            },
            settings.start,
        );
        let (cracked, horn) = (model::ItemId(90325), model::ItemId(90324));
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90029)),
                    Step::TurnIn(QuestId(90029)),
                    Step::Accept(QuestId(90034)),
                    Step::Fetch(cracked),
                    Step::Fetch(horn),
                ])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Horn",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let markdown = guide.markdown();
        for line in [
            "Get the **Cracked Horn** (dropped by Gruk the Breaker). It makes the **Barrow Horn**, \
             which summons **Crypt Lord Vexx** (The Barrow Crypt). One in the group needs it",
            "Use the **Cracked Horn** at the Old Cairn to make the **Barrow Horn**, which summons \
             **Crypt Lord Vexx** (The Barrow Crypt). One in the group needs it, and keeps it",
        ] {
            assert!(markdown.contains(line), "{line} missing from {markdown}");
        }
        let text = guide.restedxp_text();
        let step_with = |wanted: &str| {
            text.split("\nstep\n")
                .find(|step| step.contains(wanted))
                .ok_or_else(|| text.clone())
        };
        // Where Gruk is, and nothing of the Cairn.
        let looting = step_with(".collect 90325,1")?;
        for line in [
            ".goto 9001/0,150.00,100.00",
            ".collect 90325,1 >>Get the Cracked Horn (dropped by Gruk the Breaker).",
            "Gruk the Breaker",
        ] {
            assert!(looting.contains(line), "{line} missing from {looting}");
        }
        assert!(!looting.contains(".use"), "{looting}");
        assert!(!looting.contains("Old Cairn"), "{looting}");
        // At the Cairn, and nobody to kill.
        let making = step_with(".collect 90324,1")?;
        for line in [
            ".goto 9001/0,180.00,130.00",
            ".collect 90324,1 >>Use the Cracked Horn at the Old Cairn to make the Barrow Horn",
            ".use 90325",
        ] {
            assert!(making.contains(line), "{line} missing from {making}");
        }
        assert!(!making.contains("Gruk the Breaker"), "{making}");
        // A Cracked Horn in the bags already (the snapshot's): used from there, no Gruk.
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            let mut start = simulator.start();
            start.members[0].held.insert(model::ItemId(90325));
            simulator
                .run_from(start, &[Step::Fetch(horn)])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let guide = Guide {
            reports: &reports,
            ..guide
        };
        assert!(
            guide.markdown().contains(
                "Use the **Cracked Horn** from your bags at the Old Cairn to make the **Barrow Horn**"
            ),
            "{}",
            guide.markdown()
        );
        let text = guide.restedxp_text();
        assert!(text.contains(".use 90325"), "{text}");
        assert!(!text.contains("Gruk the Breaker"), "{text}");
        Ok(())
    }

    #[test]
    fn steps_are_tagged_with_their_dungeon_and_class() -> TestResult {
        let (data, settings, _) = route();
        let settings = Settings::solo(
            Member {
                start_level: 7,
                ..settings.main().clone()
            },
            settings.start,
        );
        let barrow = model::DungeonId(9101);
        let crypt = model::DungeonId(9102);
        let mut reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    // The warrior's own quest.
                    Step::Accept(QuestId(90009)),
                    Step::Accept(QuestId(90029)),
                    Step::TurnIn(QuestId(90029)),
                    // The barrow's; then one of the barrow and its crypt both.
                    Step::Accept(QuestId(90030)),
                    Step::Accept(QuestId(90034)),
                    // The crypt's boss is summoned with it.
                    Step::Fetch(model::ItemId(90324)),
                    Step::Dungeon(barrow),
                ])
                .map_err(|error| format!("{error:?}"))?
                .1
        };
        let tags = |reports: &[StepReport]| {
            let guide = Guide {
                dataset: &data,
                name: "Tags",
                settings: &settings,
                reports,
                version: 1,
                label: None,
                member: 0,
                title: None,
            };
            let rows: Vec<Vec<Tag>> = guide.rows().into_iter().map(|row| row.tags).collect();
            let map: Vec<Vec<Tag>> = guide
                .map()
                .steps
                .into_iter()
                .map(|step| step.tags)
                .collect();
            assert_eq!(rows, map, "the map's steps are tagged as the rows");
            rows
        };
        let dungeon = |name: &str| vec![Tag::Dungeon(name.to_owned())];
        assert_eq!(
            tags(&reports),
            [
                vec![Tag::Class(Class::Warrior)],
                Vec::new(),
                Vec::new(),
                dungeon("The Hollow Barrow"),
                // In both lists: the one it is run in.
                dungeon("The Hollow Barrow"),
                dungeon("The Barrow Crypt"),
                dungeon("The Hollow Barrow"),
            ]
        );
        // Run in neither: the first.
        assert_eq!(tags(&reports[..6])[4], dungeon("The Hollow Barrow"));
        // Run in the crypt: the crypt's.
        let run = reports.last_mut().ok_or("a run")?;
        run.step = Step::Dungeon(crypt);
        run.done_inside = vec![(QuestId(90034), 0)];
        let tagged = tags(&reports);
        assert_eq!(tagged[4], dungeon("The Barrow Crypt"));
        assert_eq!(tagged[6], dungeon("The Barrow Crypt"));
        Ok(())
    }

    #[test]
    fn wings_share_the_name_before_the_dash() -> TestResult {
        let data = model::fixture::thornvale();
        let barrow = data.dungeon(model::DungeonId(9101)).ok_or("the barrow")?;
        let named = |name: &str| model::Dungeon {
            name: name.to_owned(),
            ..barrow.clone()
        };
        let (east, west) = (named("Dire Maul - East"), named("Dire Maul - West"));
        assert_eq!(shared_name(&[&east, &west]).as_deref(), Some("Dire Maul"));
        let other = named("Stratholme - Living");
        assert_eq!(shared_name(&[&east, &other]), None);
        assert_eq!(shared_name(&[&east, barrow]), None);
        assert_eq!(dungeons_name(&[&east, &west]), "Dire Maul: East and West");
        assert_eq!(dungeons_name(&[&east]), "Dire Maul - East");
        assert_eq!(
            dungeons_name(&[&east, &other, barrow]),
            "Dire Maul - East, Stratholme - Living and The Hollow Barrow"
        );
        assert_eq!(listed(&["A", "B"], "or"), "A or B");
        Ok(())
    }

    #[test]
    fn a_walk_gets_steps_at_elevators_and_zone_borders_only() -> TestResult {
        let (mut data, settings, reports) = route();
        let at = |x, y| Position::new(MapId(0), x, y);
        let guide = |data: &Dataset, reports: &[StepReport]| {
            Guide {
                dataset: data,
                name: "Walk",
                settings: &settings,
                reports,
                version: 1,
                label: None,
                member: 0,
                title: None,
            }
            .restedxp_text()
        };
        // The second step's walk from the abbey (400, 400) to a step 28 yards off at (420,
        // 420), with trails set by hand.
        let walk = |trail: &[(f32, f32)], elevator: bool| {
            let mut reports = reports.clone();
            reports[1].trail = trail.iter().map(|&(x, y)| (0, at(x, y))).collect();
            let end = reports[1].position;
            reports[1].trail.push((0, end));
            if elevator {
                reports[1].elevators =
                    vec![(at(trail[0].0, trail[0].1), at(trail[1].0, trail[1].1))];
            }
            reports
        };
        // Up an elevator at (400, 300) to (402, 300), round a bend at (600, 300) and back:
        // hundreds of yards, but only the elevator gets a step, with a radius so it completes
        // on arrival. Every turn would be too many ("We were a bit overzealous with the travel
        // waypoints").
        let text = guide(
            &data,
            &walk(&[(400.0, 300.0), (402.0, 300.0), (600.0, 300.0)], true),
        );
        let elevator = text.find(",8 >>Take the elevator\n").ok_or(text.clone())?;
        let step = text.find(".turnin 90001").ok_or(text.clone())?;
        assert!(elevator < step, "{text}");
        assert_eq!(
            text.matches("\nstep\n").count(),
            guide(&data, &reports).matches("\nstep\n").count() + 1
        );
        // Through a locked door there instead: opened with its key.
        let key = model::ItemId(5396);
        data.items.insert(
            key,
            model::Item {
                id: key,
                name: "Key to Searing Gorge".to_owned(),
                sources: Vec::new(),
                spoils: None,
            },
        );
        let mut door = walk(&[(400.0, 300.0), (402.0, 300.0), (600.0, 300.0)], false);
        door[1].doors = vec![(at(400.0, 300.0), at(402.0, 300.0), key)];
        let text = guide(&data, &door);
        let opened = text
            .find(",8 >>Open the door with the Key to Searing Gorge\n")
            .ok_or(text.clone())?;
        assert!(opened < text.find(".turnin 90001").ok_or(text.clone())?);
        assert!(!text.contains("Take the elevator"), "{text}");
        // A town in the valley, east of the abbey (map x 500 to 700, y 300 to 500). Into it
        // and back out: a step at each border.
        data.zones.insert(
            UiMapId(9003),
            model::Zone {
                id: UiMapId(9003),
                name: "Thornhold".to_owned(),
                map: MapId(0),
                origin: [500.0, 300.0],
                right: [700.0, 300.0],
                down: [500.0, 500.0],
            },
        );
        let town = walk(&[(600.0, 400.0)], false);
        let text = guide(&data, &town);
        let into = text
            .find(",20 >>Out of Thornvale into Thornhold\n")
            .ok_or(text.clone())?;
        let out = text
            .find(",20 >>Out of Thornhold into Thornvale\n")
            .ok_or(text.clone())?;
        let step = text.find(".turnin 90001").ok_or(text.clone())?;
        assert!(into < out && out < step, "{text}");
        assert!(text.contains(".goto 9003/0,"), "{text}");
        // Only just over the border and back (less than 60 yards in the town): none.
        let text = guide(&data, &walk(&[(575.0, 400.0)], false));
        assert!(!text.contains("Out of"), "{text}");
        // Before a flight, the flight master's step has the arrow: only the elevator.
        let mut flight = walk(&[(400.0, 300.0), (402.0, 300.0), (600.0, 400.0)], true);
        flight[1].rides = vec![sim::Ride::Fly {
            from: model::TaxiNodeId(901),
            to: model::TaxiNodeId(902),
        }];
        let text = guide(&data, &flight);
        let elevator = text.find(",8 >>Take the elevator\n").ok_or(text.clone())?;
        let fly = text.find(".fly ").ok_or(text.clone())?;
        assert!(elevator < fly, "{text}");
        assert!(!text.contains("Out of"), "{text}");
        Ok(())
    }

    #[test]
    fn a_skip_line_lists_the_skipped_quests() {
        assert_eq!(skip_line(&BTreeSet::new()), None);
        assert_eq!(
            skip_line(&[QuestId(90017), QuestId(5621)].into()).as_deref(),
            Some("-- WoWGuideMaker skipped: 5621 90017")
        );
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
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        assert!(lua.contains("RXPGuides.RegisterGuide([=["));
        assert!(lua.contains("#name 1-2 Thornvale v1"));
        assert_eq!(version_of(&lua), Some(1));
        assert!(lua.contains("#group WoWGuideMaker"));
        // The plan's parts in a submenu of their own.
        assert!(
            lua.contains("#group WoWGuideMaker\n#subgroup 1-2 Thornvale\n#name 1-2 Thornvale v1\n")
        );
        // Shown short, over the plan's name.
        assert!(lua.contains("#name 1-2 Thornvale v1\n#displayname 1-2 v1\n"));
        assert!(lua.contains("<< Alliance"));
        // A point as RestedXP's own Forever guides give one: the zone's map number and the
        // continent, then world y and x (Thornvale 20, 40 is world (400, 400) here).
        assert!(lua.contains(".goto 9001/0,400.00,400.00"));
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
            member: 0,
            title: None,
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
             route\n    .complete 90002,1 --Kill Young Wolf (x8)\n    .mob +Young Wolf\nstep\n    \
             #label wgm4\n"
        );
        assert!(lua.contains(&sticky), "{lua}");
        assert_eq!(lua.matches("\nstep\n").count(), reports.len() + 1);
    }

    #[test]
    fn spells_to_cast_are_named_by_the_quest_text_once() {
        let (data, settings, _) = route();
        let settings = Settings {
            members: Members::solo(Member {
                race: Race::NightElf,
                ..settings.main().clone()
            }),
            ..settings
        };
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
            member: 0,
            title: None,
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
    fn objectives_finished_on_the_way_stay_in_their_quests_step() {
        let (data, settings, mut reports) = route_through_wolves();
        // All 8 wolves on the way: the quest's own step still lists them, for when the way
        // didn't do them.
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
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        let sticky = "step\n    #sticky\n    #completewith wgm4\n    >>Kill Young Wolf (x8) en \
                      route\n    .complete 90002,1 --Kill Young Wolf (x8)\n    .mob +Young \
                      Wolf\nstep\n";
        assert!(lua.contains(sticky), "{lua}");
        assert_eq!(lua.matches(".complete 90002,1").count(), 2, "{lua}");
        let text = guide.markdown();
        assert!(
            text.contains("Do **Wolves at the Fence**: Kill Young Wolf (x8) — "),
            "{text}"
        );
    }

    #[test]
    fn kills_finished_on_the_way_with_nothing_coming_back_get_a_step() {
        let (data, settings, _) = route();
        let (wolves, pelts) = (QuestId(90002), QuestId(90020));
        let mut reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90001)),
                    Step::TurnIn(QuestId(90001)),
                    Step::Accept(wolves),
                    Step::Accept(pelts),
                    Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
                    Step::Complete(pelts),
                    Step::Complete(wolves),
                ])
                .expect("route runs")
                .1
        };
        // On the way, all 8 wolves for Wolves at the Fence, which no later step does, and some
        // pelts for Wolf Pelts, whose own step comes later.
        for report in &mut reports {
            report.en_route.clear();
            for member in &mut report.members {
                member.finished.retain(|(quest, _)| *quest != wolves);
            }
        }
        reports.truncate(6);
        let den = data
            .npc(model::NpcId(90120))
            .map(|wolf| wolf.spawns.clone())
            .unwrap_or_default();
        reports[4].en_route = vec![sim::EnRouteKills {
            npc: model::NpcId(90120),
            kills: 8,
            objectives: vec![(wolves, 0), (pelts, 0)],
            spots: vec![(0, den[0])],
        }];
        reports[4].members[0].finished = vec![(wolves, 0)];
        let guide = Guide {
            dataset: &data,
            name: "Thornvale test",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        // The pelts' reminder ends with the step: Wolf Pelts' own step does the rest.
        let ending = "step\n    #sticky\n    #completewith wgm5\n    >>Kill Young Wolf (x8) en \
                      route\n    .complete 90020,1 --";
        assert!(lua.contains(ending), "{lua}");
        // The wolves get a step of their own where they were, before the step they were on
        // the way to (the player: "Why is this not its own step if we're not coming back?").
        let own = format!(
            "step\n    {}\n    >>Kill Young Wolf (x8)\n    .complete 90002,1 --Kill Young Wolf \
             (x8)\n    .mob +Young Wolf\nstep\n    #label wgm5\n",
            guide.goto(&den[0])
        );
        assert!(lua.contains(&own), "{lua}");
        assert!(!lua.contains("comes back"), "{lua}");
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
    }

    #[test]
    fn spots_to_reach_get_a_step_each_with_the_items_button() -> TestResult {
        let (data, settings, _) = route();
        let beacons = QuestId(90036);
        let mut reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Accept(QuestId(90001)), Step::TurnIn(QuestId(90001))])
                .expect("route runs")
                .1
        };
        // The quest's own steps, by hand: it comes after Laid to Rest.
        let mut accept = reports[1].clone();
        accept.step = Step::Accept(beacons);
        let mut complete = reports[1].clone();
        complete.step = Step::Complete(beacons);
        reports.extend([accept, complete]);
        let guide = Guide {
            dataset: &data,
            name: "Beacons",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        let at = |x: f32, y: f32| guide.goto(&Position::new(MapId(0), x, y));
        // From Deputy Orin, the near spot first though the quest lists it second.
        let near = format!(
            "step\n    {}\n    .complete 90036,2 --Use Beacon Torch here\n    .use 90318 \
             >>Use Beacon Torch here\nstep\n    {}\n    .complete 90036,1 --Use Beacon Torch \
             here\n    .use 90318 >>Use Beacon Torch here\n",
            at(600.0, 300.0),
            at(820.0, 420.0)
        );
        assert!(lua.contains(&near), "{lua}");
        assert!(
            guide
                .markdown()
                .contains("Do **Beacons on the Ridge**: Use Beacon Torch here"),
            "{}",
            guide.markdown()
        );
        Ok(())
    }

    #[test]
    fn kill_credit_markers_are_not_mobs() {
        assert!(marker("Credit"));
        assert!(marker("PvP Mine Credit Marker"));
        assert!(marker("[DNT] Kill Credit: Place Explosives"));
        assert!(!marker("Farmer Getz"));
        assert!(!marker("Creditor Vex"));
    }

    #[test]
    fn steps_list_the_mobs_to_kill() -> TestResult {
        let (data, settings, _) = route();
        let pelts = QuestId(90020);
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90001)),
                    Step::TurnIn(QuestId(90001)),
                    Step::Accept(QuestId(90002)),
                    Step::Accept(pelts),
                    Step::Complete(pelts),
                    Step::Complete(QuestId(90002)),
                ])
                .expect("route runs")
                .1
        };
        // The simulator says which mobs it looted the pelts from.
        assert!(
            reports[4]
                .hunted
                .iter()
                .any(|(npc, objectives)| npc.0 == 90120 && objectives.contains(&(pelts, 0))),
            "{:?}",
            reports[4].hunted
        );
        let guide = Guide {
            dataset: &data,
            name: "Mobs",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        // RestedXP's list of mobs beside the guide, each tied to its objective's line (`+`),
        // as in its own guides (the player: "I'm used to seeing a box with the mobs you need
        // to kill in a step").
        let line = |start: &str| {
            lua.lines()
                .skip_while(|line| !line.trim_start().starts_with(start))
                .nth(1)
                .map(str::trim)
                .map(str::to_owned)
        };
        assert_eq!(
            line(".complete 90020,1").as_deref(),
            Some(".mob +Young Wolf"),
            "{lua}"
        );
        assert_eq!(
            line(".complete 90002,1").as_deref(),
            Some(".mob +Young Wolf"),
            "{lua}"
        );
        Ok(())
    }

    /// The wolf den's two quests for `settings`: Wolves at the Fence, then the pelts Wolf
    /// Pelts still wants (its kills drop some).
    fn den_route(data: &Dataset, settings: &Settings) -> Vec<StepReport> {
        let world = World::new(data);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Accept(QuestId(90020)),
                Step::Complete(QuestId(90002)),
                Step::Complete(QuestId(90020)),
            ])
            .expect("route runs")
            .1
    }

    /// RestedXP's step (its lines after `step`) with `line` in it.
    fn step_with<'a>(lua: &'a str, line: &str) -> Option<&'a str> {
        lua.split("\nstep").find(|step| step.contains(line))
    }

    #[test]
    fn work_on_the_same_ground_is_one_step() -> TestResult {
        let (data, settings, _) = route();
        let reports = den_route(&data, &settings);
        assert!(!reports[5].areas.is_empty(), "pelts left: {:?}", reports[5]);
        let guide = Guide {
            dataset: &data,
            name: "Den",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        // In game, one step for both quests' work, as the player does it (of Food for the
        // Taking's Feed Satchels among A Message in Blood's farmhands: "Feed Satchels and
        // kills should be the same step"), with the prediction once both are done.
        let lua = guide.restedxp();
        let step = step_with(&lua, ".complete 90002,1").ok_or("the wolves' step")?;
        assert!(step.contains(".complete 90020,1"), "{lua}");
        assert_eq!(lua.matches(".complete 90020,1").count(), 1, "{lua}");
        assert_eq!(step.matches("-- predicted:").count(), 1, "{lua}");
        assert!(
            step.contains(&format!(
                "-- predicted: level {}, {}",
                reports[5].level,
                clock(reports[5].time)
            )),
            "{lua}"
        );
        // The Markdown guide and the web app's list keep a row for each route step.
        assert_eq!(guide.rows().len(), reports.len());
        // Work elsewhere is a step of its own.
        let mut apart = reports.clone();
        for area in &mut apart[5].areas {
            area.center.x += 1000.0;
        }
        let lua = Guide {
            reports: &apart,
            ..guide
        }
        .restedxp();
        let step = step_with(&lua, ".complete 90002,1").ok_or("the wolves' step")?;
        assert!(!step.contains(".complete 90020,1"), "{lua}");
        assert_eq!(lua.matches(".complete 90020,1").count(), 1, "{lua}");
        Ok(())
    }

    /// Wolves at the Fence, wanting 6 sacks of grain too, from the farm 500 yards from the
    /// wolves' den, and only `wolves` of its wolves.
    fn wolves_and_grain(data: &mut Dataset, wolves: u16) -> TestResult {
        let quest = data.quests.get_mut(&QuestId(90002)).ok_or("the wolves")?;
        for objective in &mut quest.objectives {
            if let Objective::Kill { count, .. } = objective {
                count.value = wolves;
            }
        }
        quest.objectives.push(Objective::Collect {
            item: ItemId(90301),
            count: model::Sourced::new(6, model::Source::Fixture),
        });
        Ok(())
    }

    #[test]
    fn a_quests_parts_done_far_apart_are_a_step_each() -> TestResult {
        let (mut data, settings, _) = route();
        wolves_and_grain(&mut data, 8)?;
        let world = World::new(&data);
        let reports = Simulator::new(&world, settings.clone(), TimeModel::default())
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Complete(QuestId(90002)),
            ])
            .map_err(|(_, error)| format!("{error:?}"))?
            .1;
        let guide = Guide {
            dataset: &data,
            name: "Wolves and grain",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        // Each with its own arrow: the step ends at the farm, and its one arrow was there.
        let work = &reports[3].work;
        let lua = guide.restedxp();
        let expected = format!(
            "step\n    {}\n    .complete 90002,1 --Kill Young Wolf (x8)\n    .mob +Young \
             Wolf\nstep\n    {}\n    .complete 90002,2 --Collect Sack of Grain (x6)\n    -- \
             predicted:",
            guide.goto(&work[0].spots[0]),
            guide.goto(&work[1].spots[0]),
        );
        assert!(lua.contains(&expected), "{lua}");
        assert!(!lua.contains("for the rest"), "{lua}");
        // One row in the Markdown guide and the web app, with both places.
        let rows = guide.rows();
        assert_eq!(rows.len(), reports.len());
        assert_eq!(rows[3].place.matches(" → ").count(), 1, "{}", rows[3].place);
        assert_eq!(rows[3].rest, None);
        Ok(())
    }

    #[test]
    fn what_kills_on_the_way_left_has_a_step_where_its_mobs_are() -> TestResult {
        let (mut data, settings, _) = route();
        wolves_and_grain(&mut data, 1)?;
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        // Past the wolves' den, killing the one asked for on the way, then to the farm.
        let reports = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
                Step::Complete(QuestId(90002)),
            ])
            .map_err(|(_, error)| format!("{error:?}"))?
            .1;
        assert_eq!(reports[3].members[0].finished, vec![(QuestId(90002), 0)]);
        let guide = Guide {
            dataset: &data,
            name: "Wolves and grain",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let den = reports[4]
            .work
            .iter()
            .find(|work| work.spare)
            .ok_or("where to finish the wolves")?;
        // The farm first, with a reminder of the wolves until the step at their den (the
        // player, of It Takes Guts' beasts: "gets stuck in the mushroom cave if you have not
        // gathered 15 entrails on the way").
        let lua = guide.restedxp();
        let expected = format!(
            "step\n    #sticky\n    #completewith wgm5r\n    >>Kill Young Wolf en route\n    \
             .complete 90002,1 --Kill Young Wolf\n    .unitscan +Young Wolf\nstep\n    {}\n    \
             .complete 90002,2 --Collect Sack of Grain (x6)\nstep\n    #label wgm5r\n    {}\n    \
             .complete 90002,1 --Kill Young Wolf\n    .unitscan +Young Wolf\n    -- predicted:",
            guide.goto(&reports[4].position),
            guide.goto(&den.spots[0]),
        );
        assert!(lua.contains(&expected), "{lua}");
        let rows = guide.rows();
        assert_eq!(rows[4].place, guide.place(&reports[4].position));
        let rest = format!(
            "If the kills on the way weren't enough: Kill Young Wolf — {}",
            guide.place(&den.spots[0])
        );
        assert_eq!(rows[4].rest.as_ref(), Some(&rest));
        assert!(guide.markdown().contains(&format!("   - {rest}\n")));
        // Killed before the guide starts, the game counts them: nothing to finish.
        let mut state = simulator.start();
        for step in [
            Step::Accept(QuestId(90001)),
            Step::TurnIn(QuestId(90001)),
            Step::Accept(QuestId(90002)),
        ] {
            simulator.step(&mut state, &step)?;
        }
        for quest in &mut state.members[0].log {
            quest.progress = vec![1.0, 0.0];
        }
        let reports = simulator
            .run_from(state, &[Step::Complete(QuestId(90002))])
            .map_err(|(_, error)| format!("{error:?}"))?
            .1;
        let guide = Guide {
            reports: &reports,
            ..guide
        };
        let lua = guide.restedxp();
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
        assert_eq!(lua.matches("\nstep\n").count(), 1, "{lua}");
        assert_eq!(guide.rows()[0].rest, None);
        Ok(())
    }

    #[test]
    fn a_step_doing_the_next_ones_work_takes_its_place_in_the_plan() -> TestResult {
        let (data, settings, _) = pair_route();
        let reports = den_route(&data, &settings);
        let guide = Guide {
            dataset: &data,
            name: "Den pair",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let parts = guide.group_parts().ok_or("one guide for both")?;
        let group = &parts[0].text;
        let step = step_with(group, ".complete 90002,1").ok_or("the wolves' step")?;
        assert!(step.contains(".complete 90020,1"), "{group}");
        // From before the wolves to once the pelts are done, for the addon to tell the party.
        let spans = guide.together_spans();
        assert!(
            step.contains(&format!("{STEP_TAG} {} {}\n", spans[4].0, spans[5].1)),
            "{group}"
        );
        Ok(())
    }

    #[test]
    fn kills_another_quests_work_does_are_in_its_step() -> TestResult {
        let (data, settings, _) = route();
        let world = World::new(&data);
        let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
        // Wolf Pelts' 6 pelts take 10 wolves: Wolves at the Fence's 8 are killed for them, as
        // Unfriendly Competition's Eastsea pirates were while looting Smuggler's Paradise's
        // goods from them. Its step comes after a hand-in, as theirs did.
        let reports = simulator
            .run(&[
                Step::Accept(QuestId(90001)),
                Step::TurnIn(QuestId(90001)),
                Step::Accept(QuestId(90002)),
                Step::Accept(QuestId(90020)),
                Step::Complete(QuestId(90020)),
                Step::TurnIn(QuestId(90020)),
                Step::Complete(QuestId(90002)),
                Step::TurnIn(QuestId(90002)),
            ])
            .map_err(|(_, error)| format!("{error:?}"))?
            .1;
        assert_eq!(
            reports[4].members[0].finished,
            vec![(QuestId(90002), 0), (QuestId(90020), 0)]
        );
        assert!(reports[6].areas.is_empty(), "{:?}", reports[6]);
        let guide = Guide {
            dataset: &data,
            name: "Pelts",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        // In game, the wolves' kills are in the pelts' step (the player: "Why isn't Smuggled
        // Goods and Eastsea kills on the same step?"), with the wolves to kill for them, and
        // the step that had nothing left to do is gone.
        let lua = guide.restedxp();
        let step = step_with(&lua, ".complete 90020,1").ok_or("the pelts' step")?;
        assert!(
            step.contains(".complete 90002,1 --Kill Young Wolf (x8)\n    .mob +Young Wolf"),
            "{lua}"
        );
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
        assert!(
            lua.find(".complete 90002,1") < lua.find(".turnin 90020"),
            "{lua}"
        );
        // The Markdown guide and the web app's list keep a row for each route step.
        assert_eq!(guide.rows().len(), reports.len());
        // Kills left for the wolves' own step: it stays, and lists them.
        let mut short = reports.clone();
        short[4].members[0]
            .finished
            .retain(|(quest, _)| *quest == QuestId(90020));
        let lua = Guide {
            reports: &short,
            ..guide
        }
        .restedxp();
        let step = step_with(&lua, ".complete 90020,1").ok_or("the pelts' step")?;
        assert!(!step.contains(".complete 90002,1"), "{lua}");
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
        assert!(
            lua.find(".turnin 90020") < lua.find(".complete 90002,1"),
            "{lua}"
        );
        // Finished by a fight on the way there, not by the pelts' own work: the same.
        let mut fought = reports.clone();
        fought[4].hunted.clear();
        let lua = Guide {
            reports: &fought,
            ..guide
        }
        .restedxp();
        let step = step_with(&lua, ".complete 90020,1").ok_or("the pelts' step")?;
        assert!(!step.contains(".complete 90002,1"), "{lua}");
        assert!(
            lua.find(".turnin 90020") < lua.find(".complete 90002,1"),
            "{lua}"
        );
        // Killed on the way to the pelts instead: a step on the walk for them, and none after
        // the hand-in, where nothing is left to do.
        let mut walked = reports.clone();
        let den = data
            .npc(model::NpcId(90120))
            .map(|wolf| wolf.spawns.clone())
            .unwrap_or_default();
        walked[4].en_route = vec![sim::EnRouteKills {
            npc: model::NpcId(90120),
            kills: 8,
            objectives: vec![(QuestId(90002), 0)],
            spots: vec![(0, den[0])],
        }];
        let lua = Guide {
            reports: &walked,
            ..guide
        }
        .restedxp();
        let own = step_with(&lua, ">>Kill Young Wolf (x8)\n").ok_or("the walk's step")?;
        assert!(own.contains(".complete 90002,1"), "{lua}");
        assert!(!own.contains("#sticky"), "{lua}");
        assert_eq!(lua.matches(".complete 90002,1").count(), 1, "{lua}");
        assert!(
            lua.find(".complete 90002,1") < lua.find(".complete 90020,1"),
            "{lua}"
        );
        Ok(())
    }

    #[test]
    fn accepts_at_the_minimum_level_are_gated() {
        let (data, settings, _) = route();
        let settings = Settings {
            members: Members::solo(Member {
                start_level: 3,
                ..settings.main().clone()
            }),
            ..settings
        };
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
            member: 0,
            title: None,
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
    fn a_book_is_picked_up_not_accepted() {
        let (mut data, settings, _) = route();
        let settings = Settings {
            members: Members::solo(Member {
                start_level: 5,
                ..settings.main().clone()
            }),
            ..settings
        };
        // The Thornvale Chronicle, without the chain before it.
        let book = QuestId(90037);
        if let Some(quest) = data.quests.get_mut(&book) {
            quest.prerequisites = model::Prerequisites::default();
        }
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[Step::Accept(book), Step::TurnIn(book)])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Book",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let markdown = guide.markdown();
        assert!(
            markdown.contains(
                "1. Pick up **The Thornvale Chronicle** (from Dusty Lectern) to hand in (needs"
            ),
            "{markdown}"
        );
        assert!(!markdown.contains("Accept"), "{markdown}");
        let lua = guide.restedxp_text();
        assert!(
            lua.contains(
                "    .collect 90319,1 >>Pick up The Thornvale Chronicle (from Dusty Lectern) to hand in\n"
            ),
            "{lua}"
        );
        assert!(!lua.contains(".accept"), "{lua}");
        assert!(lua.contains(".turnin 90037"), "{lua}");
        let map = guide.map();
        assert_eq!(map.steps[0].kind, MarkKind::Complete);
        assert_eq!(
            map.steps[0].label,
            "Pick up The Thornvale Chronicle (from Dusty Lectern) to hand in"
        );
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
            member: 0,
            title: None,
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
        // Set before the guide (a snapshot's, which the simulator takes as the inn's): the
        // innkeeper too.
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            let mut state = simulator.start();
            state.main_mut().bind = Some(Position::new(MapId(0), 1410.0, 320.0));
            simulator
                .run_from(state, &[Step::Hearth])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            reports: &reports,
            ..guide
        };
        assert!(
            guide.markdown().contains("Hearth to **Innkeeper Bess"),
            "{}",
            guide.markdown()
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
                for member in &mut report.members {
                    member.level = report.level;
                }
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
            member: 0,
            title: None,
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
        // Each part tells the addon its guide and every part, so it can show them all.
        assert!(
            parts[1]
                .text
                .contains("\n-- WoWGuideMaker set: 1-11 Thornvale | v2 | 4-7 | 1-4; 4-7; 7-10 | "),
            "{:.300}",
            parts[1].text
        );
        // And the plan's fingerprint, the same in every part, so the addon can tell two
        // characters on different plans apart (the player: "The mage was running an old
        // version").
        let plan = |text: &str| -> Option<String> {
            text.lines()
                .find_map(|line| line.strip_prefix(SET_PREFIX))
                .and_then(|fields| fields.split(" | ").nth(4))
                .map(str::to_owned)
        };
        let plans: Vec<Option<String>> = parts.iter().map(|part| plan(&part.text)).collect();
        assert!(
            plans[0]
                .as_ref()
                .is_some_and(|plan| plan.len() == 16 && plan.chars().all(|c| c.is_ascii_hexdigit())),
            "{plans:?}"
        );
        assert!(plans.iter().all(|each| *each == plans[0]), "{plans:?}");
        // Not a group's guide: no places in the plan.
        assert!(!parts[1].text.contains("#wgmstep"));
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
            member: 0,
            title: None,
        };
        let strings = guide.game_strings();
        assert_eq!(strings.len(), 1, "a short guide is one part");
        let string = &strings[0];
        assert!(string.starts_with(GUIDE_PREFIX));
        let text = String::from_utf8(decode_game_string(GUIDE_PREFIX, string).expect("decodes"))
            .expect("UTF-8");
        assert_eq!(text, guide.restedxp_text());
        assert_eq!(text, guide.parts()[0].text);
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
            member: 0,
            title: None,
        };
        let lua = guide.restedxp();
        assert!(full_moon::parse(&lua).is_ok(), "{lua}");
    }

    #[test]
    fn item_started_quests_say_where_the_item_is() {
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All,
                start_level: 5,
                rested: 0,
            },
            Position::new(MapId(0), 1400.0, 300.0),
        );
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
            member: 0,
            title: None,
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
        // The bandits it is hunted from, to target, tied to the line getting it.
        assert!(
            lua.contains(&format!(
                ".collect {},1,90019 >>Get Folded Plans (dropped by Ashgrove Bandit)\n    .mob +Ashgrove Bandit\n",
                item.0
            )),
            "{lua}"
        );
    }

    #[test]
    fn a_starter_in_the_bags_is_only_used() {
        // Gruk's Bloodied Orders, looted when he was killed for The Old Mine: used, not got.
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All,
                start_level: 8,
                rested: 0,
            },
            Position::new(MapId(0), 1400.0, 300.0),
        );
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90012)),
                    Step::Complete(QuestId(90012)),
                    Step::Accept(QuestId(90040)),
                ])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Orders",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let markdown = guide.markdown();
        assert!(
            markdown.contains(
                "Use **Bloodied Orders** from your bags (dropped by Gruk the Breaker) to accept \
                 **Gruk's Orders**"
            ),
            "{markdown}"
        );
        let lua = guide.restedxp();
        assert!(
            lua.contains(".use 90321 >>Use Bloodied Orders to start the quest"),
            "{lua}"
        );
        assert!(lua.contains(".accept 90040"), "{lua}");
        assert!(!lua.contains(".collect 90321"), "{lua}");
    }

    #[test]
    fn what_a_quests_work_needs_first_is_named_and_tracked() {
        // The Etched Vial the kobolds carry, before the font fills it: as The Sacred Flame's
        // phial from the Raynewood dryads (the player: "This one requires a drop before you
        // can fill it").
        let data = model::fixture::thornvale();
        let settings = Settings::solo(
            Member {
                race: Race::Human,
                class: Class::Warrior,
                flights: FlightAccess::All,
                start_level: 5,
                rested: 0,
            },
            Position::new(MapId(0), 400.0, 400.0),
        );
        let reports = {
            let world = World::new(&data);
            let simulator = Simulator::new(&world, settings.clone(), TimeModel::default());
            simulator
                .run(&[
                    Step::Accept(QuestId(90041)),
                    Step::Complete(QuestId(90041)),
                    Step::TurnIn(QuestId(90041)),
                ])
                .expect("route runs")
                .1
        };
        let guide = Guide {
            dataset: &data,
            name: "Font",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let markdown = guide.markdown();
        assert!(
            markdown.contains(
                "Do **Water from the Font**: Get **Etched Vial** (dropped by Kobold Laborer) \
                 first; Collect Font Water"
            ),
            "{markdown}"
        );
        // Ticked once looted, and still once the font has used it (with the one objective).
        let lua = guide.restedxp();
        assert!(
            lua.contains(
                ".collect 90322,1,90041,1,4 >>Get Etched Vial (dropped by Kobold Laborer) first"
            ),
            "{lua}"
        );
        let collect = lua.find(".collect 90322").unwrap_or_default();
        let fill = lua.find(".complete 90041,1").unwrap_or_default();
        assert!(collect < fill, "{lua}");
        assert!(lua[collect..fill].contains("Kobold Laborer\n"), "{lua}");
    }

    #[test]
    fn objectives_are_checked_in_the_quest_log() {
        let (data, settings, reports) = route();
        let guide = Guide {
            dataset: &data,
            name: "Objectives",
            settings: &settings,
            reports: &reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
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
        assert!(!restedxp_toc("Name\n## Evil: 1", "Guide.lua").contains("\n## Evil"));
    }
}
