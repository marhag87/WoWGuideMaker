//! The web app in headless Chrome. Ignored by default; run them with the site built:
//!
//! ```text
//! cargo run --release -p cli -- web-data --dataset out/dataset.ron
//! cd crates/web; trunk build --release; cd ../..
//! cargo test -p e2e -- --ignored
//! ```
//!
//! One browser session runs the whole scenario, since loading the quest data is the slow part.

use e2e::Error;
use e2e::Page;

#[test]
#[ignore = "needs the built site (trunk build --release in crates/web); run with --ignored"]
fn the_web_app_plans_and_downloads_guides() -> Result<(), Error> {
    let url = e2e::serve(e2e::dist())?;
    let page = Page::open(&url)?;

    // The dataset is fetched with its content hash, so caches can't mix versions.
    let fetched = page.eval(
        "performance.getEntriesByType('resource').map(entry => entry.name).filter(name => name.includes('dataset.cbor'))",
    )?;
    let hashed = fetched.as_array().is_some_and(|names| {
        names
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|name| {
                name.rsplit_once("dataset.cbor?v=")
                    .is_some_and(|(_, hash)| {
                        hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit())
                    })
            })
    });
    assert!(hashed, "dataset.cbor?v=<hash>: {fetched}");

    // OpenMap's licence is shipped and linked from the footer.
    let licence = page.eval("fetch('OpenMap-MIT.txt').then(response => response.text())")?;
    assert!(
        licence
            .as_str()
            .is_some_and(|text| text.starts_with("MIT License")),
        "{licence}"
    );
    assert!(page.text("footer")?.contains("OpenMap"));

    // A new character plans 1-20 by default. The rest plans 1-10 to stay quick: a target set
    // by hand stays, also for a pasted character (the defaults are checked at the end).
    assert_eq!(page.value("Target level")?, "20");
    page.fill("Target level", "10")?;
    page.wait_for("() => document.querySelector('.form input[type=number]').value === '10'")?;

    // A plan with the improvement pass runs in the worker: the page keeps responding while it
    // plans.
    let busy = page.eval(
        "(async () => {
            document.querySelector('.form > button').click();
            await new Promise(resolve => setTimeout(resolve, 100));
            const planning = document.querySelector('.form > button').textContent === 'Planning…';
            const started = performance.now();
            await new Promise(resolve => setTimeout(resolve, 50));
            return { planning, delay: performance.now() - started };
        })()",
    )?;
    let delay = busy["delay"].as_f64().unwrap_or(f64::INFINITY);
    assert_eq!(
        busy["planning"].as_bool(),
        Some(true),
        "still planning (the improvement pass takes seconds)"
    );
    assert!(
        delay < 1000.0,
        "the page froze for {delay} ms while planning"
    );
    // Meanwhile the worker reports how far it has got: the levels, what it is doing, a bar.
    // Planning before the improvement pass takes over 10 s over the terrain graphs: a minute.
    let seen = page.eval(
        "(async () => {
            for (let i = 0; i < 6000; i++) {
                const text = document.querySelector('.progress')?.textContent ?? '';
                const bar = document.querySelector('.progress progress')?.value ?? 0;
                if (text.includes('improving the route') && bar > 0) return text;
                if (document.querySelector('.form > button').textContent !== 'Planning…') {
                    return 'finished before improving showed: ' + text;
                }
                await new Promise(resolve => setTimeout(resolve, 10));
            }
            return 'nothing shown';
        })()",
    )?;
    assert!(
        seen.as_str()
            .is_some_and(|text| text.starts_with("Levels 1–10: improving the route, pass ")),
        "{seen}"
    );
    page.wait_for("() => document.querySelector('.guide') !== null")?;
    page.wait_for("() => document.querySelector('.form > button').textContent !== 'Planning…'")?;
    assert!(
        !page.exists(".progress")?,
        "progress goes once the guide is planned"
    );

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
    // A new character knows only its home city's flight point (the others it gets at flight
    // masters on the way): a Tauren knows Thunder Bluff's.
    assert!(
        tauren
            .steps
            .iter()
            .all(|step| !step.text.contains("Thunder Bluff flight path")),
        "Thunder Bluff's flight path got again"
    );

    // The map follows the list: the first step and the 10 after it.
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"1\"]') !== null")?;
    assert_eq!(page.count(".map svg g.step")?, 11);
    assert!(page.exists(".map g.step.focus[data-step=\"1\"]")?);
    assert!(page.exists(".map g.step[data-step=\"11\"]")?);
    assert!(!page.exists(".map g.step[data-step=\"12\"]")?);
    // Or all of it: one group per step, with lines, worked areas and the zone it's in.
    page.click("button.show-all")?;
    page.wait_for(&format!(
        "() => document.querySelectorAll('.map svg g.step').length === {}",
        tauren.steps.len()
    ))?;
    assert_eq!(page.text("button.show-all")?, "Follow the list");
    assert!(page.count(".map svg .leg")? > 10);
    assert!(page.count(".map svg .area")? > 3);
    // Mulgore is named: by its outline's label, or by its art.
    assert!(
        page.text(".map svg")?.contains("Mulgore")
            || page.exists(".map image.zone-art[data-zone=\"1412\"]")?
    );
    // With zone map art, Mulgore's map lies under the route, credited; only zones with steps
    // get art.
    let art = page.eval("fetch('maps/maps.json').then(response => response.text())")?;
    if art.as_str().is_some_and(|list| list.contains("1412")) {
        page.wait_for(
            "() => document.querySelector('.map image.zone-art[data-zone=\"1412\"]') !== null",
        )?;
        assert!(
            page.text(".map .legend")?
                .contains("Map art © Blizzard Entertainment")
        );
        // Zones with art have no outline (the art shows the zone), and only zones with steps
        // get art (shown all steps, every step is drawn).
        let stray = page.eval(
            "(() => {
                const stepZones = new Set([...document.querySelectorAll('.map g.step')].map(g => g.dataset.zone));
                return [...document.querySelectorAll('.map image.zone-art')]
                    .filter(image => !stepZones.has(image.dataset.zone)
                        || document.querySelector(`.map g.zone[data-zone=\"${image.dataset.zone}\"]`))
                    .map(image => image.dataset.zone);
            })()",
        )?;
        assert_eq!(
            stray,
            serde_json::json!([]),
            "art only for zones with steps, and without an outline"
        );
    }
    // A step clicked in the list is highlighted on the map, and the other way round.
    page.click("li.step[data-step=\"3\"]")?;
    page.wait_for("() => document.querySelector('.map g.step.focus[data-step=\"3\"]') !== null")?;
    assert!(page.exists("li.step.selected[data-step=\"3\"]")?);
    page.click(".map g.step[data-step=\"6\"]")?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"6\"]') !== null")?;
    assert!(page.exists(".map g.step.focus[data-step=\"6\"] text.callout")?);

    // Back to following: scrolling a step to the scroll line selects it, and the map shows it
    // and the next 10.
    page.click("button.show-all")?;
    page.wait_for("() => document.querySelectorAll('.map svg g.step').length === 11")?;
    page.eval(
        "(() => {
            const row = document.querySelector('li.step[data-step=\"15\"]');
            window.scrollBy(0, row.getBoundingClientRect().top - 96 + 2);
        })()",
    )?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"15\"]') !== null")?;
    page.wait_for("() => document.querySelector('.map g.step.focus[data-step=\"15\"]') !== null")?;
    assert!(page.exists(".map g.step[data-step=\"25\"]")?);
    assert!(!page.exists(".map g.step[data-step=\"14\"]")?);
    // Once the view has glided there, the current step is in the middle.
    page.eval("new Promise(resolve => setTimeout(resolve, 800))")?;
    let off_center = page.eval(
        "(() => {
            const [x, y, w, h] = document.querySelector('.map svg').getAttribute('viewBox')
                .split(' ').map(Number);
            const mark = document.querySelector('.map g.step.focus circle.mark');
            const dx = (Number(mark.getAttribute('cx')) - (x + w / 2)) / w;
            const dy = (Number(mark.getAttribute('cy')) - (y + h / 2)) / h;
            return Math.max(Math.abs(dx), Math.abs(dy));
        })()",
    )?;
    assert!(
        off_center.as_f64().is_some_and(|off| off < 0.05),
        "the current step is off the middle by {off_center}"
    );
    // The current step's zone art lies on top of its neighbours'.
    let layering = page.eval(
        "(() => {
            const zone = document.querySelector('.map g.step.focus').dataset.zone;
            const art = [...document.querySelectorAll('.map image.zone-art')].map(i => i.dataset.zone);
            return !art.includes(zone) || art[art.length - 1] === zone;
        })()",
    )?;
    assert_eq!(
        layering,
        serde_json::Value::Bool(true),
        "current zone on top"
    );
    // At the zoom following starts with: 1800 yards across.
    let span = page.eval(
        "Math.min(...document.querySelector('.map svg').getAttribute('viewBox').split(' ').slice(2).map(Number))",
    )?;
    assert!(
        span.as_f64()
            .is_some_and(|span| (1799.0..=1801.0).contains(&span)),
        "view {span}"
    );
    // The current step is above the map, with its callout on the map; ▶ moves on.
    assert!(page.text(".now .now-number")? == "15");
    assert!(page.exists(".map g.step.focus[data-step=\"15\"] text.callout")?);
    page.click(".now .step-next")?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"16\"]') !== null")?;
    assert_eq!(page.text(".now .now-number")?, "16");
    // The arrow keys step too.
    let key = |key: &str| {
        page.eval(&format!(
            "window.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }}))"
        ))
    };
    key("ArrowRight")?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"17\"]') !== null")?;
    key("ArrowLeft")?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"16\"]') !== null")?;
    // Over the list, the wheel goes one step a notch, however far the notch would scroll.
    page.eval("new Promise(resolve => setTimeout(resolve, 900))")?;
    page.eval(
        "document.querySelector('.guide-body > ol').dispatchEvent(
            new WheelEvent('wheel', { deltaY: 250, bubbles: true, cancelable: true }))",
    )?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"17\"]') !== null")?;
    page.eval("new Promise(resolve => setTimeout(resolve, 900))")?;
    assert!(
        page.exists("li.step.selected[data-step=\"17\"]")?,
        "one step, not two"
    );
    // Clicking a step on the map picks it and scrolls its row to the line.
    page.click(".map g.step[data-step=\"18\"]")?;
    page.wait_for("() => document.querySelector('li.step.selected[data-step=\"18\"]') !== null")?;
    page.wait_for(
        "() => Math.abs(document.querySelector('li.step[data-step=\"18\"]').getBoundingClientRect().top - 96) < 4",
    )?;
    assert!(
        page.exists("li.step.selected[data-step=\"18\"]")?,
        "still 18 after scrolling"
    );
    // The last step can reach the scroll line too.
    let last = tauren.steps.len();
    page.click(&format!("li.step[data-step=\"{last}\"]"))?;
    page.wait_for(&format!(
        "() => Math.abs(document.querySelector('li.step[data-step=\"{last}\"]').getBoundingClientRect().top - 96) < 4"
    ))?;
    assert!(page.exists(&format!("li.step.selected[data-step=\"{last}\"]"))?);
    page.eval("window.scrollTo(0, 0)")?;

    // A step's notes (getting there, kills on the way) sit one under the other.
    let overlapping = page.eval(
        "[...document.querySelectorAll('li.step .notes')]
            .filter(notes => notes.children.length > 1)
            .filter(notes => {
                const [first, second] = notes.children;
                return second.getBoundingClientRect().top < first.getBoundingClientRect().bottom - 1;
            })
            .map(notes => notes.closest('li.step').dataset.step)",
    )?;
    assert_eq!(overlapping, serde_json::json!([]), "overlapping notes");

    // The target set by hand stays.
    assert_eq!(page.value("Target level")?, "10");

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
    // The target set by hand stays (a new page's defaults are checked at the end).
    assert_eq!(page.value("Target level")?, "10");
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
    page.wait_for("() => document.querySelector('.form input[type=number]').value === '10'")?;

    // A target set by hand stays, all the way to 60, and setting it moves nothing: the Plan
    // button stays where it was (a warning that appeared there once made you miss it).
    let button = "document.querySelector('.form > button').getBoundingClientRect().top";
    let before = page.eval(button)?;
    page.fill("Target level", "60")?;
    page.wait_for("() => document.querySelector('.form input[type=number]').value === '60'")?;
    assert_eq!(page.eval(button)?, before, "the Plan button moved");
    page.fill("Target level", "10")?;
    page.wait_for("() => document.querySelector('.form input[type=number]').value === '10'")?;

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

    // A new page's suggested target: 20 for a new character, and for the pasted level 5 one
    // too (10 levels on only when that's higher).
    assert_eq!(page.value("Target level")?, "20");
    page.paste_character(&character())?;
    page.wait_for("() => document.querySelector('.character-summary') !== null")?;
    assert_eq!(page.value("Target level")?, "20");
    page.paste_character("")?;
    page.wait_for("() => document.querySelector('.character-summary') === null")?;
    assert_eq!(page.value("Target level")?, "20");

    // Dungeons with a run to plan, lowest first: a box each to run along the way, and "Dungeon
    // now" for a guide of one alone. A level 19 at the Crossroads gets Wailing Caverns' chains,
    // its quests, the run and the hand-ins, and no other quest (quick: no improvement pass).
    let dungeons = page.options("Dungeons along the way")?;
    assert_eq!(
        dungeons.first().map(String::as_str),
        Some("Ragefire Chasm (13–18)"),
        "{dungeons:?}"
    );
    assert!(
        dungeons
            .iter()
            .any(|name| name == "Wailing Caverns (15–24)"),
        "{dungeons:?}"
    );
    // Scarlet Monastery a wing at a time.
    for wing in [
        "Scarlet Monastery - Graveyard (30–38)",
        "Scarlet Monastery - Library (33–41)",
        "Scarlet Monastery - Armory (36–44)",
        "Scarlet Monastery - Cathedral (38–46)",
    ] {
        assert!(
            dungeons.iter().any(|name| name == wing),
            "{wing}: {dungeons:?}"
        );
    }
    page.improve(false)?;
    page.paste_character(&character_at(19, 21300, (-441.0, -2596.0)))?;
    page.wait_for("() => document.querySelector('.character-summary') !== null")?;
    page.select("Dungeon now", "718")?;
    page.wait_for("() => document.querySelector('fieldset.dungeons') === null")?;
    assert!(
        page.eval("document.querySelector('.form input[type=number]').disabled")?
            .as_bool()
            .unwrap_or(false),
        "no target level for a dungeon alone"
    );
    // How dungeons are run, once one is planned: an hour each unless set, and boosted (no
    // kill XP, only quests) when ticked.
    assert_eq!(page.value("Minutes at a dungeon")?, "60");
    page.check("Dungeon runs", "Boosted: no kill XP, only quests")?;
    let caverns = page.plan()?;
    assert!(
        caverns.title.contains("Wailing Caverns"),
        "{}",
        caverns.title
    );
    let run = caverns
        .steps
        .iter()
        .position(|step| step.text.contains("Wailing Caverns all the way"))
        .ok_or_else(|| format!("no run in {:#?}", caverns.steps))?;
    assert!(
        caverns.steps[run]
            .text
            .contains("Get boosted through Wailing Caverns all the way (about 60 minutes)"),
        "{:?}",
        caverns.steps[run]
    );
    page.check("Dungeon runs", "Boosted: no kill XP, only quests")?;
    let at = |name: &str| {
        caverns
            .steps
            .iter()
            .position(|step| step.text.contains(name))
            .ok_or_else(|| format!("{name} missing"))
    };
    assert!(at("Accept Leaders of the Fang")? < run);
    assert!(at("Turn in Leaders of the Fang")? > run);
    // Wailing Caverns' quests, the chains to them and In Nightmares after: nothing else.
    let chains = [
        865, 870, 877, 880, 914, 959, 962, 1486, 1487, 1489, 1490, 1491, 3369, 6981,
    ];
    let others: Vec<&e2e::Step> = caverns
        .steps
        .iter()
        .filter(|step| step.quest.is_some_and(|quest| !chains.contains(&quest)))
        .collect();
    assert!(others.is_empty(), "{others:#?}");
    // Its quests to pick from, each with the chain before it, the XP and, for a dungeon now,
    // how far it is from the character's level; once planned, what each took.
    let quests = "fieldset.dungeon-quests[data-dungeon='718']";
    let list = page.text(quests)?;
    for part in [
        "Leaders of the Fang (22) · after The Forgotten Pools",
        "3 levels above you",
        "Smart Drinks (18) · after Raptor Horns",
        "The Glowing Shard (26) · then In Nightmares · starts inside",
        "XP/h",
        "All of it:",
    ] {
        assert!(list.contains(part), "{part} missing from {list}");
    }
    // Unticked: not planned, nor the chain before it (Raptor Horns), and kept as skipped.
    let smart_drinks =
        format!("document.querySelector(\"{quests} input[data-quest='1491']\").click()");
    page.eval(&smart_drinks)?;
    let without = page.plan()?;
    assert!(
        without
            .steps
            .iter()
            .all(|step| !matches!(step.quest, Some(1491 | 865))),
        "{:#?}",
        without.steps
    );
    assert_eq!(page.skipped()?, vec![1491]);
    page.eval(&smart_drinks)?;
    assert!(page.skipped()?.is_empty());
    page.select("Dungeon now", "")?;
    page.wait_for("() => document.querySelector('fieldset.dungeons') !== null")?;

    // Along the way, from 16 at the Crossroads: Wailing Caverns' quests and the chains to them
    // are taken as the route passes, among other quests, and the run comes at 18.
    page.paste_character(&character_at(16, 14000, (-441.0, -2596.0)))?;
    page.wait_for("() => document.querySelector('.character-summary') !== null")?;
    page.fill("Target level", "19")?;
    page.check("Dungeons along the way", "Wailing Caverns (15–24)")?;
    let along = page.plan()?;
    let run = along
        .steps
        .iter()
        .position(|step| step.text.contains("Wailing Caverns all the way"))
        .ok_or_else(|| format!("no run in {:#?}", along.steps))?;
    let first = along
        .steps
        .iter()
        .position(|step| step.quest.is_some_and(|quest| chains.contains(&quest)))
        .ok_or("no Wailing Caverns quest")?;
    assert!(first < run);
    assert!(
        along.steps[first..run]
            .iter()
            .any(|step| step.quest.is_some_and(|quest| !chains.contains(&quest))),
        "other quests along the way: {:#?}",
        &along.steps[first..run]
    );
    page.check("Dungeons along the way", "Wailing Caverns (15–24)")?;
    page.paste_character("")?;
    page.wait_for("() => document.querySelector('.character-summary') === null")?;

    // A guide of over 250 steps goes to RestedXP in parts, each leading to the next: a copy
    // button and a string per part (quick: no improvement pass).
    page.fill("Target level", "25")?;
    let long = page.plan()?;
    assert!(
        long.steps.len() > export::PART_STEPS,
        "{} steps",
        long.steps.len()
    );
    let buttons = page.eval(
        "[...document.querySelectorAll('.game-parts li button')].map(button => button.textContent)",
    )?;
    let buttons: Vec<&str> = buttons
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|button| button.as_str())
        .collect();
    assert!(buttons.len() >= 2, "{buttons:?}");
    assert!(
        buttons[0].starts_with(&format!("Copy part 1 of {}: levels 1–", buttons.len())),
        "{buttons:?}"
    );
    assert!(
        !page.exists("#game-string")?,
        "no single string for a guide in parts"
    );
    let first = page.eval("document.getElementById('game-string-1').value")?;
    let text = export::decode_game_string(export::GUIDE_PREFIX, first.as_str().unwrap_or_default())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("part 1's string decodes")?;
    assert!(
        text.contains(", part 1/") && text.contains("\n#next Tauren Hunter 1-25 "),
        "{text:.300}"
    );

    // A group: the others are added under Group, of the main's faction. Two of a kind each get
    // a guide string of their own; others one for all (quick: to level 3).
    let group_quests = || -> Result<bool, Error> {
        Ok(page
            .eval("document.querySelector('.form > label.group-quests input').checked")?
            .as_bool()
            .unwrap_or(false))
    };
    assert!(!group_quests()?, "alone: no group quests by default");
    page.fill("Target level", "3")?;
    page.click(".group button.add")?;
    page.wait_for("() => document.querySelector('.companion') !== null")?;
    page.wait_for("() => document.querySelector('.form > label.group-quests input').checked")?;
    let races = page.eval(
        "[...document.querySelector('.companion select').options].map(option => option.value)",
    )?;
    let races: Vec<&str> = races
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|race| race.as_str())
        .collect();
    assert!(
        races.contains(&"Orc") && !races.contains(&"Human"),
        "the main's faction only: {races:?}"
    );
    page.plan()?;
    let copy_buttons = || -> Result<Vec<String>, Error> {
        let buttons = page.eval(
            "[...document.querySelectorAll('.game-parts li button')].map(button => button.textContent)",
        )?;
        Ok(buttons
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|button| button.as_str().map(str::to_owned))
            .collect())
    };
    assert_eq!(
        copy_buttons()?,
        ["Copy Hunter 1's guide", "Copy Hunter 2's guide"],
        "a guide each for two of a kind"
    );
    let second = page.eval("document.getElementById('game-string-2').value")?;
    let text =
        export::decode_game_string(export::GUIDE_PREFIX, second.as_str().unwrap_or_default())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .ok_or("the second character's string decodes")?;
    // Named short for RestedXP's header, the character first.
    assert!(
        text.contains("\n#name Hunter 2 & Hunter 1 1-"),
        "{text:.300}"
    );
    // The other one a Warrior instead: named for its class, in the guide's name too.
    page.eval(
        "(() => {
            const select = document.querySelectorAll('.companion select')[1];
            select.value = 'Warrior';
            select.dispatchEvent(new Event('change', { bubbles: true }));
        })()",
    )?;
    let pair = page.plan()?;
    assert!(
        pair.title.contains("Tauren Hunter and Tauren Warrior 1-3"),
        "{}",
        pair.title
    );
    assert!(pair.summary.contains("Hunter level") && pair.summary.contains("Warrior level"));
    // RestedXP tells a Hunter from a Warrior: one guide for both, each seeing its own steps.
    assert!(copy_buttons()?.is_empty(), "one guide, not one each");
    let shared = page.eval("document.getElementById('game-string').value")?;
    let text =
        export::decode_game_string(export::GUIDE_PREFIX, shared.as_str().unwrap_or_default())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .ok_or("the group's string decodes")?;
    assert!(
        text.contains("<< Horde Hunter/Horde Warrior\n")
            && text.contains("\n#name Hunter & Warrior 1-"),
        "{text:.300}"
    );
    assert!(
        page.text(".game")?
            .contains("One guide for the whole group")
    );
    // Starting apart: an Orc Warrior from the Valley of Trials and the Tauren Hunter from Camp
    // Narache, each alone first, meeting where the planner finds best (tried at levels 1 and 2,
    // below the target, either one the host).
    page.eval(
        "(() => {
            const select = document.querySelectorAll('.companion select')[0];
            select.value = 'Orc';
            select.dispatchEvent(new Event('change', { bubbles: true }));
        })()",
    )?;
    page.wait_for("() => document.querySelector('.group label.apart input') !== null")?;
    page.eval("document.querySelector('.group label.apart input').click()")?;
    let apart = page.plan()?;
    assert!(
        apart.title.contains("Tauren Hunter and Orc Warrior 1-3"),
        "{}",
        apart.title
    );
    assert!(
        apart.summary.contains(" alone ") && apart.summary.contains("then together"),
        "{}",
        apart.summary
    );
    assert_eq!(page.count(".meetings tbody tr")?, 4, "2 levels, 2 hosts");
    assert_eq!(page.count(".meetings tr.chosen")?, 1);
    let sections =
        page.eval("[...document.querySelectorAll('li.section')].map(s => s.textContent)")?;
    let sections: Vec<&str> = sections
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|section| section.as_str())
        .collect();
    assert!(
        sections
            .last()
            .is_some_and(|last| last.starts_with("Together, from"))
            && sections[..sections.len() - 1]
                .iter()
                .all(|section| section.contains(" alone, from ")),
        "{sections:?}"
    );
    // One list, numbered on: the map follows it.
    let numbers =
        page.eval("[...document.querySelectorAll('li.step')].map(s => Number(s.dataset.step))")?;
    let numbers: Vec<u64> = numbers
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_u64)
        .collect();
    assert_eq!(numbers, (1..=numbers.len() as u64).collect::<Vec<_>>());
    let buttons = copy_buttons()?;
    assert!(
        buttons
            .iter()
            .any(|button| button.starts_with("Copy Hunter's"))
            && buttons
                .iter()
                .any(|button| button.starts_with("Copy Warrior's")),
        "{buttons:?}"
    );
    page.eval("document.querySelector('.group label.apart input').click()")?;
    // Group quests turned off stay off, with others or alone.
    page.eval("document.querySelector('.form > label.group-quests input').click()")?;
    page.wait_for("() => !document.querySelector('.form > label.group-quests input').checked")?;
    // Removed again: alone, one string.
    page.click(".companion button.remove")?;
    page.wait_for("() => document.querySelector('.companion') === null")?;
    assert!(!group_quests()?, "the choice is kept");
    page.plan()?;
    assert!(page.exists("#game-string")?, "one guide again");
    Ok(())
}

