//! The hand-made data files `wgm import` reads (`data/forever/`) still read, so a change to
//! their types can't leave them behind. Needs no dataset.

use std::fs::read_to_string;
use std::path::Path;
use std::path::PathBuf;

use testresult::TestResult;

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/forever")
        .join(file)
}

#[test]
fn hand_made_data_files_read() -> TestResult {
    let enclosures: Vec<model::Enclosure> =
        ron::from_str(&read_to_string(data("enclosures.ron"))?)?;
    assert!(!enclosures.is_empty());
    let counts: Vec<model::ObservedCount> =
        ron::from_str(&read_to_string(data("objective_counts.ron"))?)?;
    assert!(
        counts.contains(&model::ObservedCount {
            quest: model::QuestId(349),
            objective: 0,
            count: 10,
            source: model::Source::Wowhead,
        }),
        "Witch Doctor Unbagwa's Gorilla Fangs, from Wowhead's tooltip"
    );
    assert!(
        counts
            .iter()
            .filter(|observed| observed.quest == model::QuestId(216))
            .all(|observed| observed.source == model::Source::Log),
        "the game's counts are Log, left out of the file"
    );
    let drops: Vec<model::DropCorrection> =
        ron::from_str(&read_to_string(data("drop_rates.ron"))?)?;
    assert!(
        drops.iter().any(|drop| drop.item == model::ItemId(6487)
            && drop.npc == model::NpcId(3101)
            && !drop.why.is_empty()),
        "Vile Familiar Head from Vile Familiars, Wowhead's rate diluted"
    );
    assert!(
        drops
            .iter()
            .all(|drop| drop.chance > 0.0 && drop.chance <= 1.0),
        "chances in 0..=1, none 0"
    );
    let pairs: std::collections::BTreeSet<_> =
        drops.iter().map(|drop| (drop.item, drop.npc)).collect();
    assert_eq!(pairs.len(), drops.len(), "an item from an NPC once");
    let durations: Vec<model::ItemDuration> =
        ron::from_str(&read_to_string(data("item_durations.ron"))?)?;
    assert!(
        durations.contains(&model::ItemDuration {
            item: model::ItemId(9322),
            seconds: 1800.0,
            source: model::Source::ClientDb,
        }),
        "the Undamaged Venom Sac, 30 minutes"
    );
    assert!(durations.iter().all(|duration| duration.seconds > 0.0));
    let items: std::collections::BTreeSet<_> =
        durations.iter().map(|duration| duration.item).collect();
    assert_eq!(items.len(), durations.len(), "an item once");
    let world: Vec<model::WorldDrop> = ron::from_str(&read_to_string(data("world_drops.ron"))?)?;
    assert!(
        world
            .iter()
            .any(|drop| drop.item == model::ItemId(4614) && !drop.why.is_empty()),
        "the Pendant of Myzrael, from any mob of its levels"
    );
    let items: std::collections::BTreeSet<_> = world.iter().map(|drop| drop.item).collect();
    assert_eq!(items.len(), world.len(), "an item once");
    let trainers: Vec<model::TrainerLimit> = ron::from_str(&read_to_string(data("trainers.ron"))?)?;
    assert!(
        trainers.iter().any(|limit| limit.npc == model::NpcId(3154)
            && limit.name == "Jen'shan"
            && limit.level == 6),
        "Jen'shan, the Valley of Trials' hunter trainer, teaches up to level 6"
    );
    assert!(
        trainers
            .iter()
            .all(|limit| (1..60).contains(&limit.level) && !limit.why.is_empty()),
        "levels below 60, each with a why"
    );
    let npcs: std::collections::BTreeSet<_> = trainers.iter().map(|limit| limit.npc).collect();
    assert_eq!(npcs.len(), trainers.len(), "a trainer once");
    let hidden: Vec<model::HiddenQuest> =
        ron::from_str(&read_to_string(data("hidden_quests.ron"))?)?;
    assert!(
        hidden
            .iter()
            .any(|hidden| hidden.quest == model::QuestId(78150) && !hidden.why.is_empty()),
        "Friend of the Library is kept out"
    );
    let spells: Vec<model::TravelSpell> =
        ron::from_str(&read_to_string(data("travel_spells.ron"))?)?;
    assert!(
        spells
            .iter()
            .any(|spell| spell.name == "Teleport: Moonglade")
    );
    for spell in &spells {
        assert!((1..=60).contains(&spell.min_level), "{}", spell.name);
        assert!(
            spell.at.iter().all(|at| (0.0..=100.0).contains(at)),
            "{}: map percentages",
            spell.name
        );
    }
    let factions: Vec<model::TransportFaction> =
        ron::from_str(&read_to_string(data("transport_factions.ron"))?)?;
    assert!(
        factions
            .iter()
            .any(|route| route.route == "Stormwind - Auberdine"
                && route.faction == Some(model::Faction::Alliance))
    );
    let portals: Vec<model::WorldPortal> = ron::from_str(&read_to_string(data("portals.ron"))?)?;
    assert!(
        portals
            .iter()
            .any(|portal| portal.route == "Rut'theran Village - Darnassus")
    );
    for portal in &portals {
        assert!(
            [portal.from.at, portal.to.at]
                .iter()
                .flatten()
                .all(|at| (0.0..=100.0).contains(at)),
            "{}: map percentages",
            portal.route
        );
    }
    let dungeons: Vec<model::DungeonCorrection> =
        ron::from_str(&read_to_string(data("dungeons.ron"))?)?;
    assert!(
        dungeons
            .iter()
            .any(|dungeon| dungeon.name == "Wailing Caverns")
    );
    // Scarlet Monastery a wing at a time, each wing with an id of its own.
    let wings: Vec<&model::DungeonCorrection> = dungeons
        .iter()
        .filter(|dungeon| {
            dungeon
                .wing_of
                .as_ref()
                .is_some_and(|wing| wing.name == "Scarlet Monastery")
        })
        .collect();
    assert_eq!(wings.len(), 4);
    let ids: std::collections::BTreeSet<_> = dungeons.iter().map(|dungeon| dungeon.id).collect();
    assert_eq!(ids.len(), dungeons.len(), "an id each");
    for dungeon in &dungeons {
        let run = &dungeon.run;
        assert!(run.kills > 0, "{}", dungeon.name);
        assert!(
            run.mob_levels.min <= run.mob_levels.max,
            "{}: mob levels",
            dungeon.name
        );
    }
    let xp: Vec<model::XpCorrection> = ron::from_str(&read_to_string(data("quest_xp.ron"))?)?;
    assert!(
        xp.contains(&model::XpCorrection {
            quest: model::QuestId(84395),
            xp: 660,
            source: model::Source::Wowhead,
        }),
        "Undead Potatoes, a level-60 book, from Jennea Cannon's and Oran Snakewrithe's pages"
    );
    // The Lessons of Ta'zo: Wowhead's base XP, which the game rounds to 160.
    assert!(xp.contains(&model::XpCorrection {
        quest: model::QuestId(79094),
        xp: 155,
        source: model::Source::Wowhead,
    }));
    let quests: std::collections::BTreeSet<_> = xp.iter().map(|known| known.quest).collect();
    assert_eq!(quests.len(), xp.len(), "a quest once");
    assert!(xp.iter().all(|known| known.xp > 0));
    let reputations: Vec<model::Reputation> =
        ron::from_str(&read_to_string(data("reputations.ron"))?)?;
    let timbermaw = reputations
        .iter()
        .find(|reputation| reputation.faction == model::FactionId(576))
        .ok_or("Timbermaw Hold")?;
    // Hostile, 500 short of Unfriendly; Deadwood Den Watchers count.
    assert_eq!(
        model::Standing::of(timbermaw.start.value),
        model::Standing::Hostile
    );
    assert!(timbermaw.per_kill(model::NpcId(7156)) > 0);
    let doors: Vec<model::LockedDoor> = ron::from_str(&read_to_string(data("doors.ron"))?)?;
    let tunnels: Vec<&model::LockedDoor> = doors
        .iter()
        .filter(|door| {
            door.pass()
                == Some(model::Pass::Standing(
                    model::FactionId(576),
                    model::Standing::Unfriendly,
                ))
        })
        .collect();
    assert_eq!(tunnels.len(), 3, "Timbermaw Hold's three mouths");
    // The hills round Timbermaw Hold's tunnels: Felwood, Moonglade and Winterspring, each pair
    // once.
    let borders: Vec<model::ClosedBorder> = ron::from_str(&read_to_string(data("borders.ron"))?)?;
    let pairs: std::collections::BTreeSet<[u32; 2]> = borders
        .iter()
        .map(|border| {
            let [a, b] = border.zones;
            [a.0.min(b.0), a.0.max(b.0)]
        })
        .collect();
    assert_eq!(pairs.len(), borders.len(), "a pair once");
    assert!(pairs.contains(&[1448, 1450]), "Felwood and Moonglade");
    assert!(
        borders
            .iter()
            .all(|border| border.zones[0] != border.zones[1])
    );
    // Every faction a door needs is one followed.
    for door in &doors {
        if let Some(needed) = door.standing {
            assert!(
                reputations
                    .iter()
                    .any(|reputation| reputation.faction == needed.faction),
                "{}",
                door.name
            );
        }
    }
    // The addon reads the standing of every faction followed, and only those.
    let addon = read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addon/WoWGuideMaker/WoWGuideMaker.lua"),
    )?;
    let list = addon
        .lines()
        .find_map(|line| line.strip_prefix("local FACTIONS = {"))
        .and_then(|rest| rest.split_once('}'))
        .ok_or("the addon's FACTIONS")?
        .0;
    let read: std::collections::BTreeSet<u32> = list
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let followed: std::collections::BTreeSet<u32> = reputations
        .iter()
        .map(|reputation| reputation.faction.0)
        .collect();
    assert_eq!(read, followed, "the addon's FACTIONS and reputations.ron");
    Ok(())
}

