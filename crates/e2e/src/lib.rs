//! Helpers for testing the web app in a real browser: a static file server for the Trunk build,
//! and a page wrapper over `headless_chrome` (Chrome driven over the DevTools protocol, like
//! Selenium but without a separate driver).
//!
//! The tests in `tests/` are ignored by default (`cargo test -p e2e -- --ignored` runs them);
//! they need the built site (`trunk build --release` in `crates/web`, with `dataset.cbor` from
//! `wgm web-data`).

use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use headless_chrome::Browser;
use headless_chrome::LaunchOptions;
use headless_chrome::Tab;
use serde_json::Value;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// The built site, `crates/web/dist`.
pub fn dist() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist")
}

/// Serve `root` on a free local port; returns the base URL. The server lives as long as the
/// test process.
pub fn serve(root: PathBuf) -> Result<String, Error> {
    serve_failing_once(root, None)
}

/// Like [`serve`], but the first request for `fail` (a path such as `dataset.cbor`) gets a
/// 503, to test how the page handles a failed load.
pub fn serve_failing_once(root: PathBuf, fail: Option<&'static str>) -> Result<String, Error> {
    if !root.join("index.html").exists() {
        return Err(format!(
            "{} has no index.html: run `trunk build --release` in crates/web first",
            root.display()
        )
        .into());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", listener.local_addr()?);
    let root = Arc::new(root);
    let failed = Arc::new(AtomicBool::new(fail.is_none()));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let root = Arc::clone(&root);
            let failed = Arc::clone(&failed);
            thread::spawn(move || {
                let _ = respond(&root, stream, fail, &failed);
            });
        }
    });
    Ok(url)
}

fn respond(
    root: &Path,
    mut stream: TcpStream,
    fail: Option<&str>,
    failed: &AtomicBool,
) -> Result<(), Error> {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request)?;
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let path = path
        .split('?')
        .next()
        .unwrap_or("/")
        .trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if path.contains("..") {
        stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")?;
        return Ok(());
    }
    if fail == Some(path) && !failed.swap(true, Ordering::SeqCst) {
        stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")?;
        return Ok(());
    }
    match fs::read(root.join(path)) {
        Ok(body) => {
            let kind = match Path::new(path).extension().and_then(|e| e.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("js") => "application/javascript",
                Some("wasm") => "application/wasm",
                Some("css") => "text/css",
                Some("txt") => "text/plain; charset=utf-8",
                _ => "application/octet-stream",
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            stream.write_all(&body)?;
        }
        Err(_) => {
            stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")?;
        }
    }
    Ok(())
}

/// The page has its quest data, and has looked for the guide kept from an earlier visit.
const LOADED: &str = "() => document.querySelector('.status.ready') !== null \
    && document.querySelector('main')?.dataset.looked === 'true'";

/// A browser tab on the app, with helpers that run JavaScript in the page.
pub struct Page {
    // Kept alive for the tab.
    _browser: Browser,
    tab: Arc<Tab>,
}

impl Page {
    /// Open the app in headless Chrome and wait for the quest data to load, and for the guide
    /// kept from an earlier visit to be looked for.
    pub fn open(url: &str) -> Result<Self, Error> {
        let page = Self::open_loading(url)?;
        page.wait_for(LOADED)?;
        Ok(page)
    }

    /// Go to another address (the app with `?quick`, say) and wait for the quest data.
    pub fn navigate(&self, url: &str) -> Result<(), Error> {
        self.tab.navigate_to(url)?.wait_until_navigated()?;
        self.wait_for(LOADED)
    }

    /// Open the app without waiting for the quest data.
    pub fn open_loading(url: &str) -> Result<Self, Error> {
        let browser = Browser::new(
            LaunchOptions::default_builder()
                .headless(true)
                .window_size(Some((1280, 900)))
                .idle_browser_timeout(Duration::from_secs(600))
                .build()?,
        )?;
        let tab = browser.new_tab()?;
        tab.set_default_timeout(Duration::from_secs(120));
        tab.navigate_to(url)?.wait_until_navigated()?;
        Ok(Self {
            _browser: browser,
            tab,
        })
    }

