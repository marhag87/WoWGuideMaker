//! A split group's guides (see `docs/groups.md`, starting apart): each character alone from its
//! own start, then everyone together from where they meet.

use std::fmt::Write;
use std::iter::once;

use planner::journey::DANGER_LEVELS;
use planner::journey::Meeting;
use serde::Deserialize;
use serde::Serialize;
use sim::Step;

use crate::Guide;
use crate::GuideMap;
use crate::GuidePart;
use crate::Naming;
use crate::Row;
use crate::clean;
use crate::clock;
use crate::fingerprint;
use crate::set_line;
use crate::write_rows;

/// The dangerous mobs a meeting's note names, the most first.
const DANGERS_NAMED: usize = 3;

/// Everything a split group's guides are made from.
#[derive(Debug, Clone, Copy)]
pub struct Journey<'a> {
    /// Each character's guide alone, in the group's order: its own settings and route, the
    /// others' ending with the run to the host.
    pub alone: &'a [Guide<'a>],
    /// The group's guide from the meeting.
    pub together: Guide<'a>,
    /// Where they meet.
    pub meeting: &'a Meeting,
    /// Every meeting the planner tried, to compare.
    pub tried: &'a [Meeting],
}

/// A split group's RestedXP guides, all of them (see [`Journey::all_parts`]).
#[derive(Debug, Clone, PartialEq)]
pub struct JourneyParts {
    /// Each character's guides alone, by its place in the group (none for one with no steps
    /// alone), the last going on (`#next`) to its first guide together.
    pub alone: Vec<Vec<GuidePart>>,
    pub together: Together,
}

/// A split group's guides together.
#[derive(Debug, Clone, PartialEq)]
pub enum Together {
    /// One for everyone, when RestedXP can tell the characters apart (by class, or race and
    /// class; see [`Guide::group_parts`]): every character's guides alone lead on to it.
    Shared(Vec<GuidePart>),
    /// Each character's own, by its place in the group, when it can't.
    Each(Vec<Vec<GuidePart>>),
}

impl JourneyParts {
    /// One character's guides in order, alone then together, numbered across both.
    pub fn of(&self, member: usize) -> Vec<GuidePart> {
        let together = match &self.together {
            Together::Shared(parts) => parts.as_slice(),
            Together::Each(each) => each.get(member).map_or(&[][..], Vec::as_slice),
        };
        let mut parts: Vec<GuidePart> = self
            .alone
            .get(member)
            .into_iter()
            .flatten()
            .chain(together)
            .cloned()
            .collect();
        let of = parts.len();
        for (index, part) in parts.iter_mut().enumerate() {
            part.number = index + 1;
            part.of = of;
        }
        parts
    }

    /// Every guide once: each character's alone, then the guides together.
    pub fn all(&self) -> impl Iterator<Item = &GuidePart> {
        let together: Vec<&GuidePart> = match &self.together {
            Together::Shared(parts) => parts.iter().collect(),
            Together::Each(each) => each.iter().flatten().collect(),
        };
        self.alone.iter().flatten().chain(together)
    }
}

/// A meeting the planner tried, as guides show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingRow {
    pub level: u8,
    /// Whom the others run to: "Druid".
    pub host: String,
    pub place: String,
    pub alone: String,
    pub run: String,
    pub together: String,
    pub total: String,
    /// The mobs on the way, or why it couldn't be planned; empty when there's nothing to say.
    pub note: String,
    pub chosen: bool,
}

