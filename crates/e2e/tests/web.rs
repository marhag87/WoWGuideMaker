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

    // The page loads its light dataset (the worker the full one, with the navigation graphs),
    // fetched with its content hash, so caches can't mix versions.
    let fetched = page.eval(
        "performance.getEntriesByType('resource').map(entry => entry.name).filter(name => name.includes('.cbor'))",
    )?;
    let hashed = fetched.as_array().is_some_and(|names| {
        names
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|name| {
                name.rsplit_once("page.cbor?v=").is_some_and(|(_, hash)| {
                    hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit())
                })
            })
    });
    assert!(hashed, "page.cbor?v=<hash>: {fetched}");
    assert!(
        !fetched.to_string().contains("dataset.cbor"),
        "the page leaves the full dataset to the worker: {fetched}"
    );
    let light = page.eval(
        "performance.getEntriesByType('resource').find(entry => entry.name.includes('page.cbor')).decodedBodySize",
    )?;
    assert!(
        light.as_f64().is_some_and(|bytes| bytes < 20_000_000.0),
        "no navigation graphs in the page's dataset: {light} bytes"
    );

    // OpenMap's licence is shipped and linked from the footer.
    let licence = page.eval("fetch('OpenMap-MIT.txt').then(response => response.text())")?;
    assert!(
        licence
            .as_str()
            .is_some_and(|text| text.starts_with("MIT License")),
        "{licence}"
    );
    assert!(page.text("footer")?.contains("OpenMap"));
    // The addon's icon, the game's spyglass, is the page's too (the player: "Can we make the
    // addon icon also be the website favicon?"), and credited.
    let icon = page.eval(
        "new Promise(done => { const image = new Image(); \
         image.onload = () => done(image.naturalWidth); image.onerror = () => done(0); \
         image.src = document.querySelector('link[rel=icon]').href; })",
    )?;
    assert_eq!(
        icon.as_u64(),
        Some(64),
        "the page's icon (wgm web-data --client makes it)"
    );
    assert!(
        page.text("footer")?
            .contains("Icon and map art © Blizzard Entertainment")
    );

    // The settings as redesigned: a card for the main, no professions and no improvement toggle
    // (the player: "it should always be on").
    assert_eq!(page.count(".card")?, 1);
    assert_eq!(page.text(".card.main .badge")?, "Main");
    assert_eq!(page.text(".card.main .new")?, "New character");
    let settings = page.text(".form")?;
    assert!(
        !settings.contains("Professions") && !settings.contains("Improve"),
        "{settings}"
    );
    assert_eq!(page.text("button.plan")?, "Plan");
    // The page's tabs: Plan, then the Guide and Steps & map once something is planned.
    assert_eq!(page.current_tab()?, "Plan");
    assert_eq!(
        page.count(".tabs button:disabled")?,
        2,
        "nothing to show before a plan"
    );

    // A new character plans 1-20 by default. The rest plans 1-10 to stay quick: a target set
    // by hand stays, also for a pasted character (the defaults are checked at the end).
    assert_eq!(page.value("To level")?, "20");
    page.fill("To level", "10")?;
    page.wait_for("() => document.querySelector('label.to-level input').value === '10'")?;

    // A plan with the improvement pass runs in the worker: the page keeps responding while it
    // plans.
    let busy = page.eval(
        "(async () => {
            document.querySelector('button.plan').click();
            await new Promise(resolve => setTimeout(resolve, 100));
            const planning = document.querySelector('button.plan').textContent === 'Planning…';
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
                if (document.querySelector('button.plan').textContent !== 'Planning…') {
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
    page.wait_for("() => Number(document.querySelector('main').dataset.plan) > 0")?;
    page.wait_for("() => document.querySelector('button.plan').textContent !== 'Planning…'")?;
    assert!(
        !page.exists(".progress")?,
        "progress goes once the guide is planned"
    );
    // Planned, the page shows the guide (the player: "a tab thing for the steps/map view").
    assert_eq!(page.current_tab()?, "Guide");
    assert_eq!(page.count(".tabs button:disabled")?, 0);
    // Steps & map is built a moment after the guide shows, hidden, and the continent maps are
    // fetched ahead, so even opening it the first time is instant (the player: "Preload the
    // map. It takes a little while for it to load when you swap to the map tab, it should be
    // instant").
    assert_eq!(page.current_tab()?, "Guide");
    page.wait_for("() => document.querySelector('.steps-view.away') !== null")?;
    let preloaded = page.eval(
        "(async () => {
            const response = await fetch('maps/continents.json');
            const files = response.ok ? (await response.json()).map(art => art.file) : [];
            for (let i = 0; i < 500; i++) {
                const loaded = performance.getEntriesByType('resource')
                    .filter(entry => entry.responseEnd > 0)
                    .map(entry => entry.name);
                const missing = files.filter(file => !loaded.some(name => name.includes(file)));
                if (missing.length === 0) return [];
                await new Promise(resolve => setTimeout(resolve, 20));
            }
            return files;
        })()",
    )?;
    assert_eq!(
        preloaded,
        serde_json::json!([]),
        "continent maps not fetched ahead"
    );

    // The rest plans without the improvement pass, to stay quick: `?quick` in the address, for
    // the tests alone. A Tauren Hunter from Camp Narache.
    page.navigate(&format!("{url}?quick"))?;
    page.fill("To level", "10")?;
    page.select("Race", "Tauren")?;
    page.select("Class", "Hunter")?;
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

    // The Guide tab: the plan's figures, and its guide string, a copy icon that ticks once
    // copied.
    assert_eq!(tauren.opened, "Guide", "a plan opens the Guide");
    // The header stays put from tab to tab (the player: "The header changes position between
    // the tab. Make it static").
    let header = || {
        page.eval(
            "[...document.querySelectorAll('main > header h1, .tabs, .about')].map(element => {
                const box = element.getBoundingClientRect();
                return [box.left, box.top, box.right];
            })",
        )
    };
    let on_plan = header()?;
    page.tab("Guide")?;
    assert_eq!(header()?, on_plan, "the header moved on the Guide tab");
    assert_eq!(page.text(".tile.levels .tile-value")?, "1 → 10");
    assert_eq!(
        page.text(".tile.steps .tile-value")?,
        tauren.steps.len().to_string()
    );
    assert!(page.text(".tile.predicted .tile-value")?.contains(':'));
    let quests = page.text(".tile.quests .tile-value")?;
    assert!(
        quests.parse::<u32>().is_ok_and(|quests| quests > 10),
        "{quests}"
    );
    assert_eq!(page.text(".guide-card tbody th.who")?, "Tauren Hunter");
    assert!(!page.exists(".guide-card button.copy.copied")?);
    let strings = page.guide_strings()?;
    assert_eq!(strings.len(), 1, "{strings:?}");
    assert_eq!(strings[0].0, "Copy the guide");
    page.wait_for("() => document.querySelector('.guide-card button.copy.copied') !== null")?;
    assert!(!page.exists(".where-to-meet")?, "alone: nowhere to meet");
    // Opened once (reading the steps), Steps & map stays in the page, hidden on other tabs.
    assert!(page.exists(".steps-view.away")?);
    page.tab("Steps & map")?;
    assert_eq!(header()?, on_plan, "the header moved on Steps & map");
    // The view takes the keyboard when it opens, so the tab's button doesn't light up when the
    // keys step (the player: "Using arrow keys / home / end directly after pressing the Steps &
    // map button gives it a border").
    let keys_to_view = || -> Result<bool, Error> {
        Ok(page
            .eval("document.activeElement?.classList.contains('steps-view') ?? false")?
            .as_bool()
            == Some(true))
    };
    assert!(keys_to_view()?, "the view has the keyboard");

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
    // A way is a line per stretch of one kind, not one per leg (the player: "Pressing 'Show all
    // steps' on a large guide slowdowns the browser to near unusability").
    assert_eq!(page.count(".map svg line.leg")?, 0);
    assert!(page.count(".map svg polyline.leg")? > 10);
    assert!(page.count(".map svg .area")? > 3);
    // Tags (the player: "Tags on the steps & map for dungeon and class quests"): the Hunter's
    // own quests, its class letter first, say so, with a ring in its colour round their marks;
    // the legend shows the ring, and no diamond without a dungeon.
    let hunters = tauren
        .steps
        .iter()
        .filter(|step| step.tags == ["Hunter"])
        .count();
    assert!(hunters > 0, "no Hunter quest tagged: {:#?}", tauren.steps);
    assert!(
        tauren
            .steps
            .iter()
            .all(|step| step.tags.is_empty() || step.tags == ["Hunter"]),
        "{:#?}",
        tauren.steps
    );
    assert_eq!(page.count(".map svg circle.class-ring")?, hunters);
    let legend = page.text(".map .legend")?;
    assert!(
        legend.contains("class quest") && !legend.contains("dungeon quest"),
        "{legend}"
    );
    // Mulgore is named: by its outline's label, or by its art (its own, or Kalimdor's map).
    assert!(
        page.text(".map svg")?.contains("Mulgore")
            || page.exists(".map image.zone-art[data-zone=\"1412\"]")?
            || page.exists(".map image.continent-art[data-map=\"1\"]")?
    );
    // With a map of Kalimdor merged by hand, it lies under the route, credited, instead of
    // the zones' art and outlines.
    let continents = page.eval(
        "fetch('maps/continents.json').then(response => response.ok ? response.text() : '[]')",
    )?;
    // With zone map art, Mulgore's map lies under the route, credited; only zones with steps
    // get art.
    let art = page.eval("fetch('maps/maps.json').then(response => response.text())")?;
    if continents
        .as_str()
        .is_some_and(|list| list.contains("\"map\":1,"))
    {
        page.wait_for(
            "() => document.querySelector('.map image.continent-art[data-map=\"1\"]') !== null",
        )?;
        assert!(
            page.text(".map .legend")?
                .contains("Map art © Blizzard Entertainment")
        );
        assert_eq!(page.count(".map image.zone-art")?, 0, "no zone art over it");
        assert_eq!(page.count(".map g.zone")?, 0, "no zone outlines over it");
    } else if art.as_str().is_some_and(|list| list.contains("1412")) {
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

    // Back to following. Steps & map takes the window and the page never scrolls: a step picked
    // goes to a line a quarter down the list, and the map shows it and the next 10.
    page.click("button.show-all")?;
    page.wait_for("() => document.querySelectorAll('.map svg g.step').length === 11")?;
    assert_eq!(
        page.eval("document.documentElement.scrollHeight <= window.innerHeight")?,
        serde_json::Value::Bool(true),
        "the page scrolls"
    );
    let selected = |number: usize| {
        page.wait_for(&format!(
            "() => document.querySelector('li.step.selected[data-step=\"{number}\"]') !== null"
        ))
    };
    let on_line = |number: usize| {
        page.wait_for(&format!(
            "() => {{
                const list = document.querySelector('.steps-list');
                const row = list.querySelector('li.step[data-step=\"{number}\"]');
                const top = row.getBoundingClientRect().top - list.getBoundingClientRect().top;
                return Math.abs(top - list.clientHeight / 4) < 4;
            }}"
        ))
    };
    page.click("li.step[data-step=\"15\"]")?;
    selected(15)?;
    on_line(15)?;
    page.wait_for("() => document.querySelector('.map g.step.focus[data-step=\"15\"]') !== null")?;
    assert!(page.exists(".map g.step[data-step=\"25\"]")?);
    assert!(!page.exists(".map g.step[data-step=\"14\"]")?);
    assert_eq!(
        page.text(".step-count")?,
        format!("15 of {}", tauren.steps.len())
    );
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
    // At the zoom following starts with: about a zone, 5500 yards across the map, whatever its
    // shape (the player: "The default zoom level regressed", when the map became much wider
    // than tall and a square view showed far more across).
    const ACROSS: &str = "(() => {
        const svg = document.querySelector('.map svg');
        const [, , width, height] = svg.getAttribute('viewBox').split(' ').map(Number);
        const box = svg.getBoundingClientRect();
        return Math.max(width, height * box.width / box.height);
    })()";
    let span = || -> Result<f64, Error> { Ok(page.eval(ACROSS)?.as_f64().unwrap_or(0.0)) };
    let start_span = span()?;
    assert!((5499.0..=5501.0).contains(&start_span), "view {start_span}");
    // The current step is above the map, with its callout on the map; ▶ moves on.
    assert!(page.text(".now .now-number")? == "15");
    assert!(page.exists(".map g.step.focus[data-step=\"15\"] text.callout")?);
    page.click(".now .step-next")?;
    selected(16)?;
    assert_eq!(page.text(".now .now-number")?, "16");
    // A key after a button had the keyboard (▶ clicked) takes it back to the view.
    page.eval("document.querySelector('.now .step-next').focus()")?;
    // The keys step too: the arrows one, Page Down and Page Up ten, Home and End to the ends.
    let key = |key: &str| {
        page.eval(&format!(
            "window.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }}))"
        ))
    };
    key("ArrowRight")?;
    selected(17)?;
    assert!(keys_to_view()?, "the button kept the keyboard");
    key("ArrowLeft")?;
    selected(16)?;
    key("PageDown")?;
    selected(26)?;
    on_line(26)?;
    key("PageUp")?;
    selected(16)?;
    // The wheel steps, one step a notch however far the notch would scroll, over the list and
    // the map alike (the player: "make scroll always step").
    let wheel = |selector: &str, delta: i32, ctrl: bool| {
        page.eval(&format!(
            "document.querySelector({selector:?}).dispatchEvent(new WheelEvent('wheel',
                {{ deltaY: {delta}, ctrlKey: {ctrl}, bubbles: true, cancelable: true }}))"
        ))
    };
    let pause = || page.eval("new Promise(resolve => setTimeout(resolve, 400))");
    pause()?;
    wheel(".steps-list", 250, false)?;
    selected(17)?;
    pause()?;
    assert!(
        page.exists("li.step.selected[data-step=\"17\"]")?,
        "one step, not two"
    );
    wheel(".map svg", 100, false)?;
    selected(18)?;
    pause()?;
    wheel(".map svg", -100, false)?;
    selected(17)?;
    on_line(17)?;
    // Ctrl + wheel zooms the map instead, and the step stays.
    pause()?;
    let before_zoom = span()?;
    wheel(".map svg", -100, true)?;
    page.wait_for(&format!("() => {ACROSS} < {before_zoom} - 1"))?;
    pause()?;
    assert!(
        page.exists("li.step.selected[data-step=\"17\"]")?,
        "Ctrl + wheel stepped"
    );
    // Clicking a step on the map picks it and puts its row on the line.
    page.click(".map g.step[data-step=\"20\"]")?;
    selected(20)?;
    on_line(20)?;
    // Markers keep their size on screen whatever the zoom (CSS, by the map's `--unit`): the
    // current one 16 px across, the others 9.
    let marker = |selector: &str| -> Result<f64, Error> {
        Ok(page
            .eval(&format!(
                "document.querySelector({selector:?}).getBoundingClientRect().width"
            ))?
            .as_f64()
            .unwrap_or(0.0))
    };
    let current = marker(".map g.step.focus circle.mark")?;
    assert!(
        (14.0..=18.0).contains(&current),
        "current marker {current} px"
    );
    let other = marker(".map g.step:not(.focus) circle.mark")?;
    assert!((7.5..=10.5).contains(&other), "marker {other} px");
    // The last step can reach the line too.
    let last = tauren.steps.len();
    key("End")?;
    selected(last)?;
    on_line(last)?;
    // The bar beside the list: its handle at the bottom on the last step; dragged to the top,
    // the first; clicked half way, a step in the middle (the player: "add a scrollbar in the
    // steps window so you can drag quickly and see where you are").
    let handle_low = page.eval(
        "(() => {
            const bar = document.querySelector('.step-bar').getBoundingClientRect();
            const thumb = document.querySelector('.step-thumb').getBoundingClientRect();
            return bar.bottom - thumb.bottom;
        })()",
    )?;
    assert!(
        handle_low.as_f64().is_some_and(|gap| gap.abs() < 2.0),
        "the handle isn't at the bottom: {handle_low}"
    );
    let drag = |to: f64| {
        page.eval(&format!(
            "(async () => {{
                const bar = document.querySelector('.step-bar');
                const box = bar.getBoundingClientRect();
                const at = (part) => ({{ clientX: box.left + 5, clientY: box.top + box.height * part,
                    button: 0, pointerId: 1, bubbles: true, cancelable: true }});
                bar.dispatchEvent(new PointerEvent('pointerdown', at(0.9)));
                bar.dispatchEvent(new PointerEvent('pointermove', at({to})));
                await new Promise(resolve => setTimeout(resolve, 100));
                const label = document.querySelector('.step-bar.dragging .step-thumb-label')?.textContent;
                bar.dispatchEvent(new PointerEvent('pointerup', at({to})));
                return label;
            }})()"
        ))
    };
    let label = drag(0.0)?;
    selected(1)?;
    assert!(
        label
            .as_str()
            .is_some_and(|label| label.starts_with("Level ")),
        "{label}"
    );
    assert!(!page.exists(".step-bar.dragging")?, "let go");
    drag(0.5)?;
    let middle = page
        .eval("Number(document.querySelector('li.step.selected').dataset.step)")?
        .as_u64()
        .unwrap_or(0);
    assert!(
        (last as u64 / 4..=last as u64 * 3 / 4).contains(&middle),
        "step {middle} of {last}"
    );
    // Each quest step links to the quest on Wowhead, next to Skip.
    let link = page.eval(
        "document.querySelector('li.step .step-actions a.wowhead')?.getAttribute('href') ?? ''",
    )?;
    assert!(
        link.as_str()
            .is_some_and(|link| link.starts_with("https://www.wowhead.com/forever/quest=")),
        "{link}"
    );
    // The search box finds a quest in the steps by name (in any case) or id, with each of its
    // steps, and goes to them (the player: "Add a search field in the steps & map view, so we
    // can find quests fast").
    let turn_in = tauren
        .steps
        .iter()
        .rposition(|step| step.text.starts_with("Turn in "))
        .ok_or("no turn-in")?;
    let name = tauren.steps[turn_in].text["Turn in ".len()..].to_owned();
    let found = page.search_steps(&name.to_uppercase())?;
    let steps_of = |quest: &serde_json::Value| -> Vec<(usize, String)> {
        quest["steps"]
            .as_array()
            .map(|steps| {
                steps
                    .iter()
                    .map(|step| {
                        (
                            step[0].as_u64().unwrap_or(0) as usize,
                            step[1].as_str().unwrap_or("").to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // Two quests may share a name (The Ravaged Caravan, twice in Mulgore): the one handed in
    // at that step.
    let quest = found
        .iter()
        .filter(|found| found["name"] == name.as_str())
        .find(|found| steps_of(found).contains(&(turn_in + 1, "Turn in".to_owned())))
        .ok_or(format!(
            "{name} handed in at {} not found: {found:?}",
            turn_in + 1
        ))?;
    let id = quest["quest"].as_u64().unwrap_or(0);
    let steps = steps_of(quest);
    assert_eq!(
        steps.first().map(|(_, verb)| verb.as_str()),
        Some("Accept"),
        "{steps:?}"
    );
    // A quest picked goes to its first step, and the keys are the list's again.
    page.click(&format!(".step-matches li.match[data-quest=\"{id}\"]"))?;
    selected(steps[0].0)?;
    page.wait_for("() => document.querySelector('.step-matches') === null")?;
    assert!(keys_to_view()?, "the search box kept the keyboard");
    // A step's button goes to that step; by its id, Enter goes to the quest's first step.
    let by_id = page.search_steps(&id.to_string())?;
    assert_eq!(by_id.len(), 1, "{by_id:?}");
    assert_eq!(by_id[0]["quest"], id);
    page.click(&format!(
        ".step-matches button.match-step[data-step=\"{}\"]",
        turn_in + 1
    ))?;
    selected(turn_in + 1)?;
    on_line(turn_in + 1)?;
    page.search_steps(&id.to_string())?;
    page.steps_search_key("Enter")?;
    selected(steps[0].0)?;
    // Nothing found says so; Escape clears the box.
    assert!(page.search_steps("zzqx")?.is_empty());
    assert!(page.exists(".step-matches li.none")?);
    page.steps_search_key("Escape")?;
    page.wait_for(
        "() => document.querySelector('.step-matches') === null
            && document.querySelector('.steps-search input').value === ''",
    )?;
    page.steps_search_key("Escape")?;
    key("End")?;
    selected(last)?;
    // On another tab the view stays in the page, hidden, so coming back is instant (the player:
    // "There is a notable delay when you swap to Steps & map"); its keys are off meanwhile.
    page.tab("Guide")?;
    assert!(page.exists(".steps-view.away")?, "kept, hidden");
    assert_eq!(
        page.eval("getComputedStyle(document.querySelector('.steps-view')).visibility")?,
        serde_json::json!("hidden")
    );
    key("Home")?;
    pause()?;
    assert!(
        page.exists(&format!("li.step.selected[data-step=\"{last}\"]"))?,
        "a key stepped the hidden view"
    );
    // Opened again on a step far down, the list starts there rather than racing down to it
    // (the player: "Make it start there without scrolling"): on the line at the first frame.
    let off = page.eval(&format!(
        "(async () => {{
            [...document.querySelectorAll('.tabs button')]
                .find(button => button.textContent === 'Steps & map').click();
            await new Promise(resolve => requestAnimationFrame(() => resolve()));
            const list = document.querySelector('.steps-list');
            const row = list.querySelector('li.step[data-step=\"{last}\"]');
            const top = row.getBoundingClientRect().top - list.getBoundingClientRect().top;
            return Math.abs(top - list.clientHeight / 4);
        }})()"
    ))?;
    assert!(
        off.as_f64().is_some_and(|off| off < 4.0),
        "opened {off} px off the line"
    );
    selected(last)?;
    key("Home")?;
    selected(1)?;
    // Zooming while following sets the zoom it keeps, after showing the whole route too (the
    // player: "The zoom level resets when you change continent, make it stay"); the browser
    // keeps it for the next plan.
    page.eval("new Promise(resolve => setTimeout(resolve, 800))")?;
    let before_zoom = span()?;
    page.click(".map button.zoom[title^='Zoom out']")?;
    let zoomed = span()?;
    assert!(
        (zoomed - before_zoom * 1.5).abs() < 1.0,
        "zoomed out from {before_zoom} to {zoomed}"
    );
    page.click("button.show-all")?;
    page.wait_for("() => document.querySelector('.guide-body.following') === null")?;
    page.click("button.show-all")?;
    page.wait_for("() => document.querySelector('.guide-body.following') !== null")?;
    page.eval("new Promise(resolve => setTimeout(resolve, 800))")?;
    let kept = span()?;
    assert!((kept - zoomed).abs() < 1.0, "following again at {kept}");
    let stored = page.eval("localStorage.getItem('wowguidemaker.map-across')")?;
    assert!(
        stored
            .as_str()
            .and_then(|stored| stored.parse::<f64>().ok())
            .is_some_and(|across| (across - zoomed).abs() < 1.0),
        "kept in the browser, in yards across: {stored}"
    );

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
    page.tab("Plan")?;
    assert_eq!(page.value("To level")?, "10");

    // Quests up to 2 levels above, put off strongly.
    page.select("Highest quest level", "2")?;
    page.press(".prefer", "Strong")?;
    page.wait_for(
        "() => document.querySelector('.prefer button[aria-pressed=\"true\"]').textContent === 'Strong'",
    )?;
    let at_level = page.plan()?;
    assert!(
        at_level.summary.contains("to level 10"),
        "{}",
        at_level.summary
    );
    page.select("Highest quest level", "0")?;
    page.press(".prefer", "Mild")?;

    // Downloads, on the Guide tab: the RestedXP addon zip and the Markdown guide.
    page.tab("Guide")?;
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
    let strings = page.guide_strings()?;
    let game = strings
        .first()
        .map(|(_, game)| game.as_str())
        .unwrap_or_default();
    let text = export::decode_game_string(export::GUIDE_PREFIX, game)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the guide string decodes")?;
    assert!(text.contains("#name Tauren Hunter 1-10 "), "{text:.120}");
    // Stamped with the page's version, which the page shows.
    let build = page.text(".version")?;
    assert!(!build.is_empty() && build != "unknown", "{build}");
    assert!(
        text.contains(&format!(
            "#name Tauren Hunter 1-10 {build}\n#displayname 1-10 {build}\n#version 1\n-- \
             WoWGuideMaker web app {build}\n"
        )),
        "{text:.200}"
    );

    // A character pasted from the addon into the main's card: plan from where it is. Its full
    // name shows (Forever's characters have surnames), and its race and class are its own.
    page.tab("Plan")?;
    page.paste(0, "not a character")?;
    assert!(
        page.text(".card.main .error")?
            .contains("not a character string"),
        "{}",
        page.text(".card.main")?
    );
    page.paste(0, &character())?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    assert_eq!(page.text(".card.main .name")?, "Tester Greenfall");
    assert_eq!(page.text(".card.main .level")?, "level 5");
    assert!(page.exists(".card.main select:disabled")?);
    assert!(
        !page.exists(".card.main .no-flights")?,
        "a level 5 may know no flight paths"
    );
    // The target is the one the page suggests for the pasted character, 20 for a level 5,
    // whatever was set by hand for the characters before (the player: "The target level should
    // update if you copy over a character"); set by hand again, it stays (a new page's
    // defaults are checked at the end).
    assert_eq!(page.value("To level")?, "20");
    page.fill("To level", "10")?;
    assert_eq!(page.value("To level")?, "10");
    let replanned = page.plan()?;
    assert_eq!(replanned.title, "Tauren Hunter 1-10 (from level 5)");
    assert!(
        replanned
            .steps
            .iter()
            .all(|step| !step.text.contains("The Hunt Begins")),
        "done quests aren't planned again"
    );
    let strings = page.guide_strings()?;
    let game = strings
        .first()
        .map(|(_, game)| game.as_str())
        .unwrap_or_default();
    let text = export::decode_game_string(export::GUIDE_PREFIX, game)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the re-planned guide string decodes")?;
    assert!(text.contains("#name Tauren Hunter 1-10 (from level 5) "));
    // A tester's report: the page's version, its settings, the character as pasted (with the
    // addon's log) and the plan (the player: "make sure they can give me the relevant data
    // when there is a problem").
    let (copied, label) = page.report()?;
    assert_eq!(label, "Report copied");
    let report = exchange::report::from_string(&copied)?;
    assert_eq!(report.build, build);
    assert_eq!(report.release, None, "trunk serve isn't a release");
    assert_eq!(report.characters, vec![character()]);
    assert!(
        report
            .plan
            .as_deref()
            .is_some_and(|plan| plan.starts_with("Predicted")),
        "{:?}",
        report.plan
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(
        matches!(report.settings, ciborium::Value::Map(_)),
        "{:?}",
        report.settings
    );
    assert!(
        !page.exists(".older-addon")?,
        "outside a release no addon is older"
    );

    // Share (the player: "If two people want to run together it would be nice if they could
    // see the map etc."): a link that carries what the guide was planned from and its route.
    // Another browser replays the route, nothing planned: the same guide, with its characters
    // and settings on the Plan tab, opened on Steps & map. For a message too short for the
    // link, a text file holds it.
    page.tab("Guide")?;
    let (link, label) = page.share_link()?;
    assert_eq!(label, "Link copied");
    assert!(
        link.starts_with(&format!("{url}?quick#share=")),
        "{link:.80}"
    );
    assert_eq!(
        page.text(".share .link-length")?,
        format!("{} characters", grouped(link.len()))
    );
    let (file, text) = page.share_file()?;
    assert_eq!(file, "Tauren Hunter 1-10 (from level 5).txt");
    assert!(text.contains(&link), "{text}");
    let friend = Page::open(&link)?;
    friend.wait_for_plan_after(0)?;
    assert_eq!(friend.current_tab()?, "Steps & map");
    assert_eq!(
        friend.eval("location.hash")?,
        "",
        "the link is handled once"
    );
    let summary = |page: &Page| page.eval("document.querySelector('.guide-tab').dataset.summary");
    assert_eq!(summary(&friend)?, summary(&page)?);
    assert!(
        !friend.exists(".guide-tab .warning")?,
        "the same version: no note"
    );
    friend.tab("Plan")?;
    assert_eq!(friend.text(".card.main .name")?, "Tester Greenfall");
    assert_eq!(friend.text(".card.main .level")?, "level 5");
    assert_eq!(friend.value("To level")?, "10");
    // The text file, through Open shared: pasted in its box, or picked.
    for as_file in [false, true] {
        let before = friend.plan_number()?;
        friend.open_shared(&text, as_file)?;
        friend.wait_for_plan_after(before)?;
        assert!(!friend.exists(".open-box")?);
        assert_eq!(summary(&friend)?, summary(&page)?);
    }
    // A few words aren't a guide; a damaged link says so, with nothing to plan from.
    friend.open_shared("hello there", false)?;
    friend.wait_for("() => document.querySelector('.open-box .error') !== null")?;
    assert!(
        friend
            .text(".open-box .error")?
            .contains("no shared guide's link in it"),
        "{}",
        friend.text(".open-box .error")?
    );
    friend.eval(
        "[...document.querySelectorAll('.open-box button')].find(b => b.textContent === 'Cancel').click()",
    )?;
    friend.eval("location.hash = 'share=AAAAAAAAAAAA'")?;
    friend.wait_for("() => document.querySelector('.notice.share-problem') !== null")?;
    assert!(
        friend.text(".share-problem")?.contains("damaged"),
        "{}",
        friend.text(".share-problem")?
    );
    assert!(!friend.exists(".share-problem .plan-again")?);
    friend.click(".share-problem button.dismiss")?;
    friend.wait_for("() => document.querySelector('.notice') === null")?;
    // A guide other than the one shown is asked about first, as it takes the place of the
    // characters, settings and guide there. One whose route doesn't run with this page's data
    // (a quest taken out, say) says which step, and plans it here from the same settings.
    let code = link.split("#share=").nth(1).ok_or("a share code")?;
    let broken = broken_route(code)?;
    let open_broken = || friend.eval(&format!("location.hash = 'share={broken}'"));
    open_broken()?;
    friend.wait_for("() => document.querySelector('.notice.shared-ask') !== null")?;
    let asked = friend.text(".shared-ask")?;
    assert!(
        asked.contains("Tester Greenfall (Tauren Hunter, level 5), to level 10"),
        "{asked}"
    );
    friend.click(".shared-ask button.keep-mine")?;
    friend.wait_for("() => document.querySelector('.notice') === null && location.hash === ''")?;
    open_broken()?;
    friend.wait_for("() => document.querySelector('.notice.shared-ask') !== null")?;
    friend.click(".shared-ask button.open-now")?;
    friend.wait_for("() => document.querySelector('.notice.share-problem') !== null")?;
    let problem = friend.text(".share-problem")?;
    assert!(problem.contains("step 1 doesn't run here"), "{problem}");
    let before = friend.plan_number()?;
    friend.click(".share-problem button.plan-again")?;
    friend.wait_for_plan_after(before)?;
    assert!(!friend.exists(".notice")?);
    assert_eq!(friend.current_tab()?, "Guide");
    drop(friend);

    page.tab("Plan")?;
    page.paste(0, "")?;
    page.wait_for("() => document.querySelector('.card.main .name') === null")?;
    assert_eq!(page.value("To level")?, "10");

    // A target set by hand stays, all the way to 60, and setting it moves nothing: the Plan
    // button stays where it was (a warning that appeared there once made you miss it).
    let button = "document.querySelector('button.plan').getBoundingClientRect().top";
    let before = page.eval(button)?;
    page.fill("To level", "60")?;
    page.wait_for("() => document.querySelector('label.to-level input').value === '60'")?;
    assert_eq!(page.eval(button)?, before, "the Plan button moved");
    page.fill("To level", "10")?;
    page.wait_for("() => document.querySelector('label.to-level input').value === '10'")?;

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

    // Skipping a quest from the steps puts it on the skipped list without planning (the player:
    // "When you press skip on the map view, there is no indication that a plan is running"):
    // the Plan tab counts it, the button says so, and Plan plans without it. The browser
    // remembers it.
    assert!(page.skipped()?.is_empty());
    let quest = human
        .steps
        .iter()
        .skip(10)
        .find_map(|step| step.quest)
        .ok_or("a step with a quest")?;
    let plan_number = || page.eval("Number(document.querySelector('main').dataset.plan)");
    let before = plan_number()?;
    page.skip(quest)?;
    assert_eq!(page.skipped()?, vec![quest]);
    assert_eq!(page.text(".tabs .waiting")?, "1", "the Plan tab counts it");
    assert_eq!(
        page.text(&format!("button.skip[data-quest=\"{quest}\"]"))?,
        "Skipped"
    );
    assert_eq!(plan_number()?, before, "a skip doesn't plan");
    let without = page.plan()?;
    assert!(
        without.steps.iter().all(|step| step.quest != Some(quest)),
        "skipped quest {quest} is still planned"
    );
    // The guide string says which quests it was planned without, for the addon to hand back
    // with the character (the player: "Save skipped quests in exports so we don't have to
    // reenter them if we reset the web").
    page.tab("Guide")?;
    let strings = page.guide_strings()?;
    let text = strings
        .first()
        .and_then(|(_, game)| export::decode_game_string(export::GUIDE_PREFIX, game))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the guide string decodes")?;
    assert!(
        text.contains(&format!("\n-- WoWGuideMaker skipped: {quest}\n")),
        "{text:.300}"
    );
    assert!(
        !page.exists(".tabs .waiting")?,
        "nothing waits once planned"
    );
    assert_eq!(page.skipped()?, vec![quest]);
    page.tab("Steps & map")?;
    page.reload()?;
    assert_eq!(page.skipped()?, vec![quest], "kept across visits");
    page.unskip(quest)?;
    assert!(page.skipped()?.is_empty());
    page.reload()?;
    assert!(page.skipped()?.is_empty(), "unskipping is kept too");

    // The page keeps the rest across visits too (the player: "Keep both the pasted characters,
    // planned guide and steps & map in browser storage"): the settings, the guide and the tab
    // it was on, planned with this version so not marked.
    assert_eq!(page.value("To level")?, "10");
    assert_eq!(page.current_tab()?, "Steps & map");
    assert_eq!(
        page.text(".guide-tab .result-head h2")?,
        "Human Warrior 1-10"
    );
    assert!(page.exists(".steps-view li.step")?);
    assert!(!page.exists(".old-guide")?, "marked old");
    // One planned with another version is marked, still shown, and Plan again plans it anew
    // (the player: "Make it clear that data is old if there is a new version loaded").
    page.age_kept_guide(false)?;
    page.reload()?;
    assert_eq!(
        page.text(".old-guide strong")?,
        "Planned with an older version"
    );
    assert_eq!(page.current_tab()?, "Steps & map");
    assert!(page.exists(".steps-view li.step")?);
    let before = page.eval("Number(document.querySelector('main').dataset.plan)")?;
    page.click(".old-guide button.plan-again")?;
    page.wait_for(&format!(
        "() => Number(document.querySelector('main').dataset.plan) > {before} \
            && document.querySelector('.old-guide') === null"
    ))?;
    assert_eq!(page.current_tab()?, "Guide", "Plan again opens the Guide");
    page.skip(quest)?;
    page.plan()?;
    page.tab("Steps & map")?;

    // Quests are skipped from the Plan tab too, found by name or id, without planning (the
    // player: "It takes a long time to replan sometimes. Lets add it in the Plan tab"): the
    // guide's own first and tagged, each with its Wowhead link; the Plan bar says the guide
    // doesn't skip it yet.
    page.tab("Plan")?;
    let plan_number = || page.eval("Number(document.querySelector('main').dataset.plan)");
    let before = plan_number()?;
    let planned = page
        .eval("Number(document.querySelector('.steps-view button.skip')?.dataset.quest ?? 0)")?
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .filter(|id| *id != 0)
        .ok_or("a quest in the guide")?;
    let found = page.search_skip(&planned.to_string())?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["quest"], planned);
    assert_eq!(found[0]["guide"], true);
    assert_eq!(
        found[0]["wowhead"],
        format!("https://www.wowhead.com/forever/quest={planned}")
    );
    page.search_key("Enter")?;
    page.wait_for(&format!(
        "() => document.querySelector('.skipped .pills li[data-quest=\"{planned}\"]') !== null"
    ))?;
    assert!(page.exists(".skipped .pills a.wowhead")?);
    assert_eq!(
        page.text(".plan-note")?,
        "1 skipped since the guide was planned"
    );
    assert_eq!(
        plan_number()?,
        before,
        "skipping on the Plan tab doesn't plan"
    );
    let found = page.search_skip("the")?;
    assert_eq!(found.len(), 8, "at most eight");
    let more = page.eval("document.querySelector('.skip-matches li.more')?.textContent ?? ''")?;
    assert!(
        more.as_str().is_some_and(|more| more.starts_with("and ")),
        "{more}"
    );
    assert_eq!(found[0]["guide"], true, "{found:?}");
    assert!(
        found.iter().all(|row| row["name"]
            .as_str()
            .is_some_and(|name| name.to_lowercase().contains("the"))),
        "{found:?}"
    );
    page.search_key("Escape")?;
    page.wait_for("() => document.querySelector('.skip-matches') === null")?;
    // A pill's cross takes it back, without planning either.
    page.unskip(planned)?;
    page.wait_for("() => document.querySelector('.plan-note') === null")?;
    assert_eq!(plan_number()?, before);
    // One that version planned in a shape this one can't read: only the notice, and the
    // settings.
    page.age_kept_guide(true)?;
    page.reload()?;
    assert_eq!(
        page.text(".old-guide strong")?,
        "Your last guide is from an older version"
    );
    assert_eq!(page.current_tab()?, "Plan");
    assert_eq!(page.count(".tabs button:disabled")?, 2);
    assert_eq!(page.value("To level")?, "10");

    // Reset asks first, then clears it all: the page is as on a first visit, then and after a
    // reload.
    page.click("button.reset")?;
    assert!(page.exists(".reset-confirm")?);
    page.click(".reset-confirm button.quiet")?;
    page.wait_for("() => document.querySelector('.reset-confirm') === null")?;
    assert_eq!(page.value("To level")?, "10", "Cancel keeps it all");
    assert_eq!(page.skipped()?, vec![quest]);
    for visit in ["reset", "reloaded"] {
        if visit == "reset" {
            page.click("button.reset")?;
            page.click(".reset-confirm button.clear-all")?;
            page.wait_for("() => document.querySelector('.old-guide') === null")?;
        } else {
            page.reload()?;
        }
        assert_eq!(page.value("To level")?, "20", "{visit}");
        assert!(page.skipped()?.is_empty(), "{visit}");
        assert_eq!(page.current_tab()?, "Plan", "{visit}");
        assert_eq!(page.count(".tabs button:disabled")?, 2, "{visit}");
        assert!(!page.exists(".old-guide")?, "{visit}");
    }

    // A new page's suggested target: 20 for a new character, and for the pasted level 5 one
    // too (10 levels on only when that's higher).
    assert_eq!(page.value("To level")?, "20");
    page.paste(0, &character())?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    assert_eq!(page.value("To level")?, "20");
    page.paste(0, "")?;
    page.wait_for("() => document.querySelector('.card.main .name') === null")?;
    assert_eq!(page.value("To level")?, "20");

    // A page without skipped quests (after Reset, or in another browser) takes those of the
    // guide the pasted character follows, which the addon hands back, and keeps them; a page
    // with its own keeps its own.
    assert!(page.skipped()?.is_empty());
    page.paste(0, &character_skipping(&[quest]))?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    assert_eq!(page.skipped()?, vec![quest], "taken from the character");
    page.reload()?;
    assert_eq!(page.skipped()?, vec![quest], "and kept");
    page.paste(0, &character_skipping(&[planned]))?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    assert_eq!(page.skipped()?, vec![quest], "the page's own stay");
    page.unskip(quest)?;
    page.paste(0, "")?;
    page.wait_for("() => document.querySelector('.card.main .name') === null")?;
    assert!(page.skipped()?.is_empty());

    // With the clipboard readable and holding a character, the paste button takes it and the
    // paste box never flashes open (the player: "When the page gets clipboard access it looks
    // a bit glitchy"). The pasted character is kept across visits.
    let pasted = page.eval(&format!(
        "(async () => {{
            navigator.clipboard.readText = async () => {text:?};
            let opened = false;
            const watch = new MutationObserver(() => {{
                if (document.querySelector('.card.main .paste-box')) opened = true;
            }});
            watch.observe(document.querySelector('.cards'), {{ childList: true, subtree: true }});
            document.querySelector('.card.main button.paste').click();
            for (let i = 0; i < 300 && !document.querySelector('.card.main .name'); i++) {{
                await new Promise(resolve => setTimeout(resolve, 10));
            }}
            await new Promise(resolve => setTimeout(resolve, 300));
            watch.disconnect();
            delete navigator.clipboard.readText;
            return {{ opened, pasted: document.querySelector('.card.main .name') !== null }};
        }})()",
        text = character()
    ))?;
    assert_eq!(pasted["pasted"], true, "{pasted}");
    assert_eq!(pasted["opened"], false, "the paste box flashed open");
    page.reload()?;
    assert!(page.exists(".card.main .name")?, "the character is kept");
    // A newer copy pasted over the character takes its place, without clearing it first (the
    // player: "You should be able to overwrite an existing character with a new paste without
    // removing it"); a paste that isn't a character leaves it.
    let replaced = page.eval(&format!(
        "(async () => {{
            const card = () => document.querySelector('.card.main');
            const wait = async (done) => {{
                for (let i = 0; i < 500 && !done(); i++) {{
                    await new Promise(resolve => setTimeout(resolve, 10));
                }}
            }};
            const type = (text) => {{
                const area = card().querySelector('.paste-box');
                area.value = text;
                area.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
            }};
            card().querySelector('button.paste').click();
            await wait(() => card().querySelector('.paste-box'));
            type('not a character');
            await wait(() => card().querySelector('.error'));
            const error = card().querySelector('.error')?.textContent ?? '';
            const kept = card().querySelector('.level')?.textContent;
            type({newer:?});
            await wait(() => card().querySelector('.level')?.textContent === 'level 6');
            return {{
                error,
                kept,
                level: card().querySelector('.level')?.textContent,
                open: card().querySelector('.paste-box') !== null,
            }};
        }})()",
        newer = character_at(6, 3600, (-2337.5, -372.25))
    ))?;
    assert!(
        replaced["error"]
            .as_str()
            .is_some_and(|error| error.contains("not a character string")),
        "{replaced}"
    );
    assert_eq!(replaced["kept"], "level 5", "{replaced}");
    assert_eq!(replaced["level"], "level 6", "{replaced}");
    assert_eq!(replaced["open"], false, "{replaced}");
    page.paste(0, "")?;
    page.wait_for("() => document.querySelector('.card.main .name') === null")?;

    // Dungeons with a run to plan, lowest first, in level bands, all of them whatever the target
    // (the player: "I don't like the page changing height when you change target level"). The
    // Dungeons goal is a guide for the ones ticked alone, in the same list (the player: "Reuse
    // the leveling view"), with ticks of its own. A level 19 at the Crossroads gets Wailing
    // Caverns' chains, its quests, the run and the hand-ins, and no other quest.
    let dungeons = page.dungeons()?;
    // A level range never wraps (the player: "make sure the level ranges in the dungeons view
    // never wrap"): each is one line high, a long name wrapping instead.
    let wrapped = page.eval(
        "(() => {
            const ranges = [...document.querySelectorAll('.dungeon-levels')];
            const line = Math.min(...ranges.map(range => range.getBoundingClientRect().height));
            return ranges
                .filter(range => range.getBoundingClientRect().height > line + 1)
                .map(range => range.closest('label').textContent);
        })()",
    )?;
    assert_eq!(wrapped, serde_json::json!([]), "level ranges wrapped");
    let height = "document.querySelector('section.dungeons').getBoundingClientRect().height";
    let at_20 = page.eval(height)?;
    page.fill("To level", "60")?;
    page.wait_for("() => document.querySelector('label.to-level input').value === '60'")?;
    assert_eq!(page.dungeons()?, dungeons, "the same dungeons at 60");
    assert_eq!(page.eval(height)?, at_20, "the dungeons keep their height");
    page.fill("To level", "20")?;
    page.wait_for("() => document.querySelector('label.to-level input').value === '20'")?;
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
    // Scarlet Monastery a wing at a time, as SM so each is one line (the player: "Abbreviate
    // Scarlet Monastery to SM so they're on one line").
    for wing in [
        "SM - Graveyard (30–38)",
        "SM - Library (33–41)",
        "SM - Armory (36–44)",
        "SM - Cathedral (38–46)",
    ] {
        assert!(
            dungeons.iter().any(|name| name == wing),
            "{wing}: {dungeons:?}"
        );
    }
    let wrapped = page.eval(
        "(() => {
            const names = [...document.querySelectorAll('.dungeon-name')];
            const line = Math.min(...names.map(name => name.getBoundingClientRect().height));
            return names
                .filter(name => name.textContent.startsWith('SM'))
                .filter(name => name.getBoundingClientRect().height > line + 1)
                .map(name => name.textContent);
        })()",
    )?;
    assert_eq!(wrapped, serde_json::json!([]), "SM's wings wrapped");
    // Dire Maul, Blackrock Spire and Stratholme a wing at a time too, and Forever's own
    // dungeons, which QuestieDB lacks (from the group finder's list).
    for dungeon in [
        "Dire Maul - North (56–60)",
        "Lower Blackrock Spire (55–60)",
        "Upper Blackrock Spire (59–60)",
        "Stratholme - Undead (58–60)",
        "The Drowned City (35–42)",
        "Krol'dok Stronghold (40–47)",
    ] {
        assert!(
            dungeons.iter().any(|name| name == dungeon),
            "{dungeon}: {dungeons:?}"
        );
    }
    page.paste(0, &character_at(19, 21300, (-441.0, -2596.0)))?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    // A level 19 copied with no flight paths recorded is told to open a flight master (the
    // player: "We should have a warning for that").
    assert!(page.exists(".card.main .no-flights")?);
    page.press(".goal-mode", "Dungeons")?;
    page.wait_for(
        "() => document.querySelector('section.dungeons h2')?.textContent === 'Dungeons'",
    )?;
    // One ticked to start from, the one at the character's level.
    assert_eq!(page.count("label.dungeon.ticked")?, 1);
    page.tick_only(&[718])?;
    assert!(
        !page.exists("label.to-level")? && !page.exists("section.quest-settings")?,
        "no target level or quest settings for the Dungeons goal"
    );
    let caverns = page.plan()?;
    assert!(
        caverns.title.contains("Wailing Caverns"),
        "{}",
        caverns.title
    );
    // A run takes an hour (the run's minutes and Boosted are gone: the player, "The exp you
    // get for a dungeon is low enough to be noise").
    let run = caverns
        .steps
        .iter()
        .position(|step| step.text.contains("Wailing Caverns all the way"))
        .ok_or_else(|| format!("no run in {:#?}", caverns.steps))?;
    assert!(
        caverns.steps[run].text.contains(
            "Find a group of five and run Wailing Caverns all the way (about 60 minutes)"
        ),
        "{:?}",
        caverns.steps[run]
    );
    let at = |name: &str| {
        caverns
            .steps
            .iter()
            .position(|step| step.text.contains(name))
            .ok_or_else(|| format!("{name} missing"))
    };
    assert!(at("Accept Leaders of the Fang")? < run);
    assert!(at("Turn in Leaders of the Fang")? > run);
    // The run and the dungeon's own quests (those listed under it) are tagged with its name;
    // the chains to them aren't.
    let own = [914, 959, 962, 1486, 1487, 1489, 1490, 1491, 6981];
    assert_eq!(caverns.steps[run].tags, ["Wailing Caverns"]);
    for step in caverns.steps.iter().filter(|step| step.quest.is_some()) {
        let tagged = step.quest.is_some_and(|quest| own.contains(&quest));
        let tags: &[&str] = if tagged { &["Wailing Caverns"] } else { &[] };
        assert_eq!(step.tags, tags, "{step:?}");
    }
    // On the map, a dungeon quest's mark is a diamond, and the bar above it shows the tag.
    page.tab("Steps & map")?;
    let number = run + 1;
    page.click(&format!("li.step[data-step=\"{number}\"]"))?;
    page.wait_for(&format!(
        "() => document.querySelector('.map g.step.focus[data-step=\"{number}\"] path.mark.dungeon') !== null"
    ))?;
    assert_eq!(page.text(".now .tag.dungeon")?, "Wailing Caverns");
    assert!(page.text(".map .legend")?.contains("dungeon quest"));
    page.tab("Plan")?;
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
    // Its quests to pick from: its level, whether a chain comes first, starts inside or has
    // follow-ups (their names on hover), the XP and, for a dungeon now, how far it is from the
    // character's level; once planned, what it all took.
    let quests = ".dungeon-quests[data-dungeon='718']";
    let row = |name: &str| -> Result<serde_json::Value, Error> {
        page.eval(&format!(
            "(() => {{
                const row = [...document.querySelectorAll(\"{quests} label.quest-choice\")]
                    .find(row => row.querySelector('strong').textContent === {name:?});
                return {{
                    text: row.textContent,
                    chain: row.querySelector('.chain')?.title ?? '',
                    follow: row.querySelector('.follow-ups')?.title ?? '',
                }};
            }})()"
        ))
    };
    let leaders = row("Leaders of the Fang")?;
    assert!(
        leaders["text"].as_str().is_some_and(|text| text
            .starts_with("Leaders of the Fang 22 · chain first")
            && text.contains("3 levels above you")),
        "{leaders}"
    );
    assert!(
        leaders["chain"]
            .as_str()
            .is_some_and(|chain| chain.starts_with("After The Forgotten Pools")),
        "{leaders}"
    );
    let drinks = row("Smart Drinks")?;
    assert!(
        drinks["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Smart Drinks 18 · chain first"))
            && drinks["chain"]
                .as_str()
                .is_some_and(|chain| chain.starts_with("After Raptor Horns")),
        "{drinks}"
    );
    let shard = row("The Glowing Shard")?;
    assert!(
        shard["text"].as_str().is_some_and(
            |text| text.starts_with("The Glowing Shard 26 · starts inside · follow-ups")
        ) && shard["follow"].as_str() == Some("Then In Nightmares"),
        "{shard}"
    );
    let head = page.text(&format!("{quests} summary"))?;
    assert!(
        head.contains(" of ")
            && !head.contains("now")
            && !head.contains("run at")
            && head.contains("planned ")
            && head.contains("XP/h"),
        "{head}"
    );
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
    // Zul'Farrak's Gahz'rilla is summoned with the Mallet of Zul'Farrak, which no quest gives
    // (the player: "you need it to summon Gahz'rilla"): her quest's row says so, and how it's
    // made on hover.
    page.tick_only(&[1176])?;
    let farrak = ".dungeon-quests[data-dungeon='1176']";
    page.wait_for(&format!(
        "() => document.querySelector(\"{farrak} label.quest-choice\") !== null"
    ))?;
    let mallet = page.eval(&format!(
        "(() => {{
            const row = [...document.querySelectorAll(\"{farrak} label.quest-choice\")]
                .find(row => row.querySelector('strong').textContent === \"Gahz'rilla\");
            const summon = row?.querySelector('.summon');
            return {{ text: summon?.textContent ?? '', title: summon?.title ?? '' }};
        }})()"
    ))?;
    assert_eq!(mallet["text"], "needs the Mallet of Zul'Farrak", "{mallet}");
    assert!(
        mallet["title"]
            .as_str()
            .is_some_and(|title| title.contains("Gahz'rilla")
                && title.contains("Sacred Mallet, dropped by Qiaga the Keeper")
                && title.contains("the Altar of Zul")),
        "{mallet}"
    );
    // One with a mallet already, in the bank, isn't sent for it: the hint goes. And OpenMap's
    // record of its flight points is enough (the player: "Can we use OpenMap for flight point
    // data and Syndicator for bag data if they are available?").
    page.paste(0, &character_with_the_mallet(19, 21300, (-441.0, -2596.0)))?;
    page.wait_for(&format!(
        "() => {{
            const row = [...document.querySelectorAll(\"{farrak} label.quest-choice\")]
                .find(row => row.querySelector('strong').textContent === \"Gahz'rilla\");
            return row !== undefined && row.querySelector('.summon') === null;
        }}"
    ))?;
    assert!(!page.exists(".card.main .no-flights")?);

    // Several at once (the player chose "Gather all, run back to back"): Wailing Caverns and
    // Razorfen Kraul, lowest first, every quest for both before the first run and the
    // hand-ins after the last. None ticked, there is nothing to plan.
    page.tick_only(&[])?;
    page.wait_for("() => document.querySelector('button.plan').disabled")?;
    assert_eq!(page.text(".plan-note")?, "Tick a dungeon to plan");
    page.tick_only(&[491, 718])?;
    assert_eq!(page.text("section.dungeons .count")?, "2");
    let both = page.plan()?;
    assert!(
        both.title.contains(": Wailing Caverns and Razorfen Kraul") && !both.title.contains(" now"),
        "{}",
        both.title
    );
    // RestedXP's header has one line for the plan's name: the dungeons counted there, listed
    // in the part's name (the player, of six listed: "Name is too long").
    let strings = page.guide_strings()?;
    let text = strings
        .first()
        .and_then(|(_, game)| export::decode_game_string(export::GUIDE_PREFIX, game))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the guide string decodes")?;
    let header = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap_or_default()
            .to_owned()
    };
    let subgroup = header("#subgroup ");
    assert!(
        subgroup.ends_with(": 2 dungeons") && subgroup.chars().count() <= 32,
        "{subgroup}"
    );
    assert!(
        header("#name ").contains(": Wailing Caverns and Razorfen Kraul "),
        "{text:.300}"
    );
    let run_of = |name: &str| {
        both.steps
            .iter()
            .position(|step| step.text.contains(&format!("{name} all the way")))
            .ok_or_else(|| format!("no run of {name} in {:#?}", both.steps))
    };
    let (caverns_run, kraul_run) = (run_of("Wailing Caverns")?, run_of("Razorfen Kraul")?);
    assert!(caverns_run < kraul_run, "{:#?}", both.steps);
    let leaders = |verb: &str| {
        both.steps
            .iter()
            .position(|step| step.text.contains(&format!("{verb} Leaders of the Fang")))
            .ok_or_else(|| format!("{verb} Leaders of the Fang missing"))
    };
    assert!(leaders("Accept")? < caverns_run);
    assert!(leaders("Turn in")? > kraul_run, "{:#?}", both.steps);
    page.tick_only(&[718])?;
    page.press(".goal-mode", "Level up")?;
    page.wait_for(
        "() => document.querySelector('section.dungeons h2')?.textContent === 'Dungeons along the way'",
    )?;
    // Each goal keeps its own ticks: none along the way.
    assert_eq!(page.count("label.dungeon.ticked")?, 0);

    // Along the way, from 16 at the Crossroads: Wailing Caverns' quests and the chains to them
    // are taken as the route passes, among other quests, and the run comes at 18.
    page.paste(0, &character_at(16, 14000, (-441.0, -2596.0)))?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    page.fill("To level", "19")?;
    page.tick_dungeon(718)?;
    page.wait_for(
        "() => document.querySelector('details.dungeon-quests[data-dungeon=\"718\"]') !== null",
    )?;
    assert_eq!(page.text("section.dungeons .count")?, "1");
    let along = page.plan()?;
    let summary = page.text("details.dungeon-quests[data-dungeon='718'] summary")?;
    assert!(
        summary.contains(" of ") && summary.contains("run at "),
        "{summary}"
    );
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
    page.tick_dungeon(718)?;
    page.paste(0, "")?;
    page.wait_for("() => document.querySelector('.card.main .name') === null")?;

    // A guide of over 250 steps goes to RestedXP in parts, each leading to the next: a copy
    // button and a string per part.
    page.fill("To level", "25")?;
    let long = page.plan()?;
    assert!(
        long.steps.len() > export::PART_STEPS,
        "{} steps",
        long.steps.len()
    );
    let strings = page.guide_strings()?;
    let labels: Vec<&str> = strings.iter().map(|(label, _)| label.as_str()).collect();
    assert!(labels.len() >= 2, "{labels:?}");
    assert!(
        labels[0].starts_with(&format!("Copy part 1 of {}: levels 1–", labels.len())),
        "{labels:?}"
    );
    // One row in the Guide's grid, a column per part headed by its levels.
    assert_eq!(page.count(".guide-card tbody tr")?, 1);
    assert_eq!(
        page.count(".guide-card tr.levels th")?,
        labels.len() + 1,
        "a column each, after whose"
    );
    let text = export::decode_game_string(export::GUIDE_PREFIX, &strings[0].1)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("part 1's string decodes")?;
    assert!(
        text.contains(", part 1/") && text.contains("\n#next Tauren Hunter 1-25 "),
        "{text:.300}"
    );

    // A group: the others are added as cards, of the main's faction. Two of a kind doing
    // everything together share one guide string, as do others (to level 3, to stay quick).
    let group_quests = || -> Result<bool, Error> {
        Ok(page
            .eval("document.querySelector('label.group-quests input').checked")?
            .as_bool()
            .unwrap_or(false))
    };
    assert!(!group_quests()?, "alone: no group quests by default");
    page.fill("To level", "3")?;
    page.click("button.add")?;
    page.wait_for("() => document.querySelector('.card.companion') !== null")?;
    page.wait_for("() => document.querySelector('label.group-quests input').checked")?;
    let races = page.eval(
        "[...document.querySelector('.card.companion select').options].map(option => option.value)",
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
    // Skyborne too, who start on Zephras Isle: the Horde's, not the Alliance's.
    assert!(
        races.contains(&"SkyborneHorde") && !races.contains(&"SkyborneAlliance"),
        "Skyborne of the main's faction: {races:?}"
    );
    page.plan()?;
    let copy_labels = || -> Result<Vec<String>, Error> {
        Ok(page
            .guide_strings()?
            .into_iter()
            .map(|(label, _)| label)
            .collect())
    };
    // RestedXP can't tell two Tauren Hunters apart, but nothing in the guide is for one of
    // them alone: one guide for both (the player, of five Orc Warlocks given a guide each:
    // "check why this is giving me 10 guides instead of 2 shared").
    let strings = page.guide_strings()?;
    let labels: Vec<&str> = strings.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["Copy the guide"], "one guide for two of a kind");
    assert_eq!(page.count(".guide-card tbody tr")?, 1, "one row");
    let text = export::decode_game_string(export::GUIDE_PREFIX, &strings[0].1)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the group's string decodes")?;
    assert!(
        text.contains("<< Horde Hunter\n") && text.contains("\n#name Hunter 1 & Hunter 2 1-"),
        "{text:.300}"
    );
    assert!(
        !text.contains("step << "),
        "nothing for one alone: {text:.400}"
    );
    // From one plan: its fingerprint at the end of the set line, for the addons to know
    // they're on one guide, and each step's place in the plan (the player: "lets give a
    // warning if we're not on the same steps as well, with some leeway").
    let plan = |text: &str| -> Option<String> {
        text.lines()
            .find_map(|line| line.strip_prefix(export::SET_PREFIX))
            .and_then(|fields| fields.split(" | ").nth(4))
            .map(str::to_owned)
    };
    assert!(
        plan(&text).is_some_and(|plan| plan.len() == 16),
        "{text:.400}"
    );
    assert!(text.contains("\n    #wgmstep "), "{text:.400}");
    // The other one a Warrior instead: named for its class, in the guide's name too.
    page.eval(
        "(() => {
            const select = document.querySelectorAll('.card.companion select')[1];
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
    let strings = page.guide_strings()?;
    assert_eq!(strings.len(), 1, "one guide, not one each");
    assert_eq!(strings[0].0, "Copy the guide");
    let text = export::decode_game_string(export::GUIDE_PREFIX, &strings[0].1)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or("the group's string decodes")?;
    assert!(
        text.contains("<< Horde Hunter/Horde Warrior\n")
            && text.contains("\n#name Hunter & Warrior 1-"),
        "{text:.300}"
    );
    let row = page.text(".guide-card tbody th.who")?;
    assert!(
        row.starts_with("Everyone") && row.contains("Tauren Warrior"),
        "{row}"
    );
    // The steps of one character alone (the player: "can I toggle which character is shown in
    // the web steps/map view?"): the list and the map leave the other's own steps out.
    page.tab("Steps & map")?;
    let shown_for = page.eval(
        "[...document.querySelectorAll('label.show-for option')].map(option => option.textContent)",
    )?;
    let shown_for: Vec<&str> = shown_for
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str())
        .collect();
    assert_eq!(shown_for, ["Everyone", "Hunter", "Warrior"]);
    let show = |value: &str| {
        page.eval(&format!(
            "(() => {{
                const select = document.querySelector('label.show-for select');
                select.value = {value:?};
                select.dispatchEvent(new Event('change', {{ bubbles: true }}));
            }})()"
        ))
    };
    let own = |name: &str| -> Result<usize, Error> {
        Ok(page
            .eval(&format!(
                "[...document.querySelectorAll('li.step .text')]
                    .filter(text => text.textContent.startsWith({name:?})).length"
            ))?
            .as_u64()
            .unwrap_or(0) as usize)
    };
    let everyone = page.count("li.step")?;
    let hunters_own = own("Hunter")?;
    assert!(hunters_own > 0, "the Hunter's class letter is its own");
    show("1")?;
    page.wait_for(
        "() => [...document.querySelectorAll('li.step .text')]
            .every(text => !text.textContent.startsWith('Hunter'))",
    )?;
    assert_eq!(page.count("li.step")?, everyone - hunters_own);
    // The map too: all its steps, the Warrior's.
    page.click("button.show-all")?;
    page.wait_for("() => document.querySelector('.guide-body.following') === null")?;
    assert_eq!(page.count(".map g.step")?, page.count("li.step")?);
    page.click("button.show-all")?;
    show("")?;
    page.wait_for(&format!(
        "() => document.querySelectorAll('li.step').length === {everyone}"
    ))?;
    // Starting apart: an Orc Warrior from the Valley of Trials and the Tauren Hunter from Camp
    // Narache, each alone first (you can't do another race's first quests, so new characters
    // from different starts always do), meeting where the planner finds best (tried at levels 1
    // and 2, below the target, either one the host).
    page.tab("Plan")?;
    page.eval(
        "(() => {
            const select = document.querySelectorAll('.card.companion select')[0];
            select.value = 'Orc';
            select.dispatchEvent(new Event('change', { bubbles: true }));
        })()",
    )?;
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
    // The Guide tab says where they meet; its grid's first parts are each alone.
    page.tab("Guide")?;
    let place = page.text(".where-to-meet .meet-place")?;
    assert!(
        place.starts_with("Level ") && place.contains(": "),
        "{place}"
    );
    // Shared, the partner's page replays the journey: the same meeting, everyone's steps.
    let (link, _) = page.share_link()?;
    assert!(!link.contains("&for="), "{link:.80}");
    let partner = Page::open(&link)?;
    partner.wait_for_plan_after(0)?;
    assert_eq!(partner.current_tab()?, "Steps & map");
    assert_eq!(
        partner.eval("document.querySelector('label.show-for select').value")?,
        ""
    );
    assert_eq!(partner.text(".where-to-meet .meet-place")?, place);
    drop(partner);
    assert!(
        page.text(".guide-card tr.levels")?.contains("Alone"),
        "{}",
        page.text(".guide-card tr.levels")?
    );
    // A Hunter and a Warrior: RestedXP tells them apart, so after a guide each alone comes one
    // guide together for both, one cell across both rows (the player: "Note the need of
    // merging guides for split starters"). A host with no steps alone has only that.
    assert_eq!(page.count(".guide-card tbody tr")?, 2, "a row each");
    assert_eq!(page.count(".guide-card td.shared")?, 1);
    assert_eq!(
        page.eval("document.querySelector('.guide-card td.shared').rowSpan")?
            .as_u64(),
        Some(2)
    );
    let note = page.text(".guide-card p")?;
    assert!(
        note.starts_with("A guide each alone, then one for everyone"),
        "{note}"
    );
    // The guide together is the host's row's first, or last after a guide alone: either may
    // host the meeting.
    let strings = page.guide_strings()?;
    let (together_label, together) = strings
        .iter()
        .find(|(label, _)| label.starts_with("Copy the guide together"))
        .ok_or("a guide together")?;
    // From the level they meet at: none is gained on the run to the meeting from mobs far
    // above (a level 2 Warrior once won its way through the Barrens and came at level 3).
    let met: String = place
        .strip_prefix("Level ")
        .ok_or("the meeting's level")?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert_eq!(
        together_label,
        &format!("Copy the guide together, levels {met}–3")
    );
    let decode = |string: &str| {
        export::decode_game_string(export::GUIDE_PREFIX, string)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .ok_or("a guide string that decodes")
    };
    let together = decode(together)?;
    assert!(
        together.contains("<< Horde Hunter/Horde Warrior\n")
            && together.contains(&format!("\n#name Hunter & Warrior {met}-3 ")),
        "{together:.300}"
    );
    let alone: Vec<&(String, String)> = strings
        .iter()
        .filter(|(label, _)| label != together_label)
        .collect();
    assert_eq!(alone.len(), strings.len() - 1, "{strings:?}");
    assert!(!alone.is_empty(), "{strings:?}");
    for (label, string) in alone {
        assert!(
            (label.starts_with("Copy Hunter's ") || label.starts_with("Copy Warrior's "))
                && label.contains(" alone"),
            "{label}"
        );
        let text = decode(string)?;
        assert!(
            text.contains(&format!("\n#next Hunter & Warrior {met}-3 ")),
            "{text:.300}"
        );
    }
    page.tab("Steps & map")?;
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
    // A full party: five cards in a row, and no more to add.
    page.tab("Plan")?;
    for more in 3..=5 {
        page.click("button.add")?;
        page.wait_for(&format!(
            "() => document.querySelectorAll('.card').length === {more}"
        ))?;
    }
    assert!(!page.exists("button.add")?, "five at most");
    assert!(page.text("section.characters")?.contains("A full party"));
    let row = page.eval(
        "new Set([...document.querySelectorAll('.card')].map(card => Math.round(card.getBoundingClientRect().top))).size",
    )?;
    assert_eq!(row.as_u64(), Some(1), "the five in one row");
    for fewer in (2..=4).rev() {
        page.click(".card.companion:last-child button.remove")?;
        page.wait_for(&format!(
            "() => document.querySelectorAll('.card').length === {fewer}"
        ))?;
    }
    // Group quests turned off stay off, with others or alone.
    page.eval("document.querySelector('label.group-quests input').click()")?;
    page.wait_for("() => !document.querySelector('label.group-quests input').checked")?;
    // Removed again: alone, one string.
    page.click(".card.companion button.remove")?;
    page.wait_for("() => document.querySelector('.card.companion') === null")?;
    assert!(!group_quests()?, "the choice is kept");
    page.plan()?;
    assert_eq!(copy_labels()?, ["Copy the guide"], "one guide again");
    Ok(())
}

