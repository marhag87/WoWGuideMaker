//! What the page keeps in the browser between visits (the player: "Keep both the pasted
//! characters, planned guide and steps & map in browser storage"): the settings, the pasted
//! characters, the tab and step you were at and the parts copied, in `localStorage`; the guide
//! itself, several megabytes for a long one (more than `localStorage` holds), in IndexedDB.
//!
//! The guide is stamped with the page's version ([`Stamp`]): one planned with another version
//! is shown marked, with Plan again ("Make it clear that data is old if there is a new version
//! loaded"), or, when this version can't read it, only the stamp is left to say so. Reset
//! ([`forget`]) clears it all.

use std::collections::BTreeSet;
use std::rc::Rc;

use gloo::storage::LocalStorage;
use gloo::storage::Storage;
use js_sys::Promise;
use js_sys::Uint8Array;
use model::QuestId;
use serde::Deserialize;
use serde::Serialize;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;
use web::planning::BUILD;
use web::planning::Form;
use web::planning::Output;
use web::planning::RELEASE;
use web_sys::IdbDatabase;
use web_sys::IdbRequest;
use web_sys::IdbTransactionMode;

use crate::inputs::Character;

/// The skipped quests (the oldest key, kept as it was).
const SKIP: &str = "wgm.skip";
/// The form and whether the target level was set by hand.
const SETTINGS: &str = "wgm.settings";
/// The pasted character strings, the main first.
const CHARACTERS: &str = "wgm.characters";
/// The tab open: `plan`, `guide` or `steps`.
const VIEW: &str = "wgm.view";
/// The step last picked in Steps & map.
const STEP: &str = "wgm.step";
/// The guide strings copied, by index into `Output::game`.
const COPIED: &str = "wgm.copied";
/// Every key the page keeps starts with one of these (the map's zoom, `map.rs`, with the
/// second).
const PREFIXES: [&str; 2] = ["wgm.", "wowguidemaker."];

/// The IndexedDB database, its one store, and the guide's key in it.
const DATABASE: &str = "wowguidemaker";
const STORE: &str = "kept";
const GUIDE: &str = "guide";

/// The sources the page was built from: a page built from other ones may plan differently.
const BUILD_ID: &str = env!("WGM_BUILD_ID");

/// Skipped quests from earlier visits. Storage can be missing or blocked: then none.
pub fn load_skips() -> BTreeSet<QuestId> {
    LocalStorage::get::<Vec<u32>>(SKIP)
        .map(|ids| ids.into_iter().map(QuestId).collect())
        .unwrap_or_default()
}

pub fn save_skips(skip: &BTreeSet<QuestId>) {
    let ids: Vec<u32> = skip.iter().map(|id| id.0).collect();
    let _ = LocalStorage::set(SKIP, ids);
}

#[derive(Serialize, Deserialize)]
struct Settings {
    form: Form,
    target_edited: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Pasted {
    main: Option<String>,
    others: Vec<Option<String>>,
}

/// What the page had at the last visit, but the guide (IndexedDB is read later, see
/// [`load_guide`]). Anything missing, or that this version can't read, is as on a first visit.
pub struct Restored {
    pub form: Form,
    pub target_edited: bool,
    pub main: Character,
    /// One per `form.others`.
    pub others: Vec<Character>,
    /// `plan`, `guide` or `steps`.
    pub view: Option<String>,
    pub step: usize,
    pub copied: BTreeSet<usize>,
}

pub fn restore() -> Restored {
    let settings = LocalStorage::get::<Settings>(SETTINGS).ok();
    let pasted = LocalStorage::get::<Pasted>(CHARACTERS).unwrap_or_default();
    let read = |text: Option<&String>| text.map_or(Character::None, |text| Character::read(text));
    let (mut form, target_edited) = settings.map_or_else(
        || (Form::new(BTreeSet::new()), false),
        |settings| (settings.form, settings.target_edited),
    );
    form.skip = load_skips();
    let others = (0..form.others.len())
        .map(|index| read(pasted.others.get(index).and_then(Option::as_ref)))
        .collect();
    Restored {
        main: read(pasted.main.as_ref()),
        others,
        form,
        target_edited,
        view: LocalStorage::get(VIEW).ok(),
        step: LocalStorage::get(STEP).unwrap_or(1),
        copied: LocalStorage::get(COPIED).unwrap_or_default(),
    }
}

pub fn save_settings(form: &Form, target_edited: bool) {
    let settings = Settings {
        form: form.clone(),
        target_edited,
    };
    let _ = LocalStorage::set(SETTINGS, settings);
}

pub fn save_characters(main: &Character, others: &[Character]) {
    let text = |character: &Character| character.text().map(str::to_owned);
    let pasted = Pasted {
        main: text(main),
        others: others.iter().map(text).collect(),
    };
    let _ = LocalStorage::set(CHARACTERS, pasted);
}

pub fn save_view(view: &str) {
    let _ = LocalStorage::set(VIEW, view);
}

pub fn save_step(step: usize) {
    let _ = LocalStorage::set(STEP, step);
}

pub fn save_copied(copied: &BTreeSet<usize>) {
    let _ = LocalStorage::set(COPIED, copied);
}

/// Which version of the page planned a guide, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    /// The commit (`BUILD`), shown.
    pub build: String,
    /// The release it was served as, if any.
    pub release: Option<String>,
    /// The sources' hash (`WGM_BUILD_ID`): it tells builds of a commit with changes apart.
    pub id: String,
    /// Milliseconds since 1970.
    pub saved: f64,
}

