//! RestedXP's guides, in the RXPGuides addon's format, read so that `wgm rxp` can time them
//! with the simulator. The guides are RestedXP's: read from where they are installed, never
//! copied into the repo.
//!
//! A file registers guides (`RXPGuides.RegisterGuide([[ ... ]])`). A guide's head names it
//! (`#name`), its group (`#group`), who it is for (`<< Horde`), the guide after it (`#next`)
//! and whose first guide it is (`#defaultfor`). Then its steps, each `step`, maybe `<< Orc`,
//! with tags (`#completewith next`, `#optional`, `#phase 4-6`) and elements, one a line:
//! `.accept 788 >> Accept Cutting Teeth << Orc`, the command and its arguments, the text
//! shown after `>>`, who the line is for after `<<`.

use model::Class;
use model::Faction;
use model::Race;

/// One guide.
#[derive(Debug, Clone, PartialEq)]
pub struct Guide {
    pub group: String,
    pub name: String,
    /// Who it is for (`<< Horde`).
    pub gate: Gate,
    /// The guides after it (`#next`): each line's choices, the first one there is, for those
    /// the line's gate lets through.
    pub next: Vec<(Vec<String>, Gate)>,
    /// Whose first guide it is (`#defaultfor Troll/Orc`).
    pub default_for: Option<Gate>,
    pub steps: Vec<GuideStep>,
}

/// One step of a guide.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GuideStep {
    /// Who it is for (`step << Warlock`).
    pub gate: Gate,
    /// Its tags, without the `#`: `("completewith", "next")`, `("optional", "")`.
    pub tags: Vec<(String, String)>,
    pub elements: Vec<Element>,
    /// All its lines, for names its elements don't give (the mobs to kill, the items to loot).
    pub text: String,
}

impl GuideStep {
    /// The value of a tag the step has.
    pub fn tag(&self, name: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|(tag, _)| tag == name)
            .map(|(_, value)| value.as_str())
    }
}

/// One element of a step: `.accept 788`.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Without the dot: `accept`.
    pub command: String,
    /// Split at commas and trimmed: `["96392", "1"]` for `.complete 96392,1`.
    pub args: Vec<String>,
    /// Who the line is for.
    pub gate: Gate,
}

impl Element {
    /// The argument at `index` as a number.
    pub fn number(&self, index: usize) -> Option<u32> {
        self.args.get(index)?.trim().parse().ok()
    }
}

/// Who something is for: RestedXP's `<< Orc/Troll !Hunter`. Every word must hold; a word holds
/// when any of its `/` choices does; `!` turns a choice round. Races, classes and factions are
/// known; other words (game versions: `tbc`, `wotlk`; `none`) never hold.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Gate(String);

impl Gate {
    pub fn new(text: &str) -> Gate {
        Gate(text.trim().to_lowercase())
    }

    pub fn holds(&self, who: &Who) -> bool {
        self.0.split_whitespace().all(|word| {
            word.split('/')
                .any(|choice| match choice.strip_prefix('!') {
                    Some(choice) => !who.is(choice),
                    None => who.is(choice),
                })
        })
    }
}

/// The character a guide is followed by, as RestedXP's gates name it.
#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    pub race: &'static str,
    pub class: &'static str,
    pub faction: &'static str,
}

impl Who {
    pub fn new(race: Race, class: Class) -> Who {
        Who {
            race: match race {
                Race::Human => "human",
                Race::Dwarf => "dwarf",
                Race::NightElf => "nightelf",
                Race::Gnome => "gnome",
                Race::Orc => "orc",
                Race::Undead => "undead",
                Race::Tauren => "tauren",
                Race::Troll => "troll",
                Race::SkyborneAlliance | Race::SkyborneHorde => "skyborne",
            },
            class: match class {
                Class::Warrior => "warrior",
                Class::Paladin => "paladin",
                Class::Hunter => "hunter",
                Class::Rogue => "rogue",
                Class::Priest => "priest",
                Class::Shaman => "shaman",
                Class::Mage => "mage",
                Class::Warlock => "warlock",
                Class::Druid => "druid",
            },
            faction: match race.faction() {
                Faction::Alliance => "alliance",
                Faction::Horde => "horde",
            },
        }
    }

    fn is(&self, word: &str) -> bool {
        word == self.race || word == self.class || word == self.faction
    }
}

/// The guides a file registers, in its order.
pub fn parse(text: &str) -> Vec<Guide> {
    const OPEN: &str = "RegisterGuide([[";
    let mut guides = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        rest = &rest[start + OPEN.len()..];
        let end = rest.find("]]").unwrap_or(rest.len());
        if let Some(guide) = parse_guide(&rest[..end]) {
            guides.push(guide);
        }
        rest = &rest[end..];
    }
    guides
}