impl Journey<'_> {
    pub fn group_size(&self) -> usize {
        self.together.group_size()
    }

    /// What guides call a character: see [`crate::member_label`].
    pub fn member_label(&self, member: usize) -> String {
        self.together.member_label(member)
    }

    /// Seconds in all: everyone alone, one after the other, and together.
    pub fn seconds(&self) -> f32 {
        self.alone.iter().map(last_time).sum::<f32>() + last_time(&self.together)
    }

    /// "Predicted 3:12:40 to Druid level 12 and Rogue level 12, 74 quests: Druid alone 0:41:10,
    /// Rogue alone 0:42:50 with the run to meet, then together 1:48:40."
    pub fn summary(&self) -> String {
        let quests: usize = self
            .alone
            .iter()
            .chain(once(&self.together))
            .map(turn_ins)
            .sum();
        let levels: Vec<String> = match self.together.reports.last() {
            Some(last) => last
                .members
                .iter()
                .enumerate()
                .map(|(index, member)| {
                    format!("{} level {}", self.member_label(index), member.level)
                })
                .collect(),
            None => vec![format!("level {}", self.meeting.level)],
        };
        let apart: Vec<String> = self
            .alone
            .iter()
            .enumerate()
            .map(|(member, guide)| {
                let ran = if self.runs(member) {
                    " with the run to meet"
                } else {
                    ""
                };
                format!(
                    "{} alone {}{ran}",
                    self.member_label(member),
                    clock(last_time(guide))
                )
            })
            .collect();
        format!(
            "Predicted {} to {}, {quests} quests: {}, then together {}.",
            clock(self.seconds()),
            levels.join(" and "),
            apart.join(", "),
            clock(last_time(&self.together))
        )
    }

    /// Whether this character runs to the meeting: everyone but the host, as long as they
    /// weren't there already.
    fn runs(&self, member: usize) -> bool {
        member != self.meeting.host
            && self.alone.get(member).is_some_and(|guide| {
                guide
                    .reports
                    .last()
                    .is_some_and(|report| matches!(report.step, Step::GoTo(_)))
            })
    }

    /// The meetings tried, in order: by level, then host.
    pub fn meeting_rows(&self) -> Vec<MeetingRow> {
        self.tried
            .iter()
            .map(|tried| {
                let chosen = (tried.level, tried.host) == (self.meeting.level, self.meeting.host);
                let mut notes = Vec::new();
                if tried.danger > 0 {
                    let named: Vec<String> = tried
                        .dangers
                        .iter()
                        .take(DANGERS_NAMED)
                        .map(|(npc, spawns)| {
                            let name = self.together.npc_name(*npc);
                            if *spawns > 1 {
                                format!("{name} ×{spawns}")
                            } else {
                                name
                            }
                        })
                        .collect();
                    let more = if tried.dangers.len() > DANGERS_NAMED {
                        ", …"
                    } else {
                        ""
                    };
                    notes.push(format!(
                        "{} mobs {DANGER_LEVELS}+ levels above near the way{} ({}{more})",
                        tried.danger,
                        if tried.safe() { "" } else { ", too dangerous" },
                        named.join(", ")
                    ));
                }
                if let Some(failed) = &tried.failed {
                    notes.push(failed.clone());
                }
                let planned = tried.failed.is_none();
                let time = |seconds: f32| {
                    if planned {
                        clock(seconds)
                    } else {
                        "–".to_owned()
                    }
                };
                MeetingRow {
                    level: tried.level,
                    host: self.member_label(tried.host),
                    place: self.together.place(&tried.place),
                    alone: clock(tried.alone),
                    run: clock(tried.run),
                    together: time(tried.together),
                    total: time(tried.seconds()),
                    note: notes.join("; "),
                    chosen,
                }
            })
            .collect()
    }

    /// A character's rows alone, the run to meet said as such.
    pub fn alone_rows(&self, member: usize) -> Vec<Row> {
        let Some(guide) = self.alone.get(member) else {
            return Vec::new();
        };
        let mut rows = guide.rows();
        if self.runs(member)
            && let Some(last) = rows.last_mut()
        {
            last.text = format!(
                "Run to meet the **{}**",
                self.member_label(self.meeting.host)
            );
        }
        rows
    }

    /// The heading of a character's section alone: "Druid alone, from Mulgore 44.1, 76.2".
    pub fn alone_title(&self, member: usize) -> String {
        let from = self
            .alone
            .get(member)
            .map(|guide| guide.place(&guide.settings.start))
            .unwrap_or_default();
        format!("{} alone, from {from}", self.member_label(member))
    }

    /// The heading of the group's section: "Together, from Durotar 52.1, 41.0".
    pub fn together_title(&self) -> String {
        format!(
            "Together, from {}",
            self.together.place(&self.meeting.place)
        )
    }

    /// The guides with steps, in order: each character's alone, then the group's; with the
    /// character alone (`None`: together).
    fn sections(&self) -> Vec<(Option<usize>, &Guide<'_>)> {
        self.alone
            .iter()
            .enumerate()
            .filter(|(_, guide)| !guide.reports.is_empty())
            .map(|(member, guide)| (Some(member), guide))
            .chain(once((None, &self.together)))
            .collect()
    }

    /// Every row in one list, numbered on from section to section (each character alone, then
    /// together), and where each section starts: its first row's number and its heading.
    pub fn rows(&self) -> (Vec<Row>, Vec<(usize, String)>) {
        let mut rows = Vec::new();
        let mut sections = Vec::new();
        for (member, guide) in self.sections() {
            let (part, title) = match member {
                Some(member) => (self.alone_rows(member), self.alone_title(member)),
                None => (guide.rows(), self.together_title()),
            };
            let offset = rows.len();
            sections.push((offset + 1, title));
            // A character alone: its steps are its own, at its place in the group.
            let size = self.group_size();
            rows.extend(part.into_iter().map(|row| Row {
                number: row.number + offset,
                members: member.map_or(row.members.clone(), |member| vec![member]),
                levels: member.map_or(row.levels.clone(), |_| vec![row.level; size]),
                ..row
            }));
        }
        (rows, sections)
    }

    /// The whole way as one map, its steps numbered as in [`Journey::rows`]: each character's
    /// way alone from its own start, then the group's from the meeting.
    pub fn map(&self) -> GuideMap {
        let mut steps = Vec::new();
        let mut start = None;
        for (member, guide) in self.sections() {
            let map = guide.map();
            start.get_or_insert(map.start);
            let offset = steps.len();
            steps.extend(map.steps.into_iter().map(|mut step| {
                step.number += offset;
                if let Some(member) = member {
                    step.members = vec![member];
                }
                step
            }));
        }
        GuideMap {
            start: start.unwrap_or(self.meeting.place),
            zones: self.together.zones_passed(&steps),
            steps,
        }
    }

    /// The whole group's Markdown guide: where they meet and why, each character alone, then
    /// together.
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# {} ({})\n", self.together.name, self.together.tag());
        let _ = writeln!(
            out,
            "{} Generated by WoWGuideMaker from {}.\n",
            self.summary(),
            self.together.dataset.meta.version
        );
        let _ = writeln!(out, "## Where to meet\n");
        let _ = writeln!(
            out,
            "Everyone levels alone from their own start, one after the other, then the others run \
             to the host. Tried at each level with each character as the host, planned together \
             quickly to compare; the guide below is the chosen one planned in full.\n"
        );
        let _ = writeln!(
            out,
            "| Level | Meet the | Where | Alone | Run | Together | In all | |\n\
             |---:|---|---|---:|---:|---:|---:|---|"
        );
        for row in self.meeting_rows() {
            let bold = |text: &str| {
                if row.chosen {
                    format!("**{text}**")
                } else {
                    text.to_owned()
                }
            };
            let note = match (row.chosen, row.note.is_empty()) {
                (true, true) => "chosen".to_owned(),
                (true, false) => format!("chosen; {}", row.note),
                (false, _) => row.note.clone(),
            };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} | {note} |",
                bold(&row.level.to_string()),
                bold(&row.host),
                row.place,
                row.alone,
                row.run,
                row.together,
                bold(&row.total)
            );
        }
        for member in 0..self.alone.len() {
            if self.alone[member].reports.is_empty() {
                continue;
            }
            let _ = writeln!(out, "\n## {}", self.alone_title(member));
            write_rows(&mut out, self.alone_rows(member), "###");
        }
        let _ = writeln!(out, "\n## {}", self.together_title());
        write_rows(&mut out, self.together.rows(), "###");
        out
    }

    /// Every RestedXP guide of the journey: each character's alone, and the guides together,
    /// one for everyone when RestedXP can tell the characters apart (the player: "Note the need
    /// of merging guides for split starters"), else each character's own. A character's guides
    /// alone are shown only to it and go on to its first guide together (`#next`).
    pub fn all_parts(&self) -> JourneyParts {
        let size = self.group_size();
        let tags = self.together.member_tags();
        let together = match self.together.group_parts() {
            Some(shared) => Together::Shared(shared),
            None => Together::Each(
                (0..size)
                    .map(|member| self.together.for_member(member).parts())
                    .collect(),
            ),
        };
        let alone: Vec<Vec<GuidePart>> = (0..size)
            .map(|member| {
                let first = match &together {
                    Together::Shared(parts) => parts.first(),
                    Together::Each(each) => each.get(member).and_then(|parts| parts.first()),
                };
                // Shown for its own class (or race and class), as the guide together tells
                // them apart; else as its own guide together is.
                let shown_for = match (&together, &tags) {
                    (Together::Shared(_), Some(tags)) => {
                        format!("{} {}", self.together.faction(), tags[member])
                    }
                    _ => self.together.for_member(member).shown_for(),
                };
                self.alone_parts(member, first.map(|part| part.name.as_str()), &shown_for)
            })
            .collect();
        self.label_sets(JourneyParts { alone, together })
    }

    /// The parts' set lines for the addon: one set for the journey, each character's guides
    /// alone listing all of its parts, alone and together ("alone 1-10; together 10-12"), and
    /// a guide together shared by everyone its own; all signed with the journey's fingerprint
    /// (see `crate::signed`), so the characters' guides alone and together are one plan.
    fn label_sets(&self, parts: JourneyParts) -> JourneyParts {
        let name = self.together.name;
        let tag = self.together.tag();
        let labels = |how: &str, parts: &[GuidePart]| -> Vec<String> {
            parts
                .iter()
                .map(|part| format!("{how} {}-{}", part.levels.0, part.levels.1))
                .collect()
        };
        let relabel = |parts: Vec<GuidePart>, own: &[String], all: &[String]| -> Vec<GuidePart> {
            parts
                .into_iter()
                .zip(own)
                .map(|(part, label)| part.with_set(&set_line(name, &tag, label, all)))
                .collect()
        };
        let together_labels = |member: usize| -> Vec<String> {
            match &parts.together {
                Together::Shared(shared) => labels("together", shared),
                Together::Each(each) => each
                    .get(member)
                    .map_or_else(Vec::new, |own| labels("together", own)),
            }
        };
        let chains: Vec<Vec<String>> = (0..parts.alone.len())
            .map(|member| {
                let mut chain = labels("alone", &parts.alone[member]);
                chain.extend(together_labels(member));
                chain
            })
            .collect();
        let alone = parts
            .alone
            .into_iter()
            .enumerate()
            .map(|(member, own)| {
                let own_labels = labels("alone", &own);
                relabel(own, &own_labels, &chains[member])
            })
            .collect();
        let together = match parts.together {
            Together::Shared(shared) => {
                let all = labels("together", &shared);
                Together::Shared(relabel(shared, &all, &all))
            }
            Together::Each(each) => Together::Each(
                each.into_iter()
                    .enumerate()
                    .map(|(member, own)| {
                        let own_labels = labels("together", &own);
                        relabel(own, &own_labels, &chains[member])
                    })
                    .collect(),
            ),
        };
        let parts = JourneyParts { alone, together };
        let plan = fingerprint(parts.all().map(|part| part.text.as_str()));
        let sign = |parts: Vec<GuidePart>| -> Vec<GuidePart> {
            parts
                .into_iter()
                .map(|part| part.with_plan(&plan))
                .collect()
        };
        JourneyParts {
            alone: parts.alone.into_iter().map(&sign).collect(),
            together: match parts.together {
                Together::Shared(shared) => Together::Shared(sign(shared)),
                Together::Each(each) => Together::Each(each.into_iter().map(&sign).collect()),
            },
        }
    }

    /// This character's guides alone, named "Druid alone 1-6 v1", the last going on to `then`
    /// and saying where to meet; none when it had no steps alone.
    fn alone_parts(&self, member: usize, then: Option<&str>, shown_for: &str) -> Vec<GuidePart> {
        let Some(alone) = self
            .alone
            .get(member)
            .filter(|guide| !guide.reports.is_empty())
        else {
            return Vec::new();
        };
        let naming = Naming::Group {
            who: format!("{} alone", clean(&self.member_label(member))),
            tag: clean(&alone.tag()),
            title: None,
        };
        let meet = self
            .runs(member)
            .then(|| format!("Meet the {} here", self.member_label(self.meeting.host)));
        alone.parts_named(&naming, shown_for, then, meet.as_deref())
    }

    /// The RestedXP guide file (Lua): every character's guides alone, each shown only for its
    /// character, then the guides together.
    pub fn restedxp(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "-- {}: generated by WoWGuideMaker. {}\n-- Data: {}.",
            clean(self.together.name),
            clean(&self.summary()),
            clean(&self.together.dataset.meta.version)
        );
        let _ = writeln!(
            out,
            "if UnitFactionGroup(\"player\") ~= \"{}\" then return end\n",
            self.together.faction()
        );
        for part in self.all_parts().all() {
            let _ = writeln!(out, "RXPGuides.RegisterGuide([=[");
            out.push_str(&part.text);
            let _ = writeln!(out, "]=])");
        }
        out
    }
}