#[test]
fn transport_factions_apply_to_both_directions() {
    use model::Faction;
    use model::MapId;
    use model::Position;
    use model::Source;
    use model::Transport;
    use model::TransportFaction;
    use model::TransportKind;
    let transport = |route: &str, from: f32, to_map: u16| Transport {
        kind: TransportKind::Boat,
        route: route.to_owned(),
        from: Position::new(MapId(0), from, 0.0),
        to: Position::new(MapId(to_map), -from, 0.0),
        faction: None,
        faction_source: None,
        npc: None,
        loading_screen: false,
    };
    let mut dataset = model::Dataset {
        transports: vec![
            transport("Stormwind - Auberdine", 1.0, 0),
            transport("Stormwind - Auberdine", -1.0, 1),
            transport("Booty Bay - Ratchet", 2.0, 0),
        ],
        ..Default::default()
    };
    let routes = [
        TransportFaction {
            route: "Stormwind - Auberdine".to_owned(),
            faction: Some(Faction::Alliance),
            arriving: None,
            source: Source::Manual,
            note: String::new(),
        },
        // Then one direction opened: the one arriving on map 1.
        TransportFaction {
            route: "Stormwind - Auberdine".to_owned(),
            faction: None,
            arriving: Some(MapId(1)),
            source: Source::Manual,
            note: String::new(),
        },
        TransportFaction {
            route: "Nowhere - Elsewhere".to_owned(),
            faction: Some(Faction::Horde),
            arriving: None,
            source: Source::Manual,
            note: String::new(),
        },
    ];
    let unknown = importer::pipeline::set_transport_factions(&mut dataset, &routes);
    assert_eq!(unknown, vec!["Nowhere - Elsewhere".to_owned()]);
    // The Alliance's one way, both factions' the way arriving on map 1.
    assert_eq!(dataset.transports[0].faction, Some(Faction::Alliance));
    assert_eq!(dataset.transports[1].faction, None);
    for transport in &dataset.transports[..2] {
        assert_eq!(transport.faction_source, Some(Source::Manual));
    }
    // A route left out stays open to both.
    assert_eq!(dataset.transports[2].faction, None);
    assert_eq!(dataset.transports[2].faction_source, None);
}

