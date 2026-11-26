//! The web app in headless Chrome. Run with the site built and `WGM_E2E=1`:
//!
//! ```text
//! cargo run --release -p cli -- web-data --dataset out/dataset.ron
//! cd crates/web; trunk build --release; cd ../..
//! WGM_E2E=1 cargo test -p e2e
//! ```
//!
//! One browser session runs the whole scenario, since loading the quest data is the slow part.

use e2e::Error;
use e2e::Page;

#[test]
fn the_web_app_plans_and_downloads_guides() -> Result<(), Error> {
    if !e2e::enabled() {
        return Ok(());
    }
    let url = e2e::serve(e2e::dist())?;
    let page = Page::open(&url)?;

    // A Tauren Hunter from Camp Narache, quick plan (no improvement pass).
    page.select("Race", "Tauren")?;
    page.select("Class", "Hunter")?;
    page.improve(false)?;
    let tauren = page.plan()?;
    assert_eq!(tauren.title, "Tauren Hunter 1-10");
    assert!(
        tauren.summary.starts_with("Predicted ") && tauren.summary.contains("to level 10"),
        "{}",
        tauren.summary
    );
    assert!(tauren.steps.len() > 40, "{} steps", tauren.steps.len());
    assert_eq!(tauren.steps[0].text, "Accept The Hunt Begins");
    assert!(
        tauren.steps[0].place.starts_with("Mulgore"),
        "{:?}",
        tauren.steps[0]
    );
    assert!(tauren.steps.iter().all(|step| !step.time.is_empty()));

    // Quests up to 2 levels above, put off strongly.
    page.select("Highest quest level", "2")?;
    page.select("Prefer quests at your level", "Strong")?;
    let at_level = page.plan()?;
    assert!(
        at_level.summary.contains("to level 10"),
        "{}",
        at_level.summary
    );
    page.select("Highest quest level", "0")?;
    page.select("Prefer quests at your level", "Mild")?;

    // Camping recipes list only the professions chosen.
    assert!(page.options("Camping 101 recipes")?.is_empty());
    page.check("Professions", "Fishing")?;
    page.check("Professions", "First Aid")?;
    assert_eq!(
        page.options("Camping 101 recipes")?,
        vec!["First Aid", "Fishing"]
    );

    // Downloads: the RestedXP addon zip and the Markdown guide.
    let files = page.downloads()?;
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec!["WoWGuideMaker_Guide.zip", "Tauren Hunter 1-10.md"]
    );
    let (_, zip) = &files[0];
    assert_eq!(&zip[..4], b"PK\x03\x04");
    let zip_text = String::from_utf8_lossy(zip);
    assert!(zip_text.contains("WoWGuideMaker_Guide/Guide.lua"));
    assert!(zip_text.contains("WoWGuideMaker_Guide/WoWGuideMaker_Guide.toc"));
    assert!(zip_text.contains("RXPGuides.RegisterGuide"));
    assert!(zip_text.contains("#name Tauren Hunter 1-10 "));
    let (_, markdown) = &files[1];
    let markdown = String::from_utf8_lossy(markdown);
    assert!(
        markdown.starts_with("# Tauren Hunter 1-10 ("),
        "{markdown:.80}"
    );

    // The guide as a string for the addon.
    let game = page.text("#game-string")?;
    let text = export::decode_game_string(export::GUIDE_PREFIX, &game)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the guide string decodes")?;
    assert!(text.contains("#name Tauren Hunter 1-10 "), "{text:.120}");
    // Stamped with the page's version, which the page shows.
    let version = page.text(".version")?;
    let build = version.strip_prefix("Version ").ok_or("a version line")?;
    assert!(!build.is_empty() && build != "unknown", "{version}");
    assert!(
        text.contains(&format!(
            "#name Tauren Hunter 1-10 {build}\n#version 1\n-- WoWGuideMaker web app {build}\n"
        )),
        "{text:.200}"
    );

    // A character pasted from the addon: plan from where it is.
    page.paste_character("not a character")?;
    assert!(
        page.text(".character .error")?
            .contains("not a character string"),
        "{}",
        page.text(".character")?
    );
    page.paste_character(&character())?;
    let summary = page.text(".character-summary")?;
    assert!(
        summary.starts_with("Tester: Tauren Hunter level 5"),
        "{summary}"
    );
    let replanned = page.plan()?;
    assert_eq!(replanned.title, "Tauren Hunter 1-10 (from level 5)");
    assert!(
        replanned
            .steps
            .iter()
            .all(|step| !step.text.contains("The Hunt Begins")),
        "done quests aren't planned again"
    );
    let game = page.text("#game-string")?;
    let text = export::decode_game_string(export::GUIDE_PREFIX, &game)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the re-planned guide string decodes")?;
    assert!(text.contains("#name Tauren Hunter 1-10 (from level 5) "));
    page.paste_character("")?;

    // Another race starts elsewhere.
    page.select("Race", "Human")?;
    page.select("Class", "Warrior")?;
    let human = page.plan()?;
    assert_eq!(human.title, "Human Warrior 1-10");
    assert!(
        human.steps[0].place.starts_with("Elwynn Forest"),
        "{:?}",
        human.steps[0]
    );

    // Skipping a quest re-plans without it, and the browser remembers it.
    assert!(page.skipped()?.is_empty());
    let quest = human
        .steps
        .iter()
        .skip(10)
        .find_map(|step| step.quest)
        .ok_or("a step with a quest")?;
    let without = page.skip(quest)?;
    assert!(
        without.steps.iter().all(|step| step.quest != Some(quest)),
        "skipped quest {quest} is still planned"
    );
    assert_eq!(page.skipped()?, vec![quest]);
    page.reload()?;
    assert_eq!(page.skipped()?, vec![quest], "kept across visits");
    page.unskip(quest)?;
    assert!(page.skipped()?.is_empty());
    page.reload()?;
    assert!(page.skipped()?.is_empty(), "unskipping is kept too");
    Ok(())
}

/// A level 5 Tauren Hunter in Bloodhoof who has done the Camp Narache quests, as the addon's
/// string.
fn character() -> String {
    use ciborium::Value;

    let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
    let int = |value: i64| Value::Integer(value.into());
    let snapshot = Value::Map(vec![
        (key("race"), key("Tauren")),
        (key("class"), key("HUNTER")),
        (key("level"), int(5)),
        (key("xp"), int(900)),
        (key("xpMax"), int(2800)),
        (
            key("position"),
            Value::Map(vec![
                (key("instance"), int(1)),
                (key("x"), Value::Float(-2337.5)),
                (key("y"), Value::Float(-372.25)),
            ]),
        ),
        (
            key("completed"),
            Value::Array(
                [747, 752, 753, 750, 755, 757, 3376, 781, 3092, 780]
                    .into_iter()
                    .map(int)
                    .collect(),
            ),
        ),
    ]);
    importer::snapshot::to_string(&Value::Map(vec![
        (key("character"), key("Tester")),
        (key("snapshot"), snapshot),
        (key("events"), Value::Array(Vec::new())),
    ]))
}