    /// Evaluate JavaScript (an expression, may be a promise); returns its value as JSON.
    /// Objects come back from the browser as references, so the result goes through
    /// `JSON.stringify` in the page.
    pub fn eval(&self, script: &str) -> Result<Value, Error> {
        let wrapped = format!(
            "(async () => {{ const value = await ({script}); \
             return value === undefined ? 'null' : JSON.stringify(value); }})()"
        );
        let result = self.tab.evaluate(&wrapped, true)?;
        let text = result
            .value
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or("null")
            .to_owned();
        Ok(serde_json::from_str(&text)?)
    }

    /// Wait until `condition` (a JavaScript function returning a boolean) holds, up to two
    /// minutes.
    pub fn wait_for(&self, condition: &str) -> Result<(), Error> {
        let script = format!(
            "new Promise((resolve, reject) => {{
                const condition = {condition};
                const started = Date.now();
                const check = () => {{
                    if (condition()) resolve(true);
                    else if (Date.now() - started > 120000) reject(new Error('timed out'));
                    else setTimeout(check, 200);
                }};
                check();
            }})"
        );
        self.eval(&script)?;
        Ok(())
    }

    /// Choose an option in the select labelled `label`.
    pub fn select(&self, label: &str, value: &str) -> Result<(), Error> {
        self.eval(&format!(
            "(() => {{
                const field = [...document.querySelectorAll('.form label')]
                    .find(l => l.firstChild.textContent.trim() === {label:?});
                const select = field.querySelector('select');
                select.value = {value:?};
                select.dispatchEvent(new Event('change', {{ bubbles: true }}));
            }})()"
        ))?;
        Ok(())
    }

    /// Press the button reading `text` in the choices `selector` (`.goal-mode`, `.prefer`).
    pub fn press(&self, selector: &str, text: &str) -> Result<(), Error> {
        self.eval(&format!(
            "[...document.querySelectorAll({selector:?} + ' button')]
                .find(button => button.textContent.trim() === {text:?}).click()"
        ))?;
        Ok(())
    }

    /// Every dungeon offered along the way, as "Wailing Caverns (15–24)", lowest first.
    pub fn dungeons(&self) -> Result<Vec<String>, Error> {
        let value = self.eval(
            "[...document.querySelectorAll('label.dungeon')].map(label =>
                `${label.querySelector('.dungeon-name').textContent} (${label.querySelector('.dungeon-levels').textContent})`)",
        )?;
        Ok(value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Tick or untick a dungeon along the way.
    pub fn tick_dungeon(&self, id: u32) -> Result<(), Error> {
        self.eval(&format!(
            "document.querySelector('label.dungeon[data-dungeon=\"{id}\"] input').click()"
        ))?;
        Ok(())
    }

    /// Tick just these dungeons in the list (by id), one click at a time, each waited for.
    pub fn tick_only(&self, ids: &[u32]) -> Result<(), Error> {
        let ticked: Vec<u32> = serde_json::from_value(self.eval(
            "[...document.querySelectorAll('label.dungeon.ticked')].map(label => Number(label.dataset.dungeon))",
        )?)?;
        let changes = ticked
            .iter()
            .filter(|id| !ids.contains(id))
            .chain(ids.iter().filter(|id| !ticked.contains(id)));
        for id in changes {
            let on = !ticked.contains(id);
            self.tick_dungeon(*id)?;
            self.wait_for(&format!(
                "() => document.querySelector('label.dungeon[data-dungeon=\"{id}\"]').classList.contains('ticked') === {on}"
            ))?;
        }
        Ok(())
    }

    /// Paste a character string into a character's card (0: the main), its paste box opened
    /// with the card's button; empty text clears the card.
    pub fn paste(&self, card: usize, text: &str) -> Result<(), Error> {
        self.eval(&format!(
            "(async () => {{
                const card = () => document.querySelector('.card[data-index=\"{card}\"]');
                const wait = async (done) => {{
                    for (let i = 0; i < 500 && !done(); i++) {{
                        await new Promise(resolve => setTimeout(resolve, 10));
                    }}
                }};
                const clear = card().querySelector('button.clear');
                if (clear) {{
                    clear.click();
                    await wait(() => !card().querySelector('button.clear'));
                }}
                if ({text:?} === '' && !card().querySelector('.paste-box')) return;
                if (!card().querySelector('.paste-box')) {{
                    card().querySelector('button.paste').click();
                    await wait(() => card().querySelector('.paste-box'));
                }}
                const area = card().querySelector('.paste-box');
                area.value = {text:?};
                area.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
            }})()"
        ))?;
        Ok(())
    }

    /// Text of the first element matching `selector`, or its value for form fields.
    pub fn text(&self, selector: &str) -> Result<String, Error> {
        let value = self.eval(&format!(
            "(() => {{
                const element = document.querySelector({selector:?});
                if (!element) return null;
                // Inputs show their value; buttons have an empty one, so their text.
                return element instanceof HTMLButtonElement
                    ? element.textContent
                    : (element.value ?? element.textContent);
            }})()"
        ))?;
        Ok(value.as_str().unwrap_or_default().to_owned())
    }

    /// Type a value into the input labelled `label` and let the page see the change.
    pub fn fill(&self, label: &str, value: &str) -> Result<(), Error> {
        self.eval(&format!(
            "(() => {{
                const label = [...document.querySelectorAll('.form label')]
                    .find(label => label.firstChild.textContent.trim() === {label:?});
                const input = label.querySelector('input');
                input.value = {value:?};
                input.dispatchEvent(new Event('change', {{ bubbles: true }}));
            }})()"
        ))?;
        Ok(())
    }

    /// The value of the input labelled `label`.
    pub fn value(&self, label: &str) -> Result<String, Error> {
        let value = self.eval(&format!(
            "[...document.querySelectorAll('.form label')]
                .find(label => label.firstChild.textContent.trim() === {label:?})
                .querySelector('input').value"
        ))?;
        Ok(value.as_str().unwrap_or_default().to_owned())
    }

    /// Whether `selector` matches anything in the page.
    pub fn exists(&self, selector: &str) -> Result<bool, Error> {
        Ok(self
            .eval(&format!("document.querySelector({selector:?}) !== null"))?
            .as_bool()
            .unwrap_or(false))
    }

    /// How many elements match `selector`.
    pub fn count(&self, selector: &str) -> Result<usize, Error> {
        Ok(self
            .eval(&format!("document.querySelectorAll({selector:?}).length"))?
            .as_u64()
            .map_or(0, |count| count as usize))
    }

    /// Click the first element matching `selector`.
    pub fn click(&self, selector: &str) -> Result<(), Error> {
        self.eval(&format!(
            "document.querySelector({selector:?}).dispatchEvent(new MouseEvent('click', {{ bubbles: true }}))"
        ))?;
        Ok(())
    }

    /// Press Plan and wait for the new guide (the page numbers each plan).
    pub fn plan(&self) -> Result<Guide, Error> {
        self.replanned_after("document.querySelector('button.plan').click()")
    }

    /// Skip a quest with its Skip button in the steps: on the skipped list, waiting for Plan.
    pub fn skip(&self, quest: u32) -> Result<(), Error> {
        self.tab("Steps & map")?;
        let button = format!("document.querySelector('button.skip[data-quest=\"{quest}\"]')");
        self.eval(&format!("{button}.click()"))?;
        self.wait_for(&format!(
            "() => {button}?.classList.contains('skipped') === true"
        ))
    }

    /// Open a tab: "Plan", "Guide" or "Steps & map".
    pub fn tab(&self, name: &str) -> Result<(), Error> {
        self.eval(&format!(
            "[...document.querySelectorAll('.tabs button')].find(b => b.textContent === {name:?}).click()"
        ))?;
        self.wait_for(&format!(
            "() => document.querySelector('.tabs button[aria-current]')?.textContent === {name:?}"
        ))?;
        if name == "Steps & map" {
            self.wait_for("() => document.querySelector('.steps-view') !== null")?;
        }
        Ok(())
    }

    /// The tab shown.
    pub fn current_tab(&self) -> Result<String, Error> {
        Ok(self
            .eval("document.querySelector('.tabs button[aria-current]')?.textContent ?? ''")?
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    /// The guide strings for the game, as the Guide tab's copy buttons give them: (the button's
    /// label, the string copied). The clipboard is caught in the page.
    pub fn guide_strings(&self) -> Result<Vec<(String, String)>, Error> {
        let value = self.eval(
            "(async () => {
                const caught = [];
                const clipboard = navigator.clipboard;
                const original = clipboard.writeText;
                clipboard.writeText = text => { caught.push(text); return Promise.resolve(); };
                const buttons = [...document.querySelectorAll('.guide-card button.copy')];
                const labels = buttons.map(button => button.getAttribute('aria-label'));
                buttons.forEach(button => button.click());
                clipboard.writeText = original;
                return labels.map((label, index) => [label, caught[index] ?? '']);
            })()",
        )?;
        Ok(value
            .as_array()
            .map(|pairs| {
                pairs
                    .iter()
                    .map(|pair| {
                        let text =
                            |index: usize| pair[index].as_str().unwrap_or_default().to_owned();
                        (text(0), text(1))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// What "Copy report" copies (the clipboard caught in the page), and the button's label
    /// right after.
    pub fn report(&self) -> Result<(String, String), Error> {
        let value = self.eval(
            "(async () => {
                const caught = [];
                const clipboard = navigator.clipboard;
                const original = clipboard.writeText;
                clipboard.writeText = text => { caught.push(text); return Promise.resolve(); };
                const button = document.querySelector('.about button.report');
                button.click();
                await new Promise(resolve => setTimeout(resolve, 50));
                clipboard.writeText = original;
                return [caught[0] ?? '', button.textContent];
            })()",
        )?;
        let text = |index: usize| value[index].as_str().unwrap_or_default().to_owned();
        Ok((text(0), text(1)))
    }

    /// Take a quest off the skipped list. Re-plans only when a guide is showing.
    pub fn unskip(&self, quest: u32) -> Result<(), Error> {
        self.eval(&format!(
            "document.querySelector('.skipped .pills li[data-quest=\"{quest}\"] button.unskip').click()"
        ))?;
        Ok(())
    }

    /// Type into the Skipped quests' search box and return the quests it lists, each as
    /// `{quest, name, guide, wowhead}`: its id, its name, whether it is tagged as in the guide,
    /// and its Wowhead link.
    pub fn search_skip(&self, text: &str) -> Result<Vec<Value>, Error> {
        let value = self.eval(&format!(
            "(async () => {{
                const input = document.querySelector('.skip-search input');
                input.focus();
                input.dispatchEvent(new FocusEvent('focus'));
                input.value = {text:?};
                input.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
                await new Promise(resolve => setTimeout(resolve, 150));
                return [...document.querySelectorAll('.skip-matches li.match')].map(row => ({{
                    quest: Number(row.dataset.quest),
                    name: row.querySelector('.match-name').textContent,
                    guide: row.querySelector('.in-guide') !== null,
                    wowhead: row.querySelector('a.wowhead').href,
                }}));
            }})()"
        ))?;
        Ok(value.as_array().cloned().unwrap_or_default())
    }

    /// Press a key in the Skipped quests' search box: "Enter", "ArrowDown", "Escape".
    pub fn search_key(&self, key: &str) -> Result<(), Error> {
        self.eval(&format!(
            "document.querySelector('.skip-search input')
                .dispatchEvent(new KeyboardEvent('keydown', {{ key: {key:?}, bubbles: true }}))"
        ))?;
        Ok(())
    }

    /// Type into the Steps & map search box and return the quests it lists, each as
    /// `{quest, name, steps}`: its id, its name, and its steps as `[number, verb]` ("Accept",
    /// "Do", "Turn in").
    pub fn search_steps(&self, text: &str) -> Result<Vec<Value>, Error> {
        let value = self.eval(&format!(
            "(async () => {{
                const input = document.querySelector('.steps-search input');
                input.focus();
                input.dispatchEvent(new FocusEvent('focus'));
                input.value = {text:?};
                input.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
                await new Promise(resolve => setTimeout(resolve, 150));
                return [...document.querySelectorAll('.step-matches li.match')].map(row => ({{
                    quest: Number(row.dataset.quest),
                    name: row.querySelector('.match-name').textContent,
                    steps: [...row.querySelectorAll('button.match-step')].map(step => [
                        Number(step.dataset.step),
                        step.firstChild.textContent.trim(),
                    ]),
                }}));
            }})()"
        ))?;
        Ok(value.as_array().cloned().unwrap_or_default())
    }

    /// Press a key in the Steps & map search box: "Enter", "ArrowDown", "Escape".
    pub fn steps_search_key(&self, key: &str) -> Result<(), Error> {
        self.eval(&format!(
            "document.querySelector('.steps-search input')
                .dispatchEvent(new KeyboardEvent('keydown', {{ key: {key:?}, bubbles: true, cancelable: true }}))"
        ))?;
        Ok(())
    }

    /// The quests on the skipped list.
    pub fn skipped(&self) -> Result<Vec<u32>, Error> {
        let value = self.eval(
            "[...document.querySelectorAll('.skipped .pills li')].map(item => Number(item.dataset.quest))",
        )?;
        Ok(value
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_u64().and_then(|id| u32::try_from(id).ok()))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Load the page again: what the browser keeps comes back (Reset clears it).
    pub fn reload(&self) -> Result<(), Error> {
        self.tab.reload(false, None)?.wait_until_navigated()?;
        self.wait_for(LOADED)
    }

    /// Change the guide the browser keeps as if another version of the page had planned it
    /// (its stamp's sources hash, `kept.rs`), and with `unreadable` as if that version's guide
    /// had another shape (its `output` key renamed). Takes effect at the next load.
    pub fn age_kept_guide(&self, unreadable: bool) -> Result<(), Error> {
        self.eval(&format!(
            "(async () => {{
                const request = (made) => new Promise((resolve, reject) => {{
                    const asked = made();
                    asked.onsuccess = () => resolve(asked.result);
                    asked.onerror = () => reject(asked.error);
                }});
                const database = await request(() => indexedDB.open('wowguidemaker', 1));
                const store = () => database.transaction('kept', 'readwrite').objectStore('kept');
                const bytes = await request(() => store().get('guide'));
                const find = (text) => {{
                    const pattern = [0x60 + text.length, ...[...text].map(c => c.charCodeAt(0))];
                    return bytes.findIndex((_, at) => pattern.every((byte, i) => bytes[at + i] === byte));
                }};
                // The stamp's \"id\": a short text string, its characters all zeros.
                const id = find('id') + 3;
                bytes.fill(0x30, id + 1, id + 1 + bytes[id] - 0x60);
                if ({unreadable}) bytes[find('output') + 6] = 0x78;
                await request(() => store().put(bytes, 'guide'));
                database.close();
            }})()"
        ))?;
        Ok(())
    }

    /// Run `action` (JavaScript), wait for the next guide and read it: its name and summary
    /// from the Guide tab, its steps from Steps & map (opened to read them), and the tab the
    /// page opened for it; then back to the tab that was shown before.
    fn replanned_after(&self, action: &str) -> Result<Guide, Error> {
        let before = self
            .eval("Number(document.querySelector('main').dataset.plan ?? 0)")?
            .as_u64()
            .unwrap_or(0);
        let shown = self.current_tab()?;
        self.eval(action)?;
        self.wait_for(&format!(
            "() => Number(document.querySelector('main').dataset.plan ?? 0) > {before}"
        ))?;
        let opened = self.current_tab()?;
        self.tab("Steps & map")?;
        let value = self.eval(
            "({
                title: document.querySelector('.guide-tab .result-head h2').textContent,
                summary: document.querySelector('.guide-tab').dataset.summary,
                steps: [...document.querySelectorAll('li.step')].map(step => ({
                    text: step.querySelector('.text').textContent,
                    place: step.querySelector('.place').textContent,
                    time: step.querySelector('.time').textContent,
                    quest: Number(step.querySelector('button.skip')?.dataset.quest ?? 0),
                    tags: [...step.querySelectorAll('.tag')].map(tag => tag.textContent),
                })),
            })",
        )?;
        if !shown.is_empty() && shown != "Steps & map" {
            self.tab(&shown)?;
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        Ok(Guide {
            title: text(&value["title"]),
            opened,
            summary: text(&value["summary"]),
            steps: value["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .map(|step| Step {
                            text: text(&step["text"]),
                            place: text(&step["place"]),
                            time: text(&step["time"]),
                            quest: step["quest"]
                                .as_u64()
                                .and_then(|id| u32::try_from(id).ok())
                                .filter(|id| *id != 0),
                            tags: step["tags"]
                                .as_array()
                                .map(|tags| tags.iter().map(text).collect())
                                .unwrap_or_default(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// Press the Files panel's download buttons and return each file: (name, bytes). Downloads
    /// are caught in the page, not saved.
    pub fn downloads(&self) -> Result<Vec<(String, Vec<u8>)>, Error> {
        self.downloads_of(".files .downloads button")
    }

    /// The Share panel's link, as Copy link copies it (the clipboard caught in the page), and
    /// the button's label right after.
    pub fn share_link(&self) -> Result<(String, String), Error> {
        let value = self.eval(
            "(async () => {
                const caught = [];
                const clipboard = navigator.clipboard;
                const original = clipboard.writeText;
                clipboard.writeText = text => { caught.push(text); return Promise.resolve(); };
                const button = document.querySelector('.share button.copy-link');
                button.click();
                await new Promise(resolve => setTimeout(resolve, 50));
                clipboard.writeText = original;
                return [caught[0] ?? '', button.textContent];
            })()",
        )?;
        let text = |index: usize| value[index].as_str().unwrap_or_default().to_owned();
        Ok((text(0), text(1)))
    }

    /// The Share panel's text file: (name, text).
    pub fn share_file(&self) -> Result<(String, String), Error> {
        let mut files = self.downloads_of(".share button.share-file")?;
        let (name, bytes) = files.pop().ok_or("no text file")?;
        Ok((name, String::from_utf8(bytes)?))
    }

    /// Open a shared guide with the header's Open shared: `text` pasted in its box, or as the
    /// text file picked (`as_file`).
    pub fn open_shared(&self, text: &str, as_file: bool) -> Result<(), Error> {
        self.eval(&format!(
            "(async () => {{
                if (!document.querySelector('.open-box')) {{
                    document.querySelector('.about button.open-shared').click();
                    await new Promise(resolve => setTimeout(resolve, 50));
                }}
                if ({as_file}) {{
                    const input = document.querySelector('.open-box input[type=file]');
                    const files = new DataTransfer();
                    files.items.add(new File([{text:?}], 'shared.txt', {{ type: 'text/plain' }}));
                    input.files = files.files;
                    input.dispatchEvent(new Event('change', {{ bubbles: true }}));
                }} else {{
                    const area = document.querySelector('.open-box textarea');
                    area.value = {text:?};
                    area.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
                    await new Promise(resolve => setTimeout(resolve, 50));
                    document.querySelector('.open-box button.open-now').click();
                }}
            }})()"
        ))?;
        Ok(())
    }

    /// Wait for a guide newer than plan number `before` (`main`'s `data-plan`).
    pub fn wait_for_plan_after(&self, before: u64) -> Result<(), Error> {
        self.wait_for(&format!(
            "() => Number(document.querySelector('main').dataset.plan ?? 0) > {before}"
        ))
    }

    /// The number of the guide shown (`main`'s `data-plan`), 0 before any.
    pub fn plan_number(&self) -> Result<u64, Error> {
        Ok(self
            .eval("Number(document.querySelector('main').dataset.plan ?? 0)")?
            .as_u64()
            .unwrap_or(0))
    }

    /// Press `selector`'s buttons and return the files they download: (name, bytes).
    fn downloads_of(&self, selector: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
        let value = self.eval(&format!(
            "(async () => {{
                const caught = [];
                const original = HTMLAnchorElement.prototype.click;
                HTMLAnchorElement.prototype.click = function () {{
                    caught.push({{ name: this.download, href: this.href }});
                }};
                [...document.querySelectorAll({selector:?})].forEach(b => b.click());
                HTMLAnchorElement.prototype.click = original;
                const files = [];
                for (const file of caught) {{
                    const bytes = new Uint8Array(await (await fetch(file.href)).arrayBuffer());
                    files.push({{ name: file.name, bytes: Array.from(bytes) }});
                }}
                return files;
            }})()"
        ))?;
        Ok(value
            .as_array()
            .map(|files| {
                files
                    .iter()
                    .map(|file| {
                        let bytes = file["bytes"]
                            .as_array()
                            .map(|bytes| {
                                bytes
                                    .iter()
                                    .filter_map(|byte| byte.as_u64().map(|b| b as u8))
                                    .collect()
                            })
                            .unwrap_or_default();
                        (file["name"].as_str().unwrap_or_default().to_owned(), bytes)
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// A planned guide as the page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Guide {
    pub title: String,
    /// The tab the page showed once it was planned.
    pub opened: String,
    pub summary: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub text: String,
    pub place: String,
    pub time: String,
    /// The step's quest, from its Skip button.
    pub quest: Option<u32>,
    /// Its tags' text: a dungeon's name, a class's.
    pub tags: Vec<String>,
}
