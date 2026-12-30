//! Shared guides: what a guide was planned from and its route, packed into a share code that
//! goes in a link after the `#` (never sent to the server), or in a text file when the link is
//! too long for a message. The browser that opens it replays the route through the simulator
//! (`planning::replay`), without planning, and shows the same guide, steps and map.
//!
//! The code is CBOR of [`Shared`], Deflate-compressed, in base64url
//! (`exchange::codec::encode_url_string`). The routes and the pasted characters' completed
//! quests, its bulk, are packed as bytes: a step is a tag and its ids as varints, the quests
//! the differences between their sorted ids.

use std::collections::BTreeSet;
use std::fmt;

use model::DungeonId;
use model::FactionId;
use model::ItemId;
use model::MapId;
use model::NpcId;
use model::Position;
use model::QuestId;
use model::Snapshot;
use planner::journey::Meeting;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de::Visitor;
use sim::Step;

use crate::planning::BUILD;
use crate::planning::DATASET_HASH;
use crate::planning::Form;
use crate::planning::RELEASE;

/// The share code's format, so a code of another one is told apart rather than misread.
const FORMAT: u8 = 1;

/// The share code's key in a link's fragment: `#share=<code>`. Links made before 2026-12-05
/// may go on with `&for=2` (whose steps to open on, since dropped: the player, "Remove the step
/// option, just use everyone"), which the code ends before.
pub const SHARE_KEY: &str = "share";

/// Discord's limit on a message's length: a longer link is better sent as the text file.
pub const MESSAGE_LIMIT: usize = 2000;

/// The shortest a share code alone is taken for one: the shortest real ones are hundreds of
/// characters, so a few words pasted are not.
const BARE_CODE: usize = 32;

/// A guide to share: the page that planned it, what it was planned from, and its route.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared {
    /// The page's commit (`BUILD`), its release, and its worker's dataset (`DATASET_HASH`):
    /// another page replays the route too, but its times may differ.
    pub build: String,
    pub release: Option<String>,
    pub dataset: String,
    pub form: Form,
    /// The pasted characters it was planned from, the main first, as the worker had them
    /// (`None` for one not pasted), without what planning doesn't read ([`stripped`]).
    pub pasted: Vec<Option<Snapshot>>,
    pub route: Route,
}

/// A planned route.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// Everyone together from the start, or from where the pasted characters are.
    Together(Vec<Step>),
    /// A group that started apart (`planner::journey`): each alone, then together from the
    /// meeting, with the meetings tried.
    Apart {
        alone: Vec<Vec<Step>>,
        together: Vec<Step>,
        meeting: Meeting,
        tried: Vec<Meeting>,
    },
}

/// Why a share code can't be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareError {
    /// Cut short or changed on the way.
    Damaged,
    /// Made by a version of the page with another format.
    Format(u8),
}

impl fmt::Display for ShareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShareError::Damaged => f.write_str("it is damaged or cut short"),
            ShareError::Format(format) => write!(
                f,
                "it is in another format ({format}): open it with the version of the page \
                 that made it"
            ),
        }
    }
}

impl Shared {
    /// A guide this page planned, from `form` and the characters pasted (`pasted`, the main
    /// first, as the worker had them).
    pub fn new(form: &Form, pasted: &[Option<&Snapshot>], route: Route) -> Self {
        Self {
            build: BUILD.to_owned(),
            release: RELEASE.map(str::to_owned),
            dataset: DATASET_HASH.to_owned(),
            form: form.clone(),
            pasted: pasted
                .iter()
                .map(|snapshot| snapshot.map(stripped))
                .collect(),
            route,
        }
    }

    /// Who it is for and how far, to ask before opening it: "Bertram Greenfall (Undead
    /// Paladin, level 28) and Undead Mage, to level 36".
    pub fn describe(&self) -> String {
        let form = &self.form;
        let classes = std::iter::once((form.race, form.class))
            .chain(form.others.iter().map(|other| (other.race, other.class)));
        let who: Vec<String> = classes
            .enumerate()
            .map(
                |(index, (race, class))| match self.pasted.get(index).and_then(Option::as_ref) {
                    Some(snapshot) => format!(
                        "{} ({} {}, level {})",
                        snapshot.character,
                        snapshot.race.unwrap_or(race).name(),
                        snapshot.class.unwrap_or(class).name(),
                        snapshot.level.max(1)
                    ),
                    None => format!("{} {}", race.name(), class.name()),
                },
            )
            .collect();
        let who = match who.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        if form.dungeons_goal() {
            match form.dungeons_now.len() {
                1 => format!("{who}, a dungeon"),
                count => format!("{who}, {count} dungeons"),
            }
        } else {
            format!("{who}, to level {}", form.target_level)
        }
    }