#[test]
fn portals_become_transports_at_their_zone_spots() {
    use model::Faction;
    use model::MapId;
    use model::Position;
    use model::Source;
    use model::TransportKind;
    use model::UiMapId;
    use model::WorldPortal;
    use model::Zone;
    use model::ZoneSpot;
    // A zone map 2000 yards across and 1000 down from the origin.
    let zone = Zone {
        id: UiMapId(9001),
        name: "Thornvale".to_owned(),
        map: MapId(0),
        origin: [0.0, 0.0],
        right: [2000.0, 0.0],
        down: [0.0, 1000.0],
    };
    let mut dataset = model::Dataset {
        zones: [(zone.id, zone)].into(),
        ..Default::default()
    };
    let spot = |zone: u32, x: f32, y: f32| ZoneSpot {
        zone: UiMapId(zone),
        at: [x, y],
    };
    let portals = [
        WorldPortal {
            route: "Up - Down".to_owned(),
            from: spot(9001, 10.0, 50.0),
            to: spot(9001, 90.0, 20.0),
            faction: Some(Faction::Alliance),
            npc: Some(model::NpcId(90127)),
            source: Source::Manual,
            note: String::new(),
        },
        WorldPortal {
            route: "Nowhere - Here".to_owned(),
            from: spot(4242, 10.0, 10.0),
            to: spot(9001, 50.0, 50.0),
            faction: None,
            npc: None,
            source: Source::Manual,
            note: String::new(),
        },
    ];
    let unknown = importer::pipeline::add_portals(&mut dataset, &portals);
    assert_eq!(unknown, vec!["Nowhere - Here".to_owned()]);
    let [portal] = dataset.transports.as_slice() else {
        panic!("one portal: {:?}", dataset.transports);
    };
    assert_eq!(portal.kind, TransportKind::Portal);
    assert_eq!(portal.route, "Up - Down");
    assert_eq!(portal.from, Position::new(MapId(0), 200.0, 500.0));
    assert_eq!(portal.to, Position::new(MapId(0), 1800.0, 200.0));
    assert_eq!(portal.faction, Some(Faction::Alliance));
    assert_eq!(portal.faction_source, Some(Source::Manual));
    assert_eq!(portal.npc, Some(model::NpcId(90127)), "the NPC to talk to");
}
