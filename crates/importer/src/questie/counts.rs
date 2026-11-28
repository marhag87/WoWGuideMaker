//! Objective counts. Questie doesn't store how many kills or items an objective needs, only
//! which. The counts usually appear in the quest's objective text ("Kill 10 Kobold Vermin",
//! "Bring 8 pieces of Tough Wolf Meat"), so they are recovered from there. These are guesses:
//! the converter marks them `Source::Heuristic`.

/// Count for the objective whose target is called `name`, from the quest's objective text.
/// `siblings` are the names of all the quest's targets (this one may be among them).
///
/// Looks for the target name, then for shorter endings of it ("Tidehunters" for
/// "Murloc Tidehunter", "Vials of Spider Venom" for "Vial of Spider Venom"), allowing plurals.
/// Takes the closest number in the few words before a mention, within its clause: a number
/// doesn't carry across a comma or an "and" ("2 Priests and Captain Ironhill"). Later mentions
/// are checked when an earlier one has no number. Mentions without any number mean a single
/// kill or item ("bring Kurzen's Head"), so the count is 1.
///
/// Mentions inside a longer sibling's name don't count ("Night Web Spiders" in "Young Night
/// Web Spiders"). When the ending found is shared by several siblings ("the 3 Scytheclaw
/// nests" for three nests), its number is their total, split evenly.
///
/// `None` when the name doesn't appear in the text at all.
pub fn count_for(objectives_text: &[String], name: &str, siblings: &[&str]) -> Option<u16> {
    let name = name.to_lowercase();
    let siblings: Vec<String> = siblings
        .iter()
        .map(|sibling| sibling.to_lowercase())
        .filter(|sibling| *sibling != name && !sibling.is_empty())
        .collect();
    let words: Vec<&str> = name.split_whitespace().collect();
    let candidates = (0..words.len())
        .map(|start| words[start..].join(" "))
        .filter(|candidate| candidate.len() >= 4);
    for candidate in candidates {
        // Siblings whose names end the same way share a shortened mention's number.
        let sharing = if candidate == name {
            1
        } else {
            1 + siblings
                .iter()
                .filter(|sibling| ends_with_words(sibling, &candidate))
                .count()
        };
        let longer: Vec<&String> = siblings
            .iter()
            .filter(|sibling| sibling.len() > candidate.len() && sibling.contains(&candidate))
            .collect();
        // Every mention counts: the number may sit at a later one ("smash the Picks to create
        // Broken Tools. Bring 5 Broken Tools to Baine").
        let mut mentioned = false;
        for line in objectives_text {
            let line = line.to_lowercase();
            let mut start = 0;
            while let Some(found) = find_name(&line[start..], &candidate) {
                let position = start + found;
                start = position + line[position..].chars().next().map_or(1, char::len_utf8);
                if longer
                    .iter()
                    .any(|sibling| covered(&line, position, sibling))
                {
                    continue;
                }
                mentioned = true;
                if let Some(count) = number_before(&line[..position]) {
                    let sharing = u16::try_from(sharing).unwrap_or(u16::MAX);
                    return Some(if sharing <= 1 {
                        count
                    } else if count % sharing == 0 {
                        count / sharing
                    } else {
                        1
                    });
                }
            }
        }
        if mentioned {
            return Some(1);
        }
    }
    None
}

/// Whether `name` ends with the words of `ending` ("blue raptor nest" ends with "nest").
fn ends_with_words(name: &str, ending: &str) -> bool {
    name == ending
        || name
            .strip_suffix(ending)
            .is_some_and(|rest| rest.ends_with(' '))
}