impl Stamp {
    /// This page, now.
    pub fn now() -> Self {
        Self {
            build: BUILD.to_owned(),
            release: RELEASE.map(str::to_owned),
            id: BUILD_ID.to_owned(),
            saved: js_sys::Date::now(),
        }
    }

    /// Planned with this version of the page.
    pub fn is_current(&self) -> bool {
        self.release.as_deref() == RELEASE && self.id == BUILD_ID
    }

    /// "db7072f · 1 Dec 21:40", in the browser's time zone.
    pub fn describe(&self) -> String {
        let date = js_sys::Date::new(&JsValue::from_f64(self.saved));
        describe(
            &self.build,
            date.get_date(),
            date.get_month(),
            date.get_hours(),
            date.get_minutes(),
        )
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// [`Stamp::describe`]: `month` from 0, as JavaScript counts them.
fn describe(build: &str, day: u32, month: u32, hours: u32, minutes: u32) -> String {
    let month = MONTHS.get(month as usize).copied().unwrap_or("?");
    format!("{build} · {day} {month} {hours}:{minutes:02}")
}

/// A guide kept from another version of the page, for the notice under the header.
#[derive(Debug, Clone, PartialEq)]
pub struct Old {
    pub stamp: Stamp,
    /// This version could read it, and shows it; else only the stamp is left.
    pub readable: bool,
}

/// The guide from the last visit.
pub enum Kept {
    None,
    Guide(Stamp, Rc<Output>),
    /// Planned with a version whose guide this one can't read.
    Unreadable(Stamp),
}

#[derive(Serialize)]
struct KeptOut<'a> {
    stamp: Stamp,
    output: &'a Output,
}

#[derive(Deserialize)]
struct KeptIn {
    stamp: Stamp,
    output: Output,
}

/// [`KeptIn`] without the guide, for when it no longer reads.
#[derive(Deserialize)]
struct StampOnly {
    stamp: Stamp,
}

fn decode(bytes: &[u8]) -> Kept {
    if let Ok(kept) = ciborium::from_reader::<KeptIn, _>(bytes) {
        Kept::Guide(kept.stamp, Rc::new(kept.output))
    } else if let Ok(kept) = ciborium::from_reader::<StampOnly, _>(bytes) {
        Kept::Unreadable(kept.stamp)
    } else {
        Kept::None
    }
}

/// Keep a guide just planned, stamped with this page.
pub fn save_guide(output: &Output) {
    let mut bytes = Vec::new();
    let kept = KeptOut {
        stamp: Stamp::now(),
        output,
    };
    if ciborium::into_writer(&kept, &mut bytes).is_err() {
        return;
    }
    yew::platform::spawn_local(async move {
        if let Err(error) = put(&bytes).await {
            gloo::console::warn!("couldn't keep the guide:", error);
        }
    });
}

/// The guide kept at the last visit, if any.
pub async fn load_guide() -> Kept {
    match get().await {
        Ok(Some(bytes)) => decode(&bytes),
        Ok(None) => Kept::None,
        Err(error) => {
            gloo::console::warn!("couldn't read the kept guide:", error);
            Kept::None
        }
    }
}

/// Reset: everything the page keeps, gone.
pub fn forget() {
    if let Ok(storage) = web_sys::window()
        .ok_or(JsValue::NULL)
        .and_then(|window| window.local_storage())
        && let Some(storage) = storage
    {
        let count = storage.length().unwrap_or(0);
        let keys: Vec<String> = (0..count)
            .filter_map(|index| storage.key(index).ok().flatten())
            .filter(|key| PREFIXES.iter().any(|prefix| key.starts_with(prefix)))
            .collect();
        for key in keys {
            let _ = storage.remove_item(&key);
        }
    }
    yew::platform::spawn_local(async {
        if let Err(error) = delete().await {
            gloo::console::warn!("couldn't forget the guide:", error);
        }
    });
}

/// An IndexedDB request's result, once it succeeds.
async fn finished(request: &IdbRequest) -> Result<JsValue, JsValue> {
    let promise = Promise::new(&mut |resolve, reject| {
        let target = request.clone();
        // One of the two is never called and stays allocated: a few bytes a request.
        let success = Closure::once_into_js(move || {
            let result = target.result().unwrap_or(JsValue::UNDEFINED);
            let _ = resolve.call1(&JsValue::UNDEFINED, &result);
        });
        let failure = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("request failed"));
        });
        request.set_onsuccess(Some(success.unchecked_ref()));
        request.set_onerror(Some(failure.unchecked_ref()));
    });
    JsFuture::from(promise).await
}