    /// Planned with this version of the page and its dataset: the replay gives the same times.
    pub fn same_version(&self) -> bool {
        self.build == BUILD && self.release.as_deref() == RELEASE && self.dataset == DATASET_HASH
    }

    /// The share code.
    pub fn encode(&self) -> String {
        let pack = |steps: &[Step]| Packed(pack_steps(steps));
        let wire = Wire {
            format: FORMAT,
            build: self.build.clone(),
            release: self.release.clone(),
            dataset: self.dataset.clone(),
            form: self.form.clone(),
            characters: self
                .pasted
                .iter()
                .map(|snapshot| {
                    snapshot.as_ref().map(|snapshot| WireCharacter {
                        snapshot: Snapshot {
                            completed: BTreeSet::new(),
                            ..snapshot.clone()
                        },
                        completed: Packed(pack_quests(&snapshot.completed)),
                    })
                })
                .collect(),
            route: match &self.route {
                Route::Together(steps) => WireRoute::Together(pack(steps)),
                Route::Apart {
                    alone,
                    together,
                    meeting,
                    tried,
                } => WireRoute::Apart {
                    alone: alone.iter().map(|steps| pack(steps)).collect(),
                    together: pack(together),
                    meeting: meeting.clone(),
                    tried: tried.clone(),
                },
            },
        };
        let mut bytes = Vec::new();
        // Writing to a Vec can't fail.
        let _ = ciborium::into_writer(&wire, &mut bytes);
        exchange::codec::encode_url_string(&bytes)
    }

    /// A share code read back.
    pub fn decode(code: &str) -> Result<Self, ShareError> {
        let bytes = exchange::codec::decode_url_string(code).ok_or(ShareError::Damaged)?;
        let probe: Probe =
            ciborium::from_reader(bytes.as_slice()).map_err(|_| ShareError::Damaged)?;
        if probe.format != FORMAT {
            return Err(ShareError::Format(probe.format));
        }
        let wire: Wire =
            ciborium::from_reader(bytes.as_slice()).map_err(|_| ShareError::Damaged)?;
        let unpack = |packed: &Packed| unpack_steps(&packed.0).ok_or(ShareError::Damaged);
        let pasted = wire
            .characters
            .into_iter()
            .map(|character| {
                character
                    .map(|character| {
                        Ok(Snapshot {
                            completed: unpack_quests(&character.completed.0)
                                .ok_or(ShareError::Damaged)?,
                            ..character.snapshot
                        })
                    })
                    .transpose()
            })
            .collect::<Result<_, ShareError>>()?;
        let route = match wire.route {
            WireRoute::Together(steps) => Route::Together(unpack(&steps)?),
            WireRoute::Apart {
                alone,
                together,
                meeting,
                tried,
            } => Route::Apart {
                alone: alone.iter().map(unpack).collect::<Result<_, _>>()?,
                together: unpack(&together)?,
                meeting,
                tried,
            },
        };
        Ok(Self {
            build: wire.build,
            release: wire.release,
            dataset: wire.dataset,
            form: wire.form,
            pasted,
            route,
        })
    }
}

/// A link to the page at `page` (its fragment replaced) that opens the guide of `code`.
pub fn link(page: &str, code: &str) -> String {
    let page = page.split('#').next().unwrap_or(page);
    format!("{page}#{SHARE_KEY}={code}")
}

