//! Objective counts. Questie doesn't store how many kills or items an objective needs, only
//! which. The counts usually appear in the quest's objective text ("Kill 10 Kobold Vermin",
//! "Bring 8 pieces of Tough Wolf Meat"), so they are recovered from there. These are guesses:
//! the converter marks them `Source::Heuristic`.

/// Count for the objective whose target is called `name`, from the quest's objective text.
///
/// Looks for the target name, then for shorter endings of it ("Tidehunters" for
/// "Murloc Tidehunter", "Vials of Spider Venom" for "Vial of Spider Venom"), allowing plurals.
/// Takes the closest number in the few words before a mention; later mentions are checked when
/// an earlier one has no number. Mentions without any number mean a single kill or item
/// ("bring Kurzen's Head"), so the count is 1.
///
/// `None` when the name doesn't appear in the text at all.
pub fn count_for(objectives_text: &[String], name: &str) -> Option<u16> {
    let name = name.to_lowercase();
    let words: Vec<&str> = name.split_whitespace().collect();
    let candidates = (0..words.len())
        .map(|start| words[start..].join(" "))
        .filter(|candidate| candidate.len() >= 4);
    for candidate in candidates {
        // Every mention counts: the number may sit at a later one ("smash the Picks to create
        // Broken Tools. Bring 5 Broken Tools to Baine").
        let mut mentioned = false;
        for line in objectives_text {
            let line = line.to_lowercase();
            let mut start = 0;
            while let Some(found) = find_name(&line[start..], &candidate) {
                let position = start + found;
                mentioned = true;
                if let Some(count) = number_before(&line[..position]) {
                    return Some(count);
                }
                start = position + line[position..].chars().next().map_or(1, char::len_utf8);
            }
        }
        if mentioned {
            return Some(1);
        }
    }
    None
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

/// Closest number within the 4 words before `prefix`'s end.
fn number_before(prefix: &str) -> Option<u16> {
    words(prefix).rev().take(4).find_map(parse_count)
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
        assert_eq!(count_for(&lines, "Kobold Vermin"), Some(10));
    }

    #[test]
    fn item_count_with_filler_words() {
        let lines = text("Bring 8 pieces of Tough Wolf Meat to Eagan Peltskinner.");
        assert_eq!(count_for(&lines, "Tough Wolf Meat"), Some(8));
    }

    #[test]
    fn plural_name() {
        let lines = text("Kill 8 Young Wolves near the abbey.");
        assert_eq!(count_for(&lines, "Young Wolf"), Some(8));
    }

    #[test]
    fn multiple_objectives() {
        let lines = text("Kill 6 Murk Fins and bring 5 Murk Fin Scales to the Magistrate.");
        assert_eq!(count_for(&lines, "Murk Fin Scale"), Some(5));
        assert_eq!(count_for(&lines, "Murk Fin"), Some(6));
    }

    #[test]
    fn name_without_number_is_one() {
        let lines = text("Kill 6 Kurzen Elite, 4 Kurzen Subchiefs, and bring Kurzen's Head.");
        assert_eq!(count_for(&lines, "Kurzen's Head"), Some(1));
        assert_eq!(count_for(&lines, "Kurzen Subchief"), Some(4));
    }

    #[test]
    fn a_later_mention_can_hold_the_number() {
        let lines = text(
            "Collect 5 Prospector's Picks.|At a forge, smash the Prospector's Picks to create              Broken Tools.|Bring 5 Broken Tools to Baine Bloodhoof in Bloodhoof Village.",
        );
        assert_eq!(count_for(&lines, "Broken Tools"), Some(5));
    }

    #[test]
    fn name_ending_matches() {
        let lines = text("Kill 7 Tidehunters, 7 Warriors and 5 Oracles.");
        assert_eq!(count_for(&lines, "Murloc Tidehunter"), Some(7));
        assert_eq!(count_for(&lines, "Murloc Oracle"), Some(5));
        let lines = text("Bring 10 Ghoul Fangs and 5 Vials of Spider Venom to Madame Eva.");
        assert_eq!(count_for(&lines, "Vial of Spider Venom"), Some(5));
    }

    #[test]
    fn no_name_no_number() {
        let lines = text("Speak with Chef Grual.");
        assert_eq!(count_for(&lines, "Gnoll Paw"), None);
        assert_eq!(only_number(&lines), None);
    }

    #[test]
    fn only_number_when_unique() {
        assert_eq!(only_number(&text("Gather 12 of the things.")), Some(12));
        assert_eq!(only_number(&text("Gather 12 things and 4 others.")), None);
    }
}