#[test]
#[ignore = "needs the built site (trunk build --release in crates/web); run with --ignored"]
fn a_failed_load_can_be_retried() -> Result<(), Error> {
    let url = e2e::serve_failing_once(e2e::dist(), Some("page.cbor"))?;
    let page = Page::open_loading(&url)?;
    page.wait_for("() => document.querySelector('.status.error .retry') !== null")?;
    assert!(
        page.text(".status")?.contains("HTTP 503"),
        "{}",
        page.text(".status")?
    );
    page.eval("document.querySelector('.status .retry').click()")?;
    page.wait_for("() => document.querySelector('.status.ready') !== null")?;
    Ok(())
}

/// Elixir of Agony asks for a Strong Troll's Blood Potion, which only alchemists make: the guide
/// buys it at the Auction House, in a session of its own, beside the long one.
#[test]
#[ignore = "needs the built site (trunk build --release in crates/web); run with --ignored"]
fn the_guide_says_what_to_buy_at_the_auction_house() -> Result<(), Error> {
    use ciborium::Value;

    let url = e2e::serve(e2e::dist())?;
    let page = Page::open(&url)?;
    page.navigate(&format!("{url}?quick"))?;
    let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
    let log = Value::Array(vec![Value::Map(vec![
        (key("id"), Value::Integer(515.into())),
        (key("title"), key("Elixir of Agony")),
    ])]);
    // In Thunder Bluff, a few steps from its auctioneers.
    page.paste(
        0,
        &character_string(31, 48000, (-1230.0, 80.0), &[], vec![(key("log"), log)]),
    )?;
    page.wait_for("() => document.querySelector('.card.main .name') !== null")?;
    page.fill("To level", "35")?;
    let guide = page.plan()?;
    let bought = guide
        .steps
        .iter()
        .find(|step| step.text.starts_with("Buy at the Auction House"))
        .ok_or_else(|| format!("nothing bought in {:#?}", guide.steps))?;
    assert!(
        bought
            .text
            .contains("Strong Troll's Blood Potion (for Elixir of Agony)"),
        "{bought:?}"
    );
    assert!(bought.place.starts_with("Thunder Bluff"), "{bought:?}");
    // Quests whose mobs are expected on the way say where to finish them.
    let notes = page.eval(
        "[...document.querySelectorAll('li.step .notes .note')]
            .map(note => note.textContent)
            .filter(text => text.startsWith('If the kills on the way') && text.includes(' — '))
            .length",
    )?;
    assert!(
        notes.as_u64().is_some_and(|notes| notes > 0),
        "where to finish: {notes}"
    );
    Ok(())
}