#[test]
#[ignore = "needs the built site (trunk build --release in crates/web); run with --ignored"]
fn a_failed_load_can_be_retried() -> Result<(), Error> {
    let url = e2e::serve_failing_once(e2e::dist(), Some("dataset.cbor"))?;
    let page = Page::open_loading(&url)?;
    page.wait_for("() => document.querySelector('.status.error .retry') !== null")?;
    assert!(
        page.text(".status")?.contains("HTTP 503"),
        "{}",
        page.text(".status")?
    );
    page.eval("document.querySelector('.status .retry').click()")?;
    page.wait_for(
        "() => document.querySelector('.status')?.textContent.startsWith('Quest data:')",
    )?;
    Ok(())
}

/// A level 5 Tauren Hunter in Bloodhoof who has done the Camp Narache quests, as the addon's
/// string.
fn character() -> String {
    character_at(5, 2800, (-2337.5, -372.25))
}

/// A Tauren Hunter's character string at this level (with the XP it needs for the next) and
/// spot in Kalimdor (world x, y), with Camp Narache's first quests done.
fn character_at(level: i64, xp_max: i64, (x, y): (f64, f64)) -> String {
    use ciborium::Value;

    let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
    let int = |value: i64| Value::Integer(value.into());
    let snapshot = Value::Map(vec![
        (key("race"), key("Tauren")),
        (key("class"), key("HUNTER")),
        (key("level"), int(level)),
        (key("xp"), int(900)),
        (key("xpMax"), int(xp_max)),
        (
            key("position"),
            Value::Map(vec![
                (key("instance"), int(1)),
                (key("x"), Value::Float(x)),
                (key("y"), Value::Float(y)),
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
    exchange::snapshot::to_string(&Value::Map(vec![
        (key("character"), key("Tester")),
        (key("snapshot"), snapshot),
        (key("events"), Value::Array(Vec::new())),
    ]))
}