fn in_code(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// The share code in `text`, if there is one: a link, its fragment, a text file holding one,
/// or the code alone.
pub fn find(text: &str) -> Option<String> {
    let key = format!("{SHARE_KEY}=");
    let code: String = match text.find(&key) {
        Some(at) => text[at + key.len()..]
            .chars()
            .take_while(|c| in_code(*c))
            .collect(),
        // The code alone, perhaps wrapped.
        None => {
            let code: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            if code.len() < BARE_CODE || !code.chars().all(in_code) {
                return None;
            }
            code
        }
    };
    (!code.is_empty()).then_some(code)
}

/// A pasted character as a share code carries it: what planning reads (race, class, level and
/// XP, where it is and its hearthstone, quests done and in the log, flight paths, what it has
/// that the plan counts on), its name without the realm, and the addon that made it (the card
/// warns of an old one). Not its event log, its money, nor where RestedXP had it. The worker
/// has the characters as planning reads them (`sim::resolved`): OpenMap's flight points by id,
/// and of the bags only the few items that count.
pub fn stripped(snapshot: &Snapshot) -> Snapshot {
    let name = snapshot
        .character
        .rsplit_once('/')
        .map_or(snapshot.character.as_str(), |(_, name)| name);
    Snapshot {
        character: name.to_owned(),
        time: 0,
        build: String::new(),
        race: snapshot.race,
        class: snapshot.class,
        faction: snapshot.faction,
        level: snapshot.level,
        xp: snapshot.xp,
        xp_max: snapshot.xp_max,
        rested: snapshot.rested,
        money: 0,
        position: snapshot.position,
        bind: snapshot.bind.clone(),
        bind_position: snapshot.bind_position,
        hearth_cooldown: snapshot.hearth_cooldown,
        completed: snapshot.completed.clone(),
        log: snapshot.log.clone(),
        flights: snapshot.flights.clone(),
        flight_names: snapshot.flight_names.clone(),
        flight_masters: snapshot.flight_masters.clone(),
        played: None,
        events: Vec::new(),
        addon: snapshot.addon.clone(),
        following: None,
        skipped: BTreeSet::new(),
        bags: snapshot.bags.clone(),
        bank: snapshot.bank.clone(),
        reputation: snapshot.reputation.clone(),
    }
}

/// The share code as CBOR: [`Shared`] with its bulk packed.
#[derive(Serialize, Deserialize)]
struct Wire {
    format: u8,
    build: String,
    release: Option<String>,
    dataset: String,
    form: Form,
    characters: Vec<Option<WireCharacter>>,
    route: WireRoute,
}

/// Only the format, read first.
#[derive(Deserialize)]
struct Probe {
    format: u8,
}

#[derive(Serialize, Deserialize)]
struct WireCharacter {
    /// Without its completed quests, which are packed.
    snapshot: Snapshot,
    completed: Packed,
}

#[derive(Serialize, Deserialize)]
enum WireRoute {
    Together(Packed),
    Apart {
        alone: Vec<Packed>,
        together: Packed,
        meeting: Meeting,
        tried: Vec<Meeting>,
    },
}

/// Packed bytes, a CBOR byte string.
struct Packed(Vec<u8>);

impl Serialize for Packed {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Packed {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Bytes;
        impl Visitor<'_> for Bytes {
            type Value = Packed;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Packed, E> {
                Ok(Packed(bytes.to_vec()))
            }
            fn visit_byte_buf<E: serde::de::Error>(self, bytes: Vec<u8>) -> Result<Packed, E> {
                Ok(Packed(bytes))
            }
        }
        deserializer.deserialize_bytes(Bytes)
    }
}

/// A step's tag in packed bytes.
mod tag {
    pub const ACCEPT: u8 = 0;
    pub const COMPLETE: u8 = 1;
    pub const TURN_IN: u8 = 2;
    pub const SET_HEARTH: u8 = 3;
    pub const HEARTH: u8 = 4;
    pub const GO_TO: u8 = 5;
    pub const ABANDON: u8 = 6;
    pub const TRAIN: u8 = 7;
    pub const FLIGHT_PATH: u8 = 8;
    pub const ALONE: u8 = 9;
    pub const DUNGEON: u8 = 10;
    pub const GRIND: u8 = 11;
    pub const FETCH: u8 = 12;
    pub const EARN: u8 = 13;
    pub const AUCTION: u8 = 14;
}

/// Steps alone within steps alone, at most: deeper is a damaged code.
const ALONE_DEPTH: usize = 2;

fn pack_steps(steps: &[Step]) -> Vec<u8> {
    let mut out = Vec::with_capacity(steps.len() * 3);
    for step in steps {
        put_step(&mut out, step);
    }
    out
}

