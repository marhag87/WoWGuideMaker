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
    let _: Vec<model::ObservedCount> =
        ron::from_str(&read_to_string(data("objective_counts.ron"))?)?;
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
            source: Source::Manual,
            note: String::new(),
        },
        WorldPortal {
            route: "Nowhere - Here".to_owned(),
            from: spot(4242, 10.0, 10.0),
            to: spot(9001, 50.0, 50.0),
            faction: None,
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
}