/// A count as the page shows it: "1,226".
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A share code with its route made one step that can't run: handing in quest 1.
fn broken_route(code: &str) -> Result<String, Error> {
    use ciborium::Value;

    let bytes = exchange::codec::decode_url_string(code).ok_or("a share code")?;
    let mut shared: Value = ciborium::from_reader(bytes.as_slice())?;
    let Value::Map(fields) = &mut shared else {
        return Err("a share code is a map".into());
    };
    let route = fields
        .iter_mut()
        .find(|(key, _)| key.as_text() == Some("route"))
        .ok_or("a route")?;
    route.1 = Value::Map(vec![(
        Value::Text("Together".to_owned()),
        Value::Bytes(vec![2, 1]),
    )]);
    let mut out = Vec::new();
    ciborium::into_writer(&shared, &mut out)?;
    Ok(exchange::codec::encode_url_string(&out))
}

/// A level 5 Tauren Hunter in Bloodhoof who has done the Camp Narache quests, as the addon's
/// string.
fn character() -> String {
    character_at(5, 2800, (-2337.5, -372.25))
}

/// A Tauren Hunter's character string at this level (with the XP it needs for the next) and
/// spot in Kalimdor (world x, y), with Camp Narache's first quests done.
fn character_at(level: i64, xp_max: i64, at: (f64, f64)) -> String {
    character_string(level, xp_max, at, &[], Vec::new())
}