fn put_step(out: &mut Vec<u8>, step: &Step) {
    let mut id = |tag: u8, id: u32| {
        out.push(tag);
        put_varint(out, id);
    };
    match step {
        Step::Accept(quest) => id(tag::ACCEPT, quest.0),
        Step::Complete(quest) => id(tag::COMPLETE, quest.0),
        Step::TurnIn(quest) => id(tag::TURN_IN, quest.0),
        Step::SetHearth(npc) => id(tag::SET_HEARTH, npc.0),
        Step::Hearth => out.push(tag::HEARTH),
        Step::GoTo(position) => {
            id(tag::GO_TO, u32::from(position.map.0));
            // Exactly, bit for bit: the replay must go to the very spot.
            out.extend_from_slice(&position.x.to_le_bytes());
            out.extend_from_slice(&position.y.to_le_bytes());
        }
        Step::Abandon(quest) => id(tag::ABANDON, quest.0),
        Step::Train(npc) => id(tag::TRAIN, npc.0),
        Step::FlightPath(npc) => id(tag::FLIGHT_PATH, npc.0),
        Step::Auction(npc) => id(tag::AUCTION, npc.0),
        Step::Alone(member, step) => {
            id(tag::ALONE, u32::try_from(*member).unwrap_or(u32::MAX));
            put_step(out, step);
        }
        Step::Dungeon(dungeon) => id(tag::DUNGEON, u32::from(dungeon.0)),
        Step::Grind(npc, level) => {
            id(tag::GRIND, npc.0);
            out.push(*level);
        }
        Step::Earn(npc, faction) => {
            id(tag::EARN, npc.0);
            put_varint(out, faction.0);
        }
        Step::Fetch(item) => id(tag::FETCH, item.0),
    }
}

fn unpack_steps(bytes: &[u8]) -> Option<Vec<Step>> {
    let mut reader = Reader { bytes, at: 0 };
    let mut steps = Vec::new();
    while !reader.done() {
        steps.push(reader.step(0)?);
    }
    Some(steps)
}

/// Sorted ids as the difference from the one before, each a varint: a character's completed
/// quests, mostly close together, take a byte or two each.
fn pack_quests(quests: &BTreeSet<QuestId>) -> Vec<u8> {
    let mut out = Vec::with_capacity(quests.len() * 2);
    let mut last = 0;
    for quest in quests {
        put_varint(&mut out, quest.0 - last);
        last = quest.0;
    }
    out
}

fn unpack_quests(bytes: &[u8]) -> Option<BTreeSet<QuestId>> {
    let mut reader = Reader { bytes, at: 0 };
    let mut quests = BTreeSet::new();
    let mut last: u32 = 0;
    while !reader.done() {
        last = last.checked_add(reader.varint()?)?;
        quests.insert(QuestId(last));
    }
    Some(quests)
}