/// Whether the text at `position` lies inside a mention of `longer`, plurals included.
fn covered(line: &str, position: usize, longer: &str) -> bool {
    let mut start = 0;
    while let Some(found) = find_name(&line[start..], longer) {
        let at = start + found;
        if (at..at + longer.len()).contains(&position) {
            return true;
        }
        start = at + line[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Whether the objective text asks to kill the target called `name`: a kill word ("kill",
/// "slay", "hunt", ...) in the same sentence before a mention of it, not cut off by "then" or
/// "return" ("Kill 10 Kobold Vermin, then return to Marshal McBride" doesn't ask to kill
/// McBride). Lists count: "Kill 6 Dalaran Summoners and 12 Elemental Slaves". Mentions inside
/// a longer sibling's name don't count, as for [`count_for`].
pub fn asks_to_kill(objectives_text: &[String], name: &str, siblings: &[&str]) -> bool {
    let name = name.to_lowercase();
    if name.is_empty() {
        return false;
    }
    let longer: Vec<String> = siblings
        .iter()
        .map(|sibling| sibling.to_lowercase())
        .filter(|sibling| sibling.len() > name.len() && sibling.contains(&name))
        .collect();
    objectives_text.iter().any(|line| {
        let line = line.to_lowercase();
        let mut start = 0;
        while let Some(found) = find_name(&line[start..], &name) {
            let position = start + found;
            start = position + line[position..].chars().next().map_or(1, char::len_utf8);
            if longer
                .iter()
                .any(|sibling| covered(&line, position, sibling))
            {
                continue;
            }
            let sentence = sentence_before(&line[..position]);
            if sentence
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| KILL_WORDS.contains(&word))
            {
                return true;
            }
        }
        false
    })
}

const KILL_WORDS: &[&str] = &[
    "kill",
    "kills",
    "killed",
    "slay",
    "slain",
    "hunt",
    "destroy",
    "defeat",
    "eliminate",
    "eliminated",
    "slaughter",
    "cull",
    "exterminate",
    "dispatch",
];

/// The end of `prefix` after the last sentence break, a Questie `|` line break, or the words
/// "then" and "return", which start the next task.
fn sentence_before(prefix: &str) -> &str {
    let mut cut = 0;
    let mut chars = prefix.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let sentence_end = c == '.' && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if matches!(c, ';' | '|') || sentence_end {
            cut = index + c.len_utf8();
        }
    }
    for word in [" then ", " return "] {
        if let Some(index) = prefix.rfind(word) {
            cut = cut.max(index + word.len());
        }
    }
    &prefix[cut..]
}

/// When a quest has a single objective and its text holds a single number, that number.
pub fn only_number(objectives_text: &[String]) -> Option<u16> {
    let numbers: Vec<u16> = objectives_text
        .iter()
        .flat_map(|line| words(line).filter_map(parse_count).collect::<Vec<_>>())
        .collect();
    match numbers.as_slice() {
        [number] => Some(*number),
        _ => None,
    }
}

fn find_name(line: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    if let Some(position) = line.find(name) {
        return Some(position);
    }
    // Plural forms: drop up to 3 trailing characters ("wolf" → "wol" matches "wolves").
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    for drop in 1..=3.min(chars.len().saturating_sub(4)) {
        let prefix = &name[..chars[chars.len() - drop].0];
        if let Some(position) = line.find(prefix) {
            return Some(position);
        }
    }
    None
}

/// Closest number within the 4 words before `prefix`'s end, in the same clause.
fn number_before(prefix: &str) -> Option<u16> {
    words(last_clause(prefix))
        .rev()
        .take(4)
        .find_map(parse_count)
}

/// The end of `prefix` after its last clause break: a comma, semicolon, colon, the end of a
/// sentence, Questie's `|` line break, or the words "and", "or" and "then".
fn last_clause(prefix: &str) -> &str {
    let mut cut = 0;
    let mut chars = prefix.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let sentence_end = c == '.' && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if matches!(c, ',' | ';' | ':' | '|') || sentence_end {
            cut = index + c.len_utf8();
        }
    }
    for word in [" and ", " or ", " then "] {
        if let Some(index) = prefix.rfind(word) {
            cut = cut.max(index + word.len());
        }
    }
    &prefix[cut..]
}

fn words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
        .filter(|word| !word.is_empty())
}