/// One guide's text, between the brackets. `None` without a name.
fn parse_guide(text: &str) -> Option<Guide> {
    let mut guide = Guide {
        group: String::new(),
        name: String::new(),
        gate: Gate::default(),
        next: Vec::new(),
        default_for: None,
        steps: Vec::new(),
    };
    let mut step: Option<GuideStep> = None;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "step" || line.starts_with("step ") || line.starts_with("step<<") {
            guide.steps.extend(step.take());
            let (_, gate) = split_gate(&line["step".len()..]);
            step = Some(GuideStep {
                gate,
                ..GuideStep::default()
            });
            continue;
        }
        let Some(current) = step.as_mut() else {
            // The head.
            if let Some(gate) = line.strip_prefix("<<") {
                guide.gate = Gate::new(gate);
            } else if let Some((tag, value)) = tag(line) {
                let (value, gate) = split_gate(value);
                match tag {
                    "name" => guide.name = value.to_owned(),
                    "group" => guide.group = value.to_owned(),
                    "next" => guide.next.push((
                        value
                            .split(';')
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned)
                            .collect(),
                        gate,
                    )),
                    "defaultfor" => guide.default_for = Some(Gate::new(value)),
                    _ => {}
                }
            }
            continue;
        };
        current.text.push_str(line);
        current.text.push('\n');
        if let Some((name, value)) = tag(line) {
            current
                .tags
                .push((name.to_owned(), value.trim().to_owned()));
        } else if let Some(element) = line.strip_prefix('.') {
            let (element, gate) = split_gate(element);
            let command_part = element.split(">>").next().unwrap_or_default();
            let (command, args) = command_part
                .trim()
                .split_once(char::is_whitespace)
                .unwrap_or((command_part.trim(), ""));
            current.elements.push(Element {
                command: command.to_owned(),
                args: if args.trim().is_empty() {
                    Vec::new()
                } else {
                    args.split(',').map(|arg| arg.trim().to_owned()).collect()
                },
                gate,
            });
        }
    }
    guide.steps.extend(step);
    (!guide.name.is_empty()).then_some(guide)
}

/// A line without a comment: `--` at its start or after a space.
fn strip_comment(line: &str) -> &str {
    let trimmed = line.trim_start();
    if trimmed.starts_with("--") {
        return "";
    }
    match line.find(" --") {
        Some(at) => &line[..at],
        None => line,
    }
}

/// `#name value`: the tag and its value.
fn tag(line: &str) -> Option<(&str, &str)> {
    let line = line.strip_prefix('#')?;
    Some(line.split_once(char::is_whitespace).unwrap_or((line, "")))
}

/// A line and who it is for, at its last `<<`.
pub fn split_gate(line: &str) -> (&str, Gate) {
    match line.rfind("<<") {
        Some(at) => (line[..at].trim(), Gate::new(&line[at + 2..])),
        None => (line.trim(), Gate::default()),
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::Race;

    use super::Gate;
    use super::Who;
    use super::parse;

    const GUIDE: &str = r#"local faction = UnitFactionGroup("player")
RXPGuides.RegisterGuide([[
#forever
<< Horde
#name 1-6 Durotar
#group RestedXP Forever Guide (H)
#defaultfor Troll/Orc
#next 6-10 Durotar;Other Group\6-10 Elsewhere << !Hunter

step << !Orc !Troll
    #completewith next
    +|cRXP_WARN_Wrong guide|r
step
    .goto 1411/1,-4251.46,-607.35
    >>Talk to |cRXP_FRIENDLY_Kaltunk|r
    .accept 4641 >>Accept Your Place In The World
    .target Kaltunk
step << Warrior/Shaman
    .train 6673 >>Train [Battle Shout] << Warrior
    .collect 159,10,6394,1 << !Hunter --Refreshing Spring Water (10)
    --.accept 97279 >>Accept Wayward Weapons
]])
"#;

    #[test]
    fn a_guide_is_read_with_its_steps() {
        let guides = parse(GUIDE);
        assert_eq!(guides.len(), 1);
        let guide = &guides[0];
        assert_eq!(guide.name, "1-6 Durotar");
        assert_eq!(guide.group, "RestedXP Forever Guide (H)");
        assert_eq!(guide.gate, Gate::new("Horde"));
        assert_eq!(
            guide.next,
            vec![(
                vec![
                    "6-10 Durotar".to_owned(),
                    "Other Group\\6-10 Elsewhere".to_owned()
                ],
                Gate::new("!Hunter")
            )]
        );
        assert_eq!(guide.steps.len(), 3);
        assert_eq!(guide.steps[0].tag("completewith"), Some("next"));
        let accept = &guide.steps[1].elements;
        assert_eq!(accept[0].command, "goto");
        assert_eq!(accept[0].args, ["1411/1", "-4251.46", "-607.35"]);
        assert_eq!(accept[1].command, "accept");
        assert_eq!(accept[1].number(0), Some(4641));
        assert_eq!(accept[2].args, ["Kaltunk"]);
        let train = &guide.steps[2];
        assert_eq!(train.elements.len(), 2, "the commented accept left out");
        assert_eq!(train.elements[0].gate, Gate::new("Warrior"));
        assert_eq!(train.elements[1].args, ["159", "10", "6394", "1"]);
        assert_eq!(train.elements[1].gate, Gate::new("!Hunter"));
    }

    #[test]
    fn gates_hold_for_races_classes_and_factions() {
        let orc_rogue = Who::new(Race::Orc, Class::Rogue);
        let holds = |gate: &str| Gate::new(gate).holds(&orc_rogue);
        assert!(holds(""));
        assert!(holds("Horde"));
        assert!(holds("Troll/Orc"));
        assert!(holds("Horde !Hunter"));
        assert!(!holds("!Orc !Troll"));
        assert!(!holds("Alliance"));
        assert!(holds("!NightElf !Hunter/!Dwarf"));
        assert!(!holds("none Horde"));
        assert!(holds("!tbc !wotlk"));
    }
}
