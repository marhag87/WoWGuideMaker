//! A split group's guides (see `docs/groups.md`, starting apart): each character alone from its
//! own start, then everyone together from where they meet.

use std::fmt::Write;
use std::iter::once;

use planner::journey::DANGER_LEVELS;
use planner::journey::Meeting;
use serde::Deserialize;
use serde::Serialize;
use sim::Step;

use crate::GUIDE_PREFIX;
use crate::Guide;
use crate::GuideMap;
use crate::GuidePart;
use crate::Naming;
use crate::Row;
use crate::clean;
use crate::clock;
use crate::encode_game_string;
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
            rows.extend(part.into_iter().map(|row| Row {
                number: row.number + offset,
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
        for (_, guide) in self.sections() {
            let map = guide.map();
            start.get_or_insert(map.start);
            let offset = steps.len();
            steps.extend(map.steps.into_iter().map(|mut step| {
                step.number += offset;
                step
            }));
        }
        GuideMap {
            start: start.unwrap_or(self.meeting.place),
            zones: self.together.zones_passed(&steps),
            steps,
        }
    }

    /// How many of this character's RestedXP guides ([`Journey::parts`]) are alone: the first
    /// ones.
    pub fn alone_part_count(&self, member: usize) -> usize {
        self.alone
            .get(member)
            .filter(|guide| !guide.reports.is_empty())
            .map_or(0, |guide| guide.part_ranges().len())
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

    /// This character's RestedXP guides: alone, then together, the last part alone going on
    /// to the first together (`#next`). Numbered across both.
    pub fn parts(&self, member: usize) -> Vec<GuidePart> {
        let together = self.together.for_member(member);
        let shown_for = together.shown_for();
        let mut parts = Vec::new();
        let mut after = together.parts();
        if let Some(alone) = self
            .alone
            .get(member)
            .filter(|guide| !guide.reports.is_empty())
        {
            // "Druid alone 1-6 v1", then "Druid & Rogue 6-12 v1" together.
            let naming = Naming::Group {
                who: format!("{} alone", clean(&self.member_label(member))),
                tag: clean(&alone.tag()),
                title: None,
            };
            let meet = self
                .runs(member)
                .then(|| format!("Meet the {} here", self.member_label(self.meeting.host)));
            parts = alone.parts_named(
                &naming,
                &shown_for,
                after.first().map(|part| part.name.as_str()),
                meet.as_deref(),
            );
        }
        parts.append(&mut after);
        let of = parts.len();
        for (index, part) in parts.iter_mut().enumerate() {
            part.number = index + 1;
            part.of = of;
        }
        parts
    }

    /// This character's guide strings for the addon's Import guide box: alone, then together.
    pub fn game_strings(&self, member: usize) -> Vec<String> {
        self.parts(member)
            .iter()
            .map(|part| encode_game_string(GUIDE_PREFIX, part.text.as_bytes()))
            .collect()
    }

    /// The RestedXP guide file (Lua): every character's guides, each shown only for its
    /// character.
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
        for member in 0..self.group_size() {
            for part in self.parts(member) {
                let _ = writeln!(out, "RXPGuides.RegisterGuide([=[");
                out.push_str(&part.text);
                let _ = writeln!(out, "]=])");
            }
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
            professions: Default::default(),
            materials_on_hand: Default::default(),
        }
    }

    #[test]
    fn a_journey_guide_goes_alone_then_meets_then_together() -> TestResult {
        let data = model::fixture::thornvale();
        let world = World::new(&data);
        let abbey = Position::new(MapId(0), 400.0, 400.0);
        let brookmere = Position::new(MapId(0), 1400.0, 300.0);
        let settings = Settings {
            members: Members::new(vec![member(Class::Warrior), member(Class::Mage)])?,
            start: abbey,
            dungeon_runs: Default::default(),
        };
        let split = Split {
            starts: vec![abbey, brookmere],
            // Only at 3: both alone first.
            levels: vec![3],
        };
        let options = PlanOptions {
            target_level: 5,
            class_quests: false,
            ..PlanOptions::default()
        };
        let journey = plan_journey(
            &world,
            &TimeModel::default(),
            &settings,
            &split,
            &options,
            &mut |_| {},
        )?;
        let guide = |settings, reports| Guide {
            dataset: &data,
            name: "Warrior and Mage 1-5",
            settings,
            reports,
            version: 1,
            label: None,
            member: 0,
            title: None,
        };
        let alone: Vec<Guide<'_>> = journey
            .alone
            .iter()
            .map(|(settings, planned)| guide(settings, &planned.reports))
            .collect();
        let together = guide(&journey.together.0, &journey.together.1.reports);
        let guides = Journey {
            alone: &alone,
            together,
            meeting: &journey.meeting,
            tried: &journey.tried,
        };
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

        // The runner's guide alone ends where they meet and goes on to its guide together.
        let parts = guides.parts(runner);
        assert!(parts.len() >= 2);
        // Named short, by who and the runner's own levels.
        let levels = |part: &GuidePart| format!("{}-{}", part.levels.0, part.levels.1);
        let together = parts.last().ok_or("a part together")?;
        let together_name = format!("{runner_label} & {host_label} {} v1", levels(together));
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
            parts.last().map(|part| part.name.clone()),
            Some(together_name)
        );
        assert!(
            parts
                .iter()
                .enumerate()
                .all(|(index, part)| { part.number == index + 1 && part.of == parts.len() })
        );
        // The host only waits: no meeting line.
        let hosts = guides.parts(host);
        assert!(!hosts[0].text.contains(">>Meet the"));
        assert_eq!(guides.alone_part_count(runner), 1);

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
        assert_eq!(map.start, abbey);
        let numbers: Vec<usize> = map.steps.iter().map(|step| step.number).collect();
        assert_eq!(numbers, (1..=rows.len()).collect::<Vec<_>>());
        assert_eq!(guides.game_strings(runner).len(), parts.len());
        let file = guides.restedxp();
        assert_eq!(
            file.matches("RXPGuides.RegisterGuide").count(),
            parts.len() + hosts.len()
        );
        Ok(())
    }
}
