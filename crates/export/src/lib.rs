//! Guide output from a simulated route: a readable Markdown guide, and a RestedXP guide addon.
//!
//! The RestedXP format follows the RXPGuides source (github.com/RestedXP/RXPGuides): a guide is
//! one `RXPGuides.RegisterGuide([[...]])` call with `#name`/`#group` headers and `step` blocks
//! of `.goto`, `.accept`, `.complete`, `.turnin`, `.home`, `.hs` lines. Mobs killed on the way
//! become a `#sticky` step that stays up until the step it belongs to is done, as in RestedXP's
//! own guides. **Not yet tested in game.** Pure; builds for `wasm32-unknown-unknown`.

use std::collections::BTreeSet;
use std::fmt::Write;

use model::Dataset;
use model::Faction;
use model::Objective;
use model::Position;
use model::QuestId;
use sim::Settings;
use sim::Step;
use sim::StepReport;

/// One step of a guide as people read it. `text` and `on_the_way` mark names with `**bold**`.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// The objectives a step's kills on the way counted for, in quest and objective order.
    fn en_route_objectives(report: &StepReport) -> BTreeSet<(QuestId, usize)> {
        report
            .en_route
            .iter()
            .flat_map(|kills| kills.objectives.iter().copied())
            .collect()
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
        }
    }

    fn describe(&self, step: &Step) -> String {
        match step {
            Step::Accept(id) => format!("Accept **{}**{}", self.quest_name(*id), self.timed(*id)),
            Step::Complete(id) => {
                let objectives = self
                    .dataset
                    .quest(*id)
                    .map(|quest| {
                        quest
                            .objectives
                            .iter()
                            .map(|objective| self.objective_text(objective))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_default();
                format!("Do **{}**: {objectives}", self.quest_name(*id))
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
            Step::Hearth => "Hearth".to_owned(),
            Step::GoTo(_) => "Go".to_owned(),
            Step::Abandon(id) => format!(
                "Abandon **{}**{}",
                self.quest_name(*id),
                self.abandon_reason(*id)
            ),
            Step::Train(npc) => format!("Train your class spells at **{}**", self.npc_name(*npc)),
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
                    text: format!("{}{gate}", self.describe(&report.step)),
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

    /// The RestedXP guide file (Lua): the guide text in a `RXPGuides.RegisterGuide` call.
    pub fn restedxp(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "-- {}: generated by WoWGuideMaker. {}\n-- Data: {}.",
            self.name,
            self.summary(),
            self.dataset.meta.version
        );
        let _ = writeln!(
            out,
            "if UnitFactionGroup(\"player\") ~= \"{}\" then return end\n",
            self.faction()
        );
        let _ = writeln!(out, "RXPGuides.RegisterGuide([=[");
        out.push_str(&self.restedxp_text());
        let _ = writeln!(out, "]=])");
        out
    }

    /// The guide as a string to paste into the WoWGuideMaker addon (`/wgm`, Import guide),
    /// which registers it with RestedXP: `WGM1G:` + base64 of the Deflate-compressed guide
    /// text.
    pub fn game_string(&self) -> String {
        encode_game_string(GUIDE_PREFIX, self.restedxp_text().as_bytes())
    }

    fn faction(&self) -> &'static str {
        match self.settings.race.faction() {
            Faction::Alliance => "Alliance",
            Faction::Horde => "Horde",
        }
    }

    /// The guide text RestedXP parses: headers and steps.
    pub fn restedxp_text(&self) -> String {
        let faction = self.faction();
        let mut out = String::new();
        let _ = writeln!(out, "#classic\n#forever\n<< {faction}");
        let _ = writeln!(out, "#group WoWGuideMaker");
        let _ = writeln!(out, "#name {} {}", clean(self.name), clean(&self.tag()));
        let _ = writeln!(out, "#version {}", self.version);
        for (index, report) in self.reports.iter().enumerate() {
            let label = format!("wgm{}", index + 1);
            if !report.en_route.is_empty() {
                // Shown alongside the next step until it is done: kill these on the way.
                let _ = writeln!(out, "step");
                let _ = writeln!(out, "    #sticky");
                let _ = writeln!(out, "    #completewith {label}");
                let _ = writeln!(
                    out,
                    "    >>Kill {} en route",
                    clean(&self.en_route_mobs(report))
                );
                for (quest, objective) in Self::en_route_objectives(report) {
                    let text = self
                        .dataset
                        .quest(quest)
                        .and_then(|data| data.objectives.get(objective))
                        .map(|objective| self.objective_text(objective))
                        .unwrap_or_default();
                    let _ = writeln!(
                        out,
                        "    .complete {},{} --{}",
                        quest.0,
                        objective + 1,
                        clean(&text)
                    );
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
                                    clean(&zone.name),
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
            for line in self.rxp_lines(&report.step) {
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
            Some((zone, x, y)) => format!(".goto {},{x:.2},{y:.2}", clean(&zone.name)),
            None => "-- (no zone map for this position)".to_owned(),
        }
    }

    fn rxp_lines(&self, step: &Step) -> Vec<String> {
        match step {
            Step::Accept(id) => vec![format!(
                ".accept {} >>Accept {}{}",
                id.0,
                clean(&self.quest_name(*id)),
                self.timed(*id)
            )],
            Step::Complete(id) => self
                .dataset
                .quest(*id)
                .map(|quest| {
                    let mut lines: Vec<String> = quest
                        .objectives
                        .iter()
                        .enumerate()
                        .map(|(index, objective)| {
                            format!(
                                ".complete {},{} --{}",
                                id.0,
                                index + 1,
                                clean(&self.objective_text(objective))
                            )
                        })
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
            Step::Hearth => vec![".hs >>Hearth".to_owned()],
            Step::GoTo(_) => Vec::new(),
            Step::Learn(npc) => vec![
                format!(".target {}", clean(&self.npc_name(*npc))),
                format!(".trainer >>Learn {}", clean(&self.learned_at(*npc))),
            ],
            Step::Train(npc) => vec![
                format!(".target {}", clean(&self.npc_name(*npc))),
                ".trainer >>Train your class spells".to_owned(),
            ],
            Step::Abandon(id) => vec![format!(
                ".abandon {} >>Abandon {}",
                id.0,
                clean(&self.quest_name(*id))
            )],
        }
    }
}

/// Keep text from breaking the guide syntax: no commas in `.goto` zones, no long-string ends,
/// no comment markers or newlines.
fn clean(text: &str) -> String {
    text.replace("]=]", "] = ]")
        .replace("--", "-")
        .replace(['\n', '\r'], " ")
}

/// The `.toc` for a small addon that loads a RestedXP guide file.
pub fn restedxp_toc(title: &str, guide_file: &str) -> String {
    format!(
        "## Interface: 16001\n\
         ## Title: {title}\n\
         ## Notes: Leveling guide generated by WoWGuideMaker. Needs RestedXP.\n\
         ## Dependencies: RXPGuides\n\
         \n\
         {guide_file}\n"
    )
}

/// Prefix of guide strings for the WoWGuideMaker addon.
pub const GUIDE_PREFIX: &str = "WGM1G:";

/// `prefix` + standard base64 of the raw-Deflate-compressed `bytes`: what the addon decodes
/// with `C_EncodingUtil.DecodeBase64` and `DecompressString(…, Deflate)`.
pub fn encode_game_string(prefix: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    use std::io::Write as _;

    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to a Vec can't fail.
    let _ = encoder.write_all(bytes);
    let compressed = encoder.finish().unwrap_or_default();
    format!(
        "{prefix}{}",
        base64::engine::general_purpose::STANDARD.encode(compressed)
    )
}

/// The bytes of a string made by [`encode_game_string`], or `None` when it isn't one.
pub fn decode_game_string(prefix: &str, text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    use std::io::Read as _;

    let encoded: String = text
        .trim()
        .strip_prefix(prefix)?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let compressed = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    )
    .decode(encoded)
    .ok()?;
    let mut bytes = Vec::new();
    flate2::read::DeflateDecoder::new(compressed.as_slice())
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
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
        let string = guide.game_string();
        assert!(string.starts_with(GUIDE_PREFIX));
        let text = String::from_utf8(decode_game_string(GUIDE_PREFIX, &string).expect("decodes"))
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
    fn clean_keeps_guide_syntax_intact() {
        assert_eq!(clean("A -- b\nc"), "A - b c");
        assert_eq!(clean("x]=]y"), "x] = ]y");
    }
}