fn last_time(guide: &Guide<'_>) -> f32 {
    guide.reports.last().map_or(0.0, |report| report.time)
}

fn turn_ins(guide: &Guide<'_>) -> usize {
    guide
        .reports
        .iter()
        .filter(|report| matches!(report.step.inner(), Step::TurnIn(_)))
        .count()
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::Dataset;
    use model::MapId;
    use model::Position;
    use model::Race;
    use planner::PlanOptions;
    use planner::journey::Split;
    use planner::journey::plan_journey;
    use sim::Member;
    use sim::Members;
    use sim::Settings;
    use sim::TimeModel;
    use sim::World;
    use travel::FlightAccess;

    use testresult::TestResult;

    use super::*;

    fn member(class: Class) -> Member {
        Member {
            race: Race::Human,
            class,
            flights: FlightAccess::All,
            start_level: 1,
            rested: 0,
        }
    }

    /// A Warrior at the abbey and a second character in Brookmere, meeting at level 3, to 5.
    fn plan_apart(second: Class) -> TestResult<(Dataset, planner::journey::Journey)> {
        let data = model::fixture::thornvale();
        let journey = {
            let world = World::new(&data);
            let settings = Settings {
                members: Members::new(vec![member(Class::Warrior), member(second)])?,
                start: ABBEY,
                dungeon_runs: Default::default(),
                auction_house: Default::default(),
            };
            let split = Split {
                starts: vec![ABBEY, BROOKMERE],
                // Only at 3: both alone first.
                levels: vec![3],
            };
            let options = PlanOptions {
                target_level: 5,
                class_quests: false,
                ..PlanOptions::default()
            };
            plan_journey(
                &world,
                &TimeModel::default(),
                &settings,
                &split,
                &options,
                &mut |_| {},
            )?
        };
        Ok((data, journey))
    }

    const ABBEY: Position = Position::new(MapId(0), 400.0, 400.0);
    const BROOKMERE: Position = Position::new(MapId(0), 1400.0, 300.0);

    /// The journey's guides, each with its own reports.
    fn guides<'a>(
        data: &'a Dataset,
        journey: &'a planner::journey::Journey,
        alone: &'a mut Vec<Guide<'a>>,
    ) -> Journey<'a> {
        let guide = |settings, reports| Guide {
            dataset: data,
            name: "Warrior and Mage 1-5",
            settings,
            reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        *alone = journey
            .alone
            .iter()
            .map(|(settings, planned)| guide(settings, &planned.reports))
            .collect();
        Journey {
            alone,
            together: guide(&journey.together.0, &journey.together.1.reports),
            meeting: &journey.meeting,
            tried: &journey.tried,
        }
    }

    #[test]
    fn a_journey_guide_goes_alone_then_meets_then_together() -> TestResult {
        let (data, journey) = plan_apart(Class::Mage)?;
        let mut alone = Vec::new();
        let guides = guides(&data, &journey, &mut alone);
        let host = journey.meeting.host;
        let runner = 1 - host;
        let (host_label, runner_label) = (guides.member_label(host), guides.member_label(runner));

        let markdown = guides.markdown();
        assert!(markdown.contains("## Where to meet"), "{markdown}");
        assert!(markdown.contains("| **3** |"), "{markdown}");
        assert!(
            markdown.contains("## Warrior alone, from Thornvale"),
            "{markdown}"
        );
        assert!(
            markdown.contains("## Mage alone, from Thornvale"),
            "{markdown}"
        );
        assert!(
            markdown.contains("## Together, from Thornvale"),
            "{markdown}"
        );
        assert!(markdown.contains("### Level 3"), "{markdown}");
        assert!(
            markdown.contains(&format!("Run to meet the **{host_label}**")),
            "{markdown}"
        );
        assert!(markdown.contains("with the run to meet, then together"));

        // A Warrior and a Mage: RestedXP tells them apart, so the part together is one guide for
        // both, shown for both, named for the group with the main first (the player: "Note the
        // need of merging guides for split starters").
        let all = guides.all_parts();
        let Together::Shared(shared) = &all.together else {
            return Err("one guide together for a Warrior and a Mage".into());
        };
        let levels = |part: &GuidePart| format!("{}-{}", part.levels.0, part.levels.1);
        let together = shared.first().ok_or("a part together")?;
        let together_name = format!("Warrior & Mage {} v1", levels(together));
        assert_eq!(together.name, together_name);
        assert!(together.text.contains("<< Alliance Warrior/Alliance Mage"));
        assert!(together.steps > 0 && together.steps == journey.together.1.reports.len());
        // The runner's guide alone ends where they meet and goes on to it.
        let parts = all.of(runner);
        assert!(parts.len() >= 2);
        // Named short, by who and the runner's own levels.
        assert_eq!(
            parts[0].name,
            format!("{runner_label} alone {} v1", levels(&parts[0]))
        );
        assert!(
            parts[0]
                .name
                .starts_with(&format!("{runner_label} alone 1-"))
        );
        assert!(parts[0].text.contains(&format!("#next {together_name}")));
        assert!(
            parts[0]
                .text
                .contains(&format!(">>Meet the {host_label} here"))
        );
        assert!(
            parts[0]
                .text
                .contains(&format!("<< Alliance {runner_label}"))
        );
        assert_eq!(
            parts.last().map(|part| part.name.as_str()),
            Some(together_name.as_str())
        );
        assert!(
            parts
                .iter()
                .enumerate()
                .all(|(index, part)| { part.number == index + 1 && part.of == parts.len() })
        );
        // The host only waits: no meeting line; its guide alone leads to the same guide.
        let hosts = all.of(host);
        assert!(!hosts[0].text.contains(">>Meet the"));
        assert!(hosts[0].text.contains(&format!("#next {together_name}")));
        assert!(hosts[0].text.contains(&format!("<< Alliance {host_label}")));
        assert_eq!(all.alone[runner].len(), 1);
        // The addon's set lines: one set, each guide alone listing its character's parts,
        // alone then together; the guide together its own.
        // Each ends with the journey's fingerprint, the same for all its guides: alone and
        // together are one plan, so the characters aren't on different guides while apart.
        let plans: Vec<String> = all
            .all()
            .map(|part| {
                part.text
                    .lines()
                    .find_map(|line| line.strip_prefix(crate::SET_PREFIX))
                    .and_then(|fields| fields.rsplit_once(" | "))
                    .map(|(_, plan)| plan.to_owned())
                    .unwrap_or_default()
            })
            .collect();
        assert!(plans[0].len() == 16, "{plans:?}");
        assert!(plans.iter().all(|plan| *plan == plans[0]), "{plans:?}");
        let set = |text: &str| -> String {
            text.lines()
                .find_map(|line| line.strip_prefix(crate::SET_PREFIX))
                .and_then(|fields| fields.rsplit_once(" | "))
                .map(|(fields, _)| fields.to_owned())
                .unwrap_or_default()
        };
        let alone_label = format!("alone {}", levels(&parts[0]));
        let together_label = format!("together {}", levels(together));
        assert_eq!(
            set(&parts[0].text),
            format!("Warrior and Mage 1-5 | v1 | {alone_label} | {alone_label}; {together_label}")
        );
        assert_eq!(
            set(&together.text),
            format!("Warrior and Mage 1-5 | v1 | {together_label} | {together_label}")
        );

        // One list and one map for the page, numbered on from section to section.
        let (rows, sections) = guides.rows();
        assert!(
            rows.iter()
                .enumerate()
                .all(|(index, row)| row.number == index + 1)
        );
        let titles: Vec<&str> = sections.iter().map(|(_, title)| title.as_str()).collect();
        assert_eq!(titles.len(), 3);
        assert!(titles[0].starts_with("Warrior alone, from"));
        assert!(titles[2].starts_with("Together, from"));
        let together_from = sections[2].0;
        assert_eq!(
            rows.len() - together_from + 1,
            journey.together.1.reports.len()
        );
        let map = guides.map();
        assert_eq!(map.start, ABBEY);
        let numbers: Vec<usize> = map.steps.iter().map(|step| step.number).collect();
        assert_eq!(numbers, (1..=rows.len()).collect::<Vec<_>>());
        // Each character's steps alone are its own, on the list and the map.
        let first_alone = sections[0].0;
        assert_eq!(rows[first_alone - 1].members, [0]);
        assert_eq!(map.steps[first_alone - 1].members, [0]);
        assert_eq!(rows[sections[1].0 - 1].members, [1]);
        assert_eq!(rows[first_alone - 1].levels.len(), 2);
        // The addon file registers each guide once: both alone, then the one together.
        let file = guides.restedxp();
        assert_eq!(
            file.matches("RXPGuides.RegisterGuide").count(),
            all.alone[0].len() + all.alone[1].len() + shared.len()
        );
        assert_eq!(
            all.all().count(),
            file.matches("RXPGuides.RegisterGuide").count()
        );
        Ok(())
    }

    #[test]
    fn copies_starting_apart_keep_a_guide_each_together() -> TestResult {
        // Two Human Warriors: RestedXP can't tell them apart, so each goes on with its own.
        let (data, journey) = plan_apart(Class::Warrior)?;
        let mut alone = Vec::new();
        let guides = guides(&data, &journey, &mut alone);
        let all = guides.all_parts();
        let Together::Each(each) = &all.together else {
            return Err("a guide each together for copies".into());
        };
        assert_eq!(each.len(), 2);
        for (member, own) in each.iter().enumerate() {
            let parts = all.of(member);
            let first_together = own.first().ok_or("a part together")?;
            if let Some(last_alone) = all.alone[member].last() {
                assert!(
                    last_alone
                        .text
                        .contains(&format!("#next {}", first_together.name))
                );
            }
            assert_eq!(parts.len(), all.alone[member].len() + own.len());
            assert_eq!(parts.last().map(|part| part.of), Some(parts.len()));
        }
        assert_ne!(each[0][0].name, each[1][0].name, "each its own");
        Ok(())
    }
}
