//! Time limits of timed quests. QuestieDB has no field for them, so they are read from the
//! objective text ("before the incense burns to ash in ten minutes").

/// Seconds allowed, when the text gives a limit in minutes: a number (digits or words) followed
/// by "minute(s)", with a word before it that makes it a limit ("in", "within", "under" and so
/// on).
pub fn time_limit(texts: &[String]) -> Option<f32> {
    texts.iter().find_map(|text| limit_in(text))
}

fn limit_in(text: &str) -> Option<f32> {
    let words: Vec<String> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.iter().enumerate().find_map(|(index, word)| {
        if !(word == "minute" || word == "minutes") || index == 0 {
            return None;
        }
        let minutes = number(&words[index - 1])?;
        // "in ten minutes", "within 5 minutes", "only 15 minutes"; not "ten minutes ago".
        let lead = words[..index - 1].iter().rev().take(3);
        let limiting = lead
            .into_iter()
            .any(|word| LIMIT_WORDS.contains(&word.as_str()));
        (limiting && minutes > 0.0).then_some(minutes * 60.0)
    })
}

const LIMIT_WORDS: &[&str] = &[
    "in", "within", "under", "before", "only", "have", "has", "than", "lasts", "last",
];

fn number(word: &str) -> Option<f32> {
    if let Ok(value) = word.parse::<f32>() {
        return Some(value);
    }
    let value = match word {
        "one" | "a" => 1.0,
        "two" => 2.0,
        "three" => 3.0,
        "four" => 4.0,
        "five" => 5.0,
        "six" => 6.0,
        "seven" => 7.0,
        "eight" => 8.0,
        "nine" => 9.0,
        "ten" => 10.0,
        "eleven" => 11.0,
        "twelve" => 12.0,
        "fifteen" => 15.0,
        "twenty" => 20.0,
        "twenty-five" => 25.0,
        "thirty" => 30.0,
        "forty-five" => 45.0,
        "sixty" => 60.0,
        _ => return None,
    };
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(text: &str) -> Option<f32> {
        time_limit(&[text.to_owned()])
    }

    #[test]
    fn reads_limits_in_words_and_digits() {
        assert_eq!(
            limit(
                "Carry the Smoldering Incense to the shrine of An'she and Mu'sha in the \
                 southeastern hills before the incense burns to ash in ten minutes!"
            ),
            Some(600.0)
        );
        assert_eq!(limit("Return within 5 minutes."), Some(300.0));
        assert_eq!(
            limit("You have only fifteen minutes before it spoils."),
            Some(900.0)
        );
    }

    #[test]
    fn ignores_minutes_that_are_not_a_limit() {
        assert_eq!(limit("He left ten minutes ago."), None);
        assert_eq!(limit("Kill 10 Kobold Vermin."), None);
        assert_eq!(limit("Minutes matter."), None);
    }
}