/// [`character`] from an addon that hands back the quests the guide it imported last skipped.
fn character_skipping(skipped: &[u32]) -> String {
    character_string(5, 2800, (-2337.5, -372.25), skipped, Vec::new())
}

/// [`character_at`] with Gahz'rilla's Mallet of Zul'Farrak in the bank (the addon's record, or
/// Syndicator's), and its flight points only by name, as the OpenMap addon records them.
fn character_with_the_mallet(level: i64, xp_max: i64, at: (f64, f64)) -> String {
    use ciborium::Value;

    let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
    let int = |value: i64| Value::Integer(value.into());
    character_string(
        level,
        xp_max,
        at,
        &[],
        vec![
            (
                key("bank"),
                Value::Array(vec![Value::Array(vec![int(9240), int(1)])]),
            ),
            (
                key("flightNames"),
                Value::Array(vec![key("Crossroads, The Barrens")]),
            ),
        ],
    )
}

/// [`character_at`], with the guide's skipped quests when there are any, and more of the
/// snapshot's fields (`extra`).
fn character_string(
    level: i64,
    xp_max: i64,
    (x, y): (f64, f64),
    skipped: &[u32],
    extra: Vec<(ciborium::Value, ciborium::Value)>,
) -> String {
    use ciborium::Value;

    let key = |name: &str| Value::Bytes(name.as_bytes().to_vec());
    let int = |value: i64| Value::Integer(value.into());
    let mut fields = vec![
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
    ];
    fields.extend(extra);
    let snapshot = Value::Map(fields);
    let mut root = vec![
        (key("character"), key("Tester Greenfall")),
        (key("snapshot"), snapshot),
        (key("events"), Value::Array(Vec::new())),
    ];
    if !skipped.is_empty() {
        let ids = skipped.iter().map(|id| int(i64::from(*id))).collect();
        root.push((key("skipped"), Value::Array(ids)));
    }
    exchange::snapshot::to_string(&Value::Map(root))
}