async fn open() -> Result<IdbDatabase, JsValue> {
    let factory = web_sys::window()
        .ok_or(JsValue::NULL)?
        .indexed_db()?
        .ok_or_else(|| JsValue::from_str("no IndexedDB"))?;
    let request = factory.open_with_u32(DATABASE, 1)?;
    let upgrading = request.clone();
    let upgrade = Closure::once_into_js(move || {
        if let Ok(database) = upgrading.result() {
            let database: IdbDatabase = database.unchecked_into();
            let _ = database.create_object_store(STORE);
        }
    });
    request.set_onupgradeneeded(Some(upgrade.unchecked_ref()));
    Ok(finished(&request).await?.unchecked_into())
}

async fn put(bytes: &[u8]) -> Result<(), JsValue> {
    let database = open().await?;
    let store = database
        .transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)?
        .object_store(STORE)?;
    let value = Uint8Array::from(bytes);
    let done = finished(&store.put_with_key(&value, &JsValue::from_str(GUIDE))?).await;
    database.close();
    done.map(|_| ())
}

async fn get() -> Result<Option<Vec<u8>>, JsValue> {
    let database = open().await?;
    let store = database.transaction_with_str(STORE)?.object_store(STORE)?;
    let found = finished(&store.get(&JsValue::from_str(GUIDE))?).await;
    database.close();
    let found = found?;
    Ok(found.dyn_ref::<Uint8Array>().map(|bytes| bytes.to_vec()))
}

async fn delete() -> Result<(), JsValue> {
    let database = open().await?;
    let store = database
        .transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)?
        .object_store(STORE)?;
    let done = finished(&store.delete(&JsValue::from_str(GUIDE))?).await;
    database.close();
    done.map(|_| ())
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    #[test]
    fn stamps_read_as_commit_and_time() {
        assert_eq!(describe("db7072f", 1, 11, 21, 40), "db7072f · 1 Dec 21:40");
        assert_eq!(describe("a1cf869+", 30, 10, 9, 5), "a1cf869+ · 30 Nov 9:05");
    }

    #[test]
    fn an_unreadable_guide_keeps_its_stamp() -> TestResult {
        let stamp = Stamp {
            build: "db7072f".to_owned(),
            release: Some("aa44b1c6aa26".to_owned()),
            id: "0123".to_owned(),
            saved: 1.0,
        };
        // A guide in a shape this version doesn't know.
        let mut bytes = Vec::new();
        #[derive(Serialize)]
        struct Later {
            stamp: Stamp,
            output: std::collections::BTreeMap<&'static str, u32>,
        }
        let later = Later {
            stamp: stamp.clone(),
            output: [("steps", 3)].into(),
        };
        ciborium::into_writer(&later, &mut bytes)?;
        assert!(matches!(decode(&bytes), Kept::Unreadable(kept) if kept == stamp));
        assert!(matches!(decode(b"not cbor"), Kept::None));
        Ok(())
    }
}