/// LEB128: seven bits a byte, the lowest first, the high bit set on all but the last.
fn put_varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn done(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn varint(&mut self) -> Option<u32> {
        let mut value: u32 = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            let bits = u32::from(byte & 0x7f);
            if shift == 28 && bits > 0x0f {
                return None;
            }
            value |= bits << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn f32(&mut self) -> Option<f32> {
        let bytes = self.bytes.get(self.at..self.at + 4)?;
        self.at += 4;
        Some(f32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn step(&mut self, depth: usize) -> Option<Step> {
        let tag = self.byte()?;
        Some(match tag {
            tag::HEARTH => Step::Hearth,
            tag::ALONE => {
                let member = usize::try_from(self.varint()?).ok()?;
                if depth >= ALONE_DEPTH {
                    return None;
                }
                Step::Alone(member, Box::new(self.step(depth + 1)?))
            }
            tag::GO_TO => {
                let map = MapId(u16::try_from(self.varint()?).ok()?);
                Step::GoTo(Position::new(map, self.f32()?, self.f32()?))
            }
            tag::GRIND => Step::Grind(NpcId(self.varint()?), self.byte()?),
            tag::EARN => Step::Earn(NpcId(self.varint()?), FactionId(self.varint()?)),
            tag::DUNGEON => Step::Dungeon(DungeonId(u16::try_from(self.varint()?).ok()?)),
            _ => {
                let id = self.varint()?;
                match tag {
                    tag::ACCEPT => Step::Accept(QuestId(id)),
                    tag::COMPLETE => Step::Complete(QuestId(id)),
                    tag::TURN_IN => Step::TurnIn(QuestId(id)),
                    tag::SET_HEARTH => Step::SetHearth(NpcId(id)),
                    tag::ABANDON => Step::Abandon(QuestId(id)),
                    tag::TRAIN => Step::Train(NpcId(id)),
                    tag::FLIGHT_PATH => Step::FlightPath(NpcId(id)),
                    tag::AUCTION => Step::Auction(NpcId(id)),
                    tag::FETCH => Step::Fetch(ItemId(id)),
                    _ => return None,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use model::Class;
    use model::Race;
    use model::SnapshotQuest;
    use model::TaxiNodeId;
    use testresult::TestResult;

    use super::*;
    use crate::planning::Companion;

    fn every_step() -> Vec<Step> {
        vec![
            Step::Accept(QuestId(783)),
            Step::Complete(QuestId(90017)),
            Step::TurnIn(QuestId(4_000_000_000)),
            Step::SetHearth(NpcId(6928)),
            Step::Hearth,
            Step::GoTo(Position::new(MapId(1), -1234.567, 0.1)),
            Step::GoTo(Position::new(MapId(2991), f32::MIN_POSITIVE, -0.0)),
            Step::Abandon(QuestId(1)),
            Step::Train(NpcId(3059)),
            Step::FlightPath(NpcId(2995)),
            Step::Auction(NpcId(8673)),
            Step::Alone(1, Box::new(Step::TurnIn(QuestId(1061)))),
            Step::Alone(0, Box::new(Step::GoTo(Position::new(MapId(1), 2.5, 3.5)))),
            Step::Dungeon(DungeonId(43)),
            Step::Grind(NpcId(3100), 12),
            Step::Fetch(ItemId(9240)),
            Step::Earn(NpcId(7156), FactionId(576)),
        ]
    }

    fn character() -> Snapshot {
        Snapshot {
            character: "Argent Dawn/Bertram Greenfall".to_owned(),
            time: 1_764_900_000,
            build: "1.15.7".to_owned(),
            race: Some(Race::Undead),
            class: Some(Class::Paladin),
            level: 28,
            xp: 900,
            xp_max: 28_800,
            rested: 1200,
            money: 123_456,
            position: Some(Position::new(MapId(1), 1500.5, -2300.25)),
            bind: Some("Splintertree Post".to_owned()),
            completed: [5, 6, 7, 300, 4000, 90017]
                .into_iter()
                .map(QuestId)
                .collect(),
            log: vec![SnapshotQuest {
                id: QuestId(6441),
                title: "Satyr Horns".to_owned(),
                complete: false,
                objectives: Vec::new(),
                time_left: None,
            }],
            flights: [TaxiNodeId(23), TaxiNodeId(61)].into(),
            played: Some(86_400),
            addon: Some("1+dd3f8d07".to_owned()),
            skipped: [QuestId(90017)].into(),
            // Gahz'rilla's mallet, in the bank: the worker keeps only items that count.
            bank: [(ItemId(9240), 1)].into(),
            ..Snapshot::default()
        }
    }

    fn form() -> Form {
        let mut form = Form::new([QuestId(90017), QuestId(5621)].into());
        form.race = Race::Undead;
        form.class = Class::Paladin;
        form.others.push(Companion {
            race: Race::Undead,
            class: Class::Mage,
        });
        form.target_level = 36;
        form
    }

    #[test]
    fn a_share_code_round_trips() -> TestResult {
        let main = character();
        let together = Shared::new(&form(), &[Some(&main), None], Route::Together(every_step()));
        assert!(together.same_version());
        let code = together.encode();
        assert!(code.chars().all(in_code), "{code}");
        assert_eq!(Shared::decode(&code)?, together);

        let meeting = Meeting {
            level: 6,
            host: 1,
            place: Position::new(MapId(1), -600.0, -4200.0),
            alone: 1000.0,
            run: 200.0,
            together: 5000.0,
            danger: 3,
            dangers: vec![(NpcId(3100), 3)],
            failed: None,
        };
        let apart = Shared::new(
            &form(),
            &[None, None],
            Route::Apart {
                alone: vec![every_step(), Vec::new()],
                together: every_step(),
                meeting: meeting.clone(),
                tried: vec![meeting],
            },
        );
        assert_eq!(Shared::decode(&apart.encode())?, apart);
        Ok(())
    }

    #[test]
    fn a_shared_guide_says_whom_it_is_for() {
        let shared = Shared::new(
            &form(),
            &[Some(&character()), None],
            Route::Together(Vec::new()),
        );
        assert_eq!(
            shared.describe(),
            "Bertram Greenfall (Undead Paladin, level 28) and Undead Mage, to level 36"
        );
        let mut new = Shared::new(&form(), &[], Route::Together(Vec::new()));
        new.form.others.push(Companion {
            race: Race::Orc,
            class: Class::Rogue,
        });
        new.form.dungeons_now = BTreeSet::from([DungeonId(43)]);
        assert_eq!(
            new.describe(),
            "Undead Paladin, Undead Mage and Orc Rogue, a dungeon"
        );
        new.form.dungeons_now.insert(DungeonId(47));
        assert_eq!(
            new.describe(),
            "Undead Paladin, Undead Mage and Orc Rogue, 2 dungeons"
        );
    }

    #[test]
    fn only_what_planning_reads_is_shared() {
        let shared = Shared::new(&form(), &[Some(&character())], Route::Together(Vec::new()));
        let main = shared.pasted[0].as_ref().expect("the main");
        assert_eq!(main.character, "Bertram Greenfall", "no realm");
        assert_eq!((main.money, main.time, main.played), (0, 0, None));
        assert!(main.skipped.is_empty() && main.build.is_empty());
        assert_eq!(main.completed, character().completed);
        assert_eq!(main.log, character().log);
        assert_eq!(main.addon, character().addon);
        assert_eq!(main.bank, character().bank, "what the plan counted on");
    }

    #[test]
    fn damaged_codes_are_refused() {
        let code = Shared::new(&form(), &[], Route::Together(every_step())).encode();
        assert_eq!(
            Shared::decode(&code[..code.len() / 2]),
            Err(ShareError::Damaged)
        );
        assert_eq!(Shared::decode("hello!"), Err(ShareError::Damaged));
        // Another format.
        #[derive(Serialize)]
        struct Later {
            format: u8,
        }
        let mut bytes = Vec::new();
        let _ = ciborium::into_writer(&Later { format: 9 }, &mut bytes);
        let later = exchange::codec::encode_url_string(&bytes);
        assert_eq!(Shared::decode(&later), Err(ShareError::Format(9)));
        // Packed bytes cut short, or steps alone nested too deep.
        let packed = pack_steps(&every_step());
        assert!(unpack_steps(&packed[..packed.len() - 1]).is_none());
        assert!(
            unpack_steps(&[tag::ALONE, 0, tag::ALONE, 0, tag::ALONE, 0, tag::HEARTH]).is_none()
        );
        assert!(unpack_steps(&[99, 1]).is_none());
        assert!(unpack_quests(&[0xff, 0xff, 0xff, 0xff, 0x7f]).is_none());
    }

    #[test]
    fn links_carry_the_code() {
        let page = "https://example.r2.dev/index.html";
        let link = link(&format!("{page}#old"), "AbC-_9");
        assert_eq!(link, format!("{page}#share=AbC-_9"));
        let code = Some("AbC-_9".to_owned());
        assert_eq!(find(&link), code);
        // In a text file, a message, or the code alone.
        let file = format!("WoWGuideMaker: a shared guide. Open this link:\n{link}\n");
        assert_eq!(find(&file), code);
        let bare = "AbC-_9".repeat(6);
        assert_eq!(
            find(&format!("  {}\n{} ", &bare[..10], &bare[10..])),
            Some(bare)
        );
        assert_eq!(find("no code here!"), None);
        assert_eq!(find("hello there"), None, "a few words aren't a code");
        assert_eq!(find("https://example.r2.dev/index.html#share="), None);
        // A link made when links could say whose steps to open on.
        assert_eq!(find(&format!("{link}&for=2")), code);
    }
}
