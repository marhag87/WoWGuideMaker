//! Hand-made test datasets, for tests in this and other crates.
//!
//! Other crates enable the `fixture` feature in their `[dev-dependencies]`:
//!
//! ```toml
//! model = { workspace = true, features = ["fixture"] }
//! ```

use crate::dataset::Dataset;

/// Source of the Thornvale fixture (RON), see `fixtures/thornvale.ron`.
pub const THORNVALE_RON: &str = include_str!("../fixtures/thornvale.ron");

/// Thornvale: a fictional starting area with 25 quests, covering every model feature.
///
/// # Panics
///
/// Never, as long as the fixture file parses. The tests in this module check that it does.
pub fn thornvale() -> Dataset {
    ron::from_str(THORNVALE_RON).expect("Thornvale fixture is valid RON")
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;
    use crate::character::Class;
    use crate::character::Race;
    use crate::ids::ItemId;
    use crate::ids::QuestId;
    use crate::quest::Endpoint;
    use crate::quest::QuestTag;

    #[test]
    fn thornvale_parses_and_validates() {
        let data = thornvale();
        assert_eq!(data.quests.len(), 26);
        let issues: Vec<String> = data.validate().iter().map(ToString::to_string).collect();
        assert!(issues.is_empty(), "fixture has issues: {issues:#?}");
    }

    #[test]
    fn thornvale_round_trips_through_ron() -> TestResult {
        let data = thornvale();
        let text = ron::ser::to_string_pretty(&data, ron::ser::PrettyConfig::default())?;
        let back: Dataset = ron::from_str(&text)?;
        assert_eq!(back, data);
        Ok(())
    }

    #[test]
    fn thornvale_covers_features() -> TestResult {
        let data = thornvale();
        let plans = data.quest(QuestId(90019)).ok_or("item-started quest")?;
        assert_eq!(plans.starts, vec![Endpoint::Item(ItemId(90308))]);

        let warrior = data.quest(QuestId(90009)).ok_or("warrior quest")?;
        assert!(warrior.is_class_quest());
        assert!(warrior.requirements.allows(Race::Human, Class::Warrior));
        assert!(!warrior.requirements.allows(Race::Human, Class::Mage));

        let mine = data.quest(QuestId(90012)).ok_or("elite quest")?;
        assert!(mine.has_tag(QuestTag::Elite));
        assert_eq!(mine.suggested_group, 2);

        let peacebloom = data.item(ItemId(90303)).ok_or("vendor item")?;
        assert!(
            peacebloom
                .sources
                .iter()
                .any(|source| source.chance().is_none()),
            "Peacebloom has a vendor source"
        );

        let abbey = crate::position::Position::new(crate::ids::MapId(0), 400.0, 400.0);
        let (zone, x, y) = data.zone_at(&abbey).ok_or("abbey is in Thornvale")?;
        assert_eq!(zone.name, "Thornvale");
        assert!((x - 20.0).abs() < 1e-3 && (y - 40.0).abs() < 1e-3);

        let positions = data.endpoint_positions(Endpoint::Npc(crate::ids::NpcId(90110)));
        assert_eq!(positions.len(), 1, "Highport turn-in has a location");
        Ok(())
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let text = r#"(
            meta: (name: "dupes", version: "1"),
            items: [(id: 1, name: "A"), (id: 1, name: "B")],
        )"#;
        let error = ron::from_str::<Dataset>(text).expect_err("duplicate id");
        assert!(error.to_string().contains("duplicate item 1"), "{error}");
    }
}