fn parse_count(word: &str) -> Option<u16> {
    let word = word
        .trim_start_matches('x')
        .trim_end_matches(['x', '.', ':', ';']);
    word.parse().ok().filter(|&count| count > 0 && count <= 250)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &str) -> Vec<String> {
        vec![line.to_owned()]
    }

    #[test]
    fn kill_count() {
        let lines = text("Kill 10 Kobold Vermin, then return to Marshal McBride.");
        assert_eq!(count_for(&lines, "Kobold Vermin", &[]), Some(10));
    }

    #[test]
    fn item_count_with_filler_words() {
        let lines = text("Bring 8 pieces of Tough Wolf Meat to Eagan Peltskinner.");
        assert_eq!(count_for(&lines, "Tough Wolf Meat", &[]), Some(8));
    }

    #[test]
    fn plural_name() {
        let lines = text("Kill 8 Young Wolves near the abbey.");
        assert_eq!(count_for(&lines, "Young Wolf", &[]), Some(8));
    }

    #[test]
    fn multiple_objectives() {
        let lines = text("Kill 6 Murk Fins and bring 5 Murk Fin Scales to the Magistrate.");
        assert_eq!(count_for(&lines, "Murk Fin Scale", &[]), Some(5));
        assert_eq!(count_for(&lines, "Murk Fin", &[]), Some(6));
    }

    #[test]
    fn name_without_number_is_one() {
        let lines = text("Kill 6 Kurzen Elite, 4 Kurzen Subchiefs, and bring Kurzen's Head.");
        assert_eq!(count_for(&lines, "Kurzen's Head", &[]), Some(1));
        assert_eq!(count_for(&lines, "Kurzen Subchief", &[]), Some(4));
    }

    #[test]
    fn a_later_mention_can_hold_the_number() {
        let lines = text(
            "Collect 5 Prospector's Picks.|At a forge, smash the Prospector's Picks to create              Broken Tools.|Bring 5 Broken Tools to Baine Bloodhoof in Bloodhoof Village.",
        );
        assert_eq!(count_for(&lines, "Broken Tools", &[]), Some(5));
    }

    #[test]
    fn name_ending_matches() {
        let lines = text("Kill 7 Tidehunters, 7 Warriors and 5 Oracles.");
        assert_eq!(count_for(&lines, "Murloc Tidehunter", &[]), Some(7));
        assert_eq!(count_for(&lines, "Murloc Oracle", &[]), Some(5));
        let lines = text("Bring 10 Ghoul Fangs and 5 Vials of Spider Venom to Madame Eva.");
        assert_eq!(count_for(&lines, "Vial of Spider Venom", &[]), Some(5));
    }

    #[test]
    fn numbers_stay_in_their_clause() {
        let lines = text("Kill 10 Syndicate Watchmen, 2 Priests and Captain Ironhill.");
        assert_eq!(count_for(&lines, "Captain Ironhill", &[]), Some(1));
        let lines = text("Bring 10 Ghoul Fangs and 5 Vials of Spider Venom to Madame Eva.");
        assert_eq!(count_for(&lines, "Ghoul Fang", &[]), Some(10));
        let lines = text("Bring 5 Fungus Stalks; then find the Mire Lord Fungus.");
        assert_eq!(count_for(&lines, "Mire Lord Fungus", &[]), Some(1));
    }

    #[test]
    fn a_longer_sibling_name_is_not_a_mention() {
        let lines = text("Kill 10 Young Night Web Spiders and 8 Night Web Spiders.");
        let siblings = ["Young Night Web Spider", "Night Web Spider"];
        assert_eq!(count_for(&lines, "Night Web Spider", &siblings), Some(8));
        assert_eq!(
            count_for(&lines, "Young Night Web Spider", &siblings),
            Some(10)
        );
    }

    #[test]
    fn a_shared_ending_splits_its_total() {
        let lines = text("Destroy the 3 Scytheclaw nests in the Barrens.");
        let nests = ["Blue Raptor Nest", "Yellow Raptor Nest", "Red Raptor Nest"];
        for nest in nests {
            assert_eq!(count_for(&lines, nest, &nests), Some(1), "{nest}");
        }
        // Not shared: the ending's number is this target's own.
        let lines = text("Kill 7 Tidehunters, 7 Warriors and 5 Oracles.");
        let murlocs = ["Murloc Tidehunter", "Murloc Warrior", "Murloc Oracle"];
        assert_eq!(count_for(&lines, "Murloc Oracle", &murlocs), Some(5));
    }

    #[test]
    fn kills_are_asked_for_by_name() {
        let boars = text("Kill 10 Mottled Boars then return to Gornek at the Den.");
        assert!(asks_to_kill(&boars, "Mottled Boar", &[]));
        assert!(
            !asks_to_kill(&boars, "Gornek", &[]),
            "the quest giver isn't a target"
        );
        let slaves = text("Kill 6 Dalaran Summoners and 12 Elemental Slaves, then return.");
        assert!(asks_to_kill(&slaves, "Elemental Slave", &[]));
        let vuldren = text("Slay 8 Vuldren Juveniles in Thendal Grove.");
        assert!(asks_to_kill(&vuldren, "Vuldren Juvenile", &[]));
        let heal = text("Heal 5 Injured Deathguard with your Holy Light ability.");
        assert!(!asks_to_kill(&heal, "Injured Deathguard", &[]));
        let free = text("Free 15 Darrowshire Spirits and return to Carlin Redpath.");
        assert!(!asks_to_kill(&free, "Darrowshire Spirit", &[]));
    }

    #[test]
    fn no_name_no_number() {
        let lines = text("Speak with Chef Grual.");
        assert_eq!(count_for(&lines, "Gnoll Paw", &[]), None);
        assert_eq!(only_number(&lines), None);
    }

    #[test]
    fn only_number_when_unique() {
        assert_eq!(only_number(&text("Gather 12 of the things.")), Some(12));
        assert_eq!(only_number(&text("Gather 12 things and 4 others.")), None);
    }
}
