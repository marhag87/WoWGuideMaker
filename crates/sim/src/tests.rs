//! Simulator tests on the Thornvale fixture.

use model::Class;
use model::Dataset;
use model::MapId;
use model::NpcId;
use model::Position;
use model::QuestId;
use model::Race;
use testresult::TestResult;
use travel::FlightAccess;

use crate::Settings;
use crate::Simulator;
use crate::State;
use crate::Step;
use crate::StepError;
use crate::TimeModel;
use crate::World;

const ABBEY: Position = Position::new(MapId(0), 400.0, 400.0);
const BROOKMERE: Position = Position::new(MapId(0), 1400.0, 300.0);

fn settings(start: Position, level: u8) -> Settings {
    Settings {
        race: Race::Human,
        class: Class::Warrior,
        group_size: 1,
        flights: FlightAccess::All,
        start,
        start_level: level,
        rested: 0,
        professions: Default::default(),
        materials_on_hand: Default::default(),
    }
}

fn simulator<'w>(world: &'w World<'w>, settings: Settings) -> Simulator<'w> {
    Simulator::new(world, settings, TimeModel::default())
}

fn q(id: u32) -> QuestId {
    QuestId(id)
}

fn thornvale() -> Dataset {
    model::fixture::thornvale()
}

#[test]
fn first_quests_level_up() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let route = [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Complete(q(90002)),
        Step::TurnIn(q(90002)),
    ];
    let (state, reports) = sim.run(&route).map_err(|(i, e)| format!("step {i}: {e}"))?;
    assert_eq!(reports[1].xp_gained, 40);
    assert_eq!(reports[3].kills, 8);
    assert!(
        reports[3].xp_gained > 300,
        "8 wolf kills: {}",
        reports[3].xp_gained
    );
    assert_eq!(state.level, 2);
    assert!(state.completed.contains(&q(90002)));
    assert!(state.log.is_empty());
    // A couple of minutes of walking and 8 kills: a few minutes, not seconds or hours.
    assert!(state.time > 120.0 && state.time < 900.0, "{}", state.time);
    Ok(())
}

#[test]
fn prerequisites_and_levels_are_checked() {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    assert_eq!(
        sim.step(&mut state, &Step::Accept(q(90004))),
        Err(StepError::LevelTooLow {
            quest: q(90004),
            needed: 2
        })
    );
    state.level = 3;
    assert_eq!(
        sim.step(&mut state, &Step::Accept(q(90004))),
        Err(StepError::MissingPrerequisite {
            quest: q(90004),
            missing: q(90002)
        })
    );
    assert_eq!(
        sim.step(&mut state, &Step::TurnIn(q(90001))),
        Err(StepError::NotActive(q(90001)))
    );
    assert_eq!(state.time, 0.0, "failed steps change nothing");
}

#[test]
fn class_and_exclusive_quests() {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 5));
    let mut state = sim.start();
    assert_eq!(
        sim.step(&mut state, &Step::Accept(q(90010))),
        Err(StepError::NotAllowed(q(90010))),
        "Mage quest for a Warrior"
    );
    assert!(sim.step(&mut state, &Step::Accept(q(90009))).is_ok());

    state.completed.insert(q(90007));
    assert_eq!(
        sim.step(&mut state, &Step::Accept(q(90015))),
        Err(StepError::Excluded {
            quest: q(90015),
            by: q(90007)
        }),
        "breadcrumb pair"
    );
}

#[test]
fn kills_count_for_overlapping_objectives() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90008)))?;
    let report = sim.step(&mut state, &Step::Complete(q(90008)))?;
    // Kill 6 Murk Fins and collect 5 scales (about 36% each, from a small sample). The 6 kills
    // already drop about 2 scales, so far fewer than 6 + 14 kills are needed.
    assert!(report.kills < 20, "{} kills", report.kills);
    assert!(report.kills >= 14, "{} kills", report.kills);
    let progress = &state.log[0].progress;
    assert!(
        progress[0] >= 6.0 && progress[1] >= 5.0 - 1e-3,
        "{progress:?}"
    );
    sim.step(&mut state, &Step::TurnIn(q(90008)))?;
    Ok(())
}

#[test]
fn incomplete_quests_cant_be_turned_in() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90001)))?;
    sim.step(&mut state, &Step::TurnIn(q(90001)))?;
    sim.step(&mut state, &Step::Accept(q(90002)))?;
    assert_eq!(
        sim.step(&mut state, &Step::TurnIn(q(90002))),
        Err(StepError::ObjectivesIncomplete(q(90002)))
    );
    Ok(())
}

#[test]
fn groups_kill_faster_but_need_more_drops() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let run = |group_size| -> TestResult<(f32, u32)> {
        let sim = simulator(
            &world,
            Settings {
                group_size,
                ..settings(ABBEY, 2)
            },
        );
        let mut state = sim.start();
        sim.step(&mut state, &Step::Accept(q(90020)))?;
        let report = sim.step(&mut state, &Step::Complete(q(90020)))?;
        Ok((report.seconds, report.kills))
    };
    let (solo_time, solo_kills) = run(1)?;
    let (duo_time, duo_kills) = run(2)?;
    // Wolf Pelts: each member needs their own, so a duo kills about twice as many wolves...
    assert!(
        duo_kills >= 2 * solo_kills - 1,
        "{duo_kills} vs {solo_kills}"
    );
    // ...each kill is faster, but not twice as fast, so the quest isn't quicker as a duo.
    assert!(duo_time > solo_time * 0.9, "{duo_time} vs {solo_time}");
    Ok(())
}

#[test]
fn hearthstone_has_a_cooldown() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    // A new character's hearthstone is set to where it starts.
    assert_eq!(sim.start().bind, Some(BROOKMERE));
    let mut unset = State {
        bind: None,
        ..sim.start()
    };
    assert_eq!(
        sim.step(&mut unset, &Step::Hearth),
        Err(StepError::NoBindPoint)
    );
    let mut state = sim.start();
    sim.step(&mut state, &Step::SetHearth(NpcId(90108)))?;
    let inn = state.position;
    sim.step(&mut state, &Step::GoTo(ABBEY))?;
    let report = sim.step(&mut state, &Step::Hearth)?;
    assert_eq!(state.position, inn);
    // What running back instead would take: Brookmere is about 1,000 yards from the abbey.
    let run = report.run_instead_seconds.ok_or("a run-instead time")?;
    assert!(run > 100.0 && run < 400.0, "{run}");
    assert!(matches!(
        sim.step(&mut state, &Step::Hearth),
        Err(StepError::HearthOnCooldown(_))
    ));
    assert_eq!(
        sim.step(&mut state, &Step::SetHearth(NpcId(90107))),
        Err(StepError::NotInnkeeper(NpcId(90107)))
    );
    Ok(())
}

#[test]
fn outlevelled_quests_give_less() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 20));
    let (_, reports) = sim
        .run(&[Step::Accept(q(90001)), Step::TurnIn(q(90001))])
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    // 40 XP at 50% (Forever's floor) for a level 1 quest at level 20.
    assert_eq!(reports[1].xp_gained, 20);
    Ok(())
}

#[test]
fn long_turn_ins_fly() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let flying = simulator(&world, settings(BROOKMERE, 5));
    let grounded = simulator(
        &world,
        Settings {
            flights: FlightAccess::None,
            ..settings(BROOKMERE, 5)
        },
    );
    let route = [Step::Accept(q(90014)), Step::TurnIn(q(90014))];
    let (fast, flown) = flying
        .run(&route)
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    let (slow, sailed) = grounded
        .run(&route)
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    assert!(fast.time < slow.time, "{} vs {}", fast.time, slow.time);
    // The guide needs to say how: the flight, or the boat.
    assert_eq!(
        flown[1].rides,
        vec![crate::Ride::Fly {
            from: model::TaxiNodeId(901),
            to: model::TaxiNodeId(902),
        }]
    );
    assert!(
        matches!(sailed[1].rides.as_slice(), [crate::Ride::Transport { route, .. }] if route == "Brookmere - Highport"),
        "{:?}",
        sailed[1].rides
    );
    Ok(())
}

#[test]
fn item_started_quests_need_their_item() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    // Mysterious Plans starts from Folded Plans, an 8% drop from Ashgrove Bandits.
    let report = sim.step(&mut state, &Step::Accept(q(90019)))?;
    assert!(
        (11..=14).contains(&report.kills),
        "about 1 / 0.08 kills: {}",
        report.kills
    );
    assert!(report.xp_gained > 0, "the kills give XP");
    Ok(())
}

#[test]
fn talk_objectives_walk_to_the_npc() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 5));
    let (state, reports) = sim
        .run(&[
            Step::Accept(q(90009)),
            Step::Complete(q(90009)),
            Step::TurnIn(q(90009)),
        ])
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    assert_eq!(reports[1].kills, 0);
    assert!(state.completed.contains(&q(90009)));
    Ok(())
}

#[test]
fn taming_uses_the_rod_without_killing() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let mut hunter = settings(ABBEY, 5);
    hunter.class = Class::Hunter;
    let sim = simulator(&world, hunter);
    let (state, reports) = sim
        .run(&[
            Step::Accept(q(90001)),
            Step::TurnIn(q(90001)),
            Step::Accept(q(90002)),
            Step::Accept(q(90025)),
            // Killing the wolves doesn't tame one.
            Step::Complete(q(90002)),
            Step::Complete(q(90025)),
            Step::TurnIn(q(90025)),
        ])
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    let taming = &reports[5];
    assert_eq!(taming.kills, 0);
    assert_eq!(taming.xp_gained, 0, "taming gives no kill XP");
    assert!(
        taming.seconds >= TimeModel::default().use_on_seconds,
        "{}",
        taming.seconds
    );
    assert!(state.completed.contains(&q(90025)));
    Ok(())
}

#[test]
fn results_are_deterministic() {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let route = [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Accept(q(90003)),
        Step::Complete(q(90002)),
        Step::Complete(q(90003)),
        Step::TurnIn(q(90002)),
        Step::TurnIn(q(90003)),
    ];
    assert_eq!(sim.run(&route).ok(), sim.run(&route).ok());
}

#[test]
fn quest_mobs_on_the_way_are_killed_en_route() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    // From Deputy Orin straight through the wolf den at (260..350, 580..660).
    let through = sim.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
    )?;
    let wolves = through
        .en_route
        .iter()
        .find(|kills| kills.npc == NpcId(90120))
        .ok_or("wolves killed on the way")?;
    assert!(wolves.kills >= 3, "{wolves:?}");
    assert_eq!(wolves.objectives, vec![(q(90002), 0)]);
    let progress = state.log[0].progress[0];
    assert!((progress - wolves.kills as f32).abs() < 1e-3, "{progress}");
    assert!(through.xp_gained > 0);

    // Doing the rest of the quest needs only the wolves still missing.
    let rest = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(rest.kills, 8 - wolves.kills);
    assert!(rest.en_route.is_empty(), "the camp itself isn't en route");
    Ok(())
}

#[test]
fn no_en_route_kills_off_the_path_or_without_a_quest() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    // No quest wants the wolves yet.
    let report = sim.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
    )?;
    assert!(report.en_route.is_empty());
    assert_eq!(report.kills, 0);
    // With the quest, but walking the other way.
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let report = sim.step(&mut state, &Step::GoTo(BROOKMERE))?;
    assert!(report.en_route.is_empty(), "{:?}", report.en_route);
    Ok(())
}

#[test]
fn training_needs_a_trainer_for_the_class() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 4));
    let mut state = sim.start();
    assert_eq!(
        sim.step(&mut state, &Step::Train(NpcId(90106))),
        Err(StepError::NotTrainer(NpcId(90106))),
        "the Mage trainer doesn't train Warriors"
    );
    let report = sim.step(&mut state, &Step::Train(NpcId(90105)))?;
    assert!(report.seconds >= 10.0, "{}", report.seconds);
    assert_eq!(state.trained_level, 4);
    assert_eq!(sim.trainers(), vec![NpcId(90105)]);
    Ok(())
}

#[test]
fn mobs_killed_on_the_way_stay_dead_until_they_respawn() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let there = Position::new(MapId(0), 250.0, 720.0);
    let back = Position::new(MapId(0), 420.0, 380.0);
    for target in [there, back, there] {
        sim.step(&mut state, &Step::GoTo(target))?;
    }
    let mut seen = std::collections::BTreeSet::new();
    for cleared in &state.cleared {
        assert!(
            seen.insert((cleared.npc, cleared.spawn)),
            "{cleared:?} killed again before respawning"
        );
    }
    Ok(())
}

#[test]
fn timed_quests_fail_when_time_runs_out() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 2));

    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90023)))?;
    sim.step(&mut state, &Step::TurnIn(q(90023)))?;
    assert!(state.completed.contains(&q(90023)), "delivered in time");

    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90023)))?;
    // A detour far to the south-west first: the delivery then takes longer than the limit.
    sim.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 100.0, 900.0)),
    )?;
    let late = sim.step(&mut state, &Step::TurnIn(q(90023)));
    assert_eq!(late, Err(StepError::TimeExpired(q(90023))));
    Ok(())
}

#[test]
fn other_quests_mobs_are_killed_on_the_way_to_a_camp() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 3));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Complete(q(90002)),
        Step::TurnIn(q(90002)),
        // Wolf Pelts wants the wolves; Kobold Camp the kobolds.
        Step::Accept(q(90020)),
        Step::Accept(q(90005)),
        Step::GoTo(Position::new(MapId(0), 450.0, 800.0)),
    ] {
        sim.step(&mut state, &step)?;
    }
    // The way to the kobold camp runs through the wolf den.
    let kobolds = sim.step(&mut state, &Step::Complete(q(90005)))?;
    assert!(
        kobolds
            .en_route
            .iter()
            .any(|kills| kills.npc == NpcId(90120)),
        "{:?}",
        kobolds.en_route
    );
    assert!(
        kobolds
            .en_route
            .iter()
            .all(|kills| kills.npc != NpcId(90121)),
        "the camp's own mobs are killed at the camp"
    );
    assert_eq!(kobolds.kills - wolves(&kobolds), 10);
    Ok(())
}

fn wolves(report: &crate::StepReport) -> u32 {
    report
        .en_route
        .iter()
        .filter(|kills| kills.npc == NpcId(90120))
        .map(|kills| kills.kills)
        .sum()
}

#[test]
fn profession_quests_need_the_profession_learned() -> TestResult {
    let mut data = thornvale();
    // Brother Tomas also teaches Mining; Welcome to Thornvale needs it and rewards a book.
    let tomas = data.npcs.get_mut(&NpcId(90105)).ok_or("Brother Tomas")?;
    tomas.services.push(model::Service::ProfessionTrainer(
        model::Profession::Mining.skill(),
    ));
    let welcome = data.quests.get_mut(&q(90001)).ok_or("Welcome")?;
    welcome.requirements.skill = Some(model::SkillRequirement {
        skill: model::Profession::Mining.skill(),
        min: 1,
    });
    welcome.rewards.profession_books = vec![model::ProfessionBook {
        item: model::ItemId(1),
        name: "Skinning for Beginners".to_owned(),
        profession: model::Profession::Skinning,
    }];
    let world = World::new(&data);
    let sim = Simulator::new(
        &world,
        Settings {
            professions: [model::Profession::Mining, model::Profession::Skinning].into(),
            ..settings(ABBEY, 1)
        },
        TimeModel::default(),
    );
    let mut state = sim.start();
    assert!(matches!(
        sim.step(&mut state, &Step::Accept(q(90001))),
        Err(StepError::MissingProfession { .. })
    ));
    assert_eq!(
        sim.profession_trainers(&state, &Default::default()),
        vec![NpcId(90105)]
    );
    sim.step(&mut state, &Step::Learn(NpcId(90105)))?;
    assert!(state.professions.contains(&model::Profession::Mining));
    assert_eq!(
        sim.step(&mut state, &Step::Learn(NpcId(90105))),
        Err(StepError::NothingToLearn(NpcId(90105)))
    );
    sim.step(&mut state, &Step::Accept(q(90001)))?;
    sim.step(&mut state, &Step::TurnIn(q(90001)))?;
    assert!(
        state.professions.contains(&model::Profession::Skinning),
        "learned from the reward book"
    );
    Ok(())
}

#[test]
fn a_snapshot_restores_progress_and_reports_differences() -> TestResult {
    use model::Snapshot;
    use model::SnapshotObjective;
    use model::SnapshotQuest;

    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let objective = |text: &str, fulfilled, required| SnapshotObjective {
        text: text.to_owned(),
        kind: "monster".to_owned(),
        fulfilled: Some(fulfilled),
        required: Some(required),
        finished: false,
    };
    let snapshot = Snapshot {
        level: 3,
        xp: 100,
        xp_max: 1200,
        completed: [q(90001)].into(),
        log: vec![
            SnapshotQuest {
                id: q(90002),
                title: "Wolves at the Fence".to_owned(),
                complete: false,
                objectives: vec![objective("Young Wolves slain: 3/8", 3, 8)],
                time_left: None,
            },
            SnapshotQuest {
                id: q(90005),
                title: "Kobold Camp".to_owned(),
                complete: false,
                // The game wants 12, the dataset 10: 4 of 12 leaves 8.
                objectives: vec![objective("Kobold Laborer slain: 4/12", 4, 12)],
                time_left: None,
            },
            SnapshotQuest {
                id: q(12345),
                title: "Not in the data".to_owned(),
                complete: false,
                objectives: Vec::new(),
                time_left: None,
            },
            SnapshotQuest {
                id: q(90023),
                title: "Warm Bread for Brookmere".to_owned(),
                complete: false,
                objectives: Vec::new(),
                // 400 s allowed, 100 left: accepted 300 s ago.
                time_left: Some(100.0),
            },
        ],
        professions: [(model::Profession::Mining, 1)].into(),
        ..Snapshot::default()
    };
    let restored = sim.restore(&snapshot);
    let state = &restored.state;
    assert_eq!((state.level, state.xp), (3, 100));
    assert_eq!(state.log.len(), 3);
    assert_eq!(state.log[2].accepted_at, -300.0);
    assert!((state.log[0].progress[0] - 3.0).abs() < 1e-3);
    assert!(
        (state.log[1].progress[0] - 2.0).abs() < 1e-3,
        "{:?}",
        state.log[1]
    );
    assert!(state.completed.contains(&q(90001)));
    assert!(state.professions.contains(&model::Profession::Mining));
    assert_eq!(restored.counts.len(), 1);
    assert_eq!(
        (restored.counts[0].dataset, restored.counts[0].game),
        (10, 12)
    );
    assert!(restored.notes.iter().any(|note| note.contains("12345")));
    assert!(restored.notes.iter().any(|note| note.contains("XP table")));

    // Re-planning continues from there: the wolves need 5 more (without the bread, whose
    // 100 s would run out first).
    let mut state = restored.state;
    state.log.retain(|active| active.id != q(90023));
    let rest = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(rest.kills, 5);
    Ok(())
}

#[test]
fn a_slower_camp_takes_longer() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let route = [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Complete(q(90002)),
    ];
    let normal = simulator(&world, settings(ABBEY, 1));
    let mut model = TimeModel::default();
    model.npc_factor.insert(NpcId(90120), 2.0);
    let crowded = Simulator::new(&world, settings(ABBEY, 1), model);
    let time = |sim: &Simulator<'_>| -> Result<f32, String> {
        let (_, reports) = sim.run(&route).map_err(|(i, e)| format!("step {i}: {e}"))?;
        Ok(reports[3].seconds)
    };
    let (normal, crowded) = (time(&normal)?, time(&crowded)?);
    assert!(crowded > normal * 1.5, "{crowded} vs {normal}");
    Ok(())
}

#[test]
fn spread_out_mobs_are_hunted_camp_by_camp() -> TestResult {
    let mut data = thornvale();
    // Young Wolves in four pairs, 300 yards apart: no single camp has the 8 the quest needs.
    let wolves = data.npcs.get_mut(&NpcId(90120)).ok_or("Young Wolf")?;
    wolves.spawns = (0..4)
        .flat_map(|camp| {
            let x = 300.0 + 300.0 * camp as f32;
            [
                Position::new(MapId(0), x, 600.0),
                Position::new(MapId(0), x + 20.0, 610.0),
            ]
        })
        .collect();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let report = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(report.kills, 8);
    assert_eq!(report.waypoints.len(), 4, "{:?}", report.waypoints);
    // Waiting at one pair would take 3 respawns of 60 s at least; roaming is quicker.
    assert!(report.seconds < 8.0 * 60.0, "{}", report.seconds);
    Ok(())
}

#[test]
fn skill_objectives_take_time_and_materials_can_be_on_hand() -> TestResult {
    use model::Profession;

    let mut data = thornvale();
    // Welcome to Thornvale needs Linen-like cloth (Kobold Candles stand in) and First Aid 20.
    let welcome = data.quests.get_mut(&q(90001)).ok_or("Welcome")?;
    welcome.objectives = vec![
        model::Objective::Collect {
            item: model::ItemId(90304),
            count: model::Sourced::new(5, model::Source::Manual),
            materials_for: Some(Profession::FirstAid),
        },
        model::Objective::Skill {
            profession: Profession::FirstAid,
            level: 20,
        },
    ];
    let world = World::new(&data);
    let run = |on_hand: bool| -> Result<(f32, u32), String> {
        let sim = Simulator::new(
            &world,
            Settings {
                materials_on_hand: if on_hand {
                    [Profession::FirstAid].into()
                } else {
                    Default::default()
                },
                ..settings(ABBEY, 1)
            },
            TimeModel::default(),
        );
        let mut state = sim.start();
        state.professions.insert(Profession::FirstAid);
        sim.step(&mut state, &Step::Accept(q(90001)))
            .map_err(|e| e.to_string())?;
        let report = sim
            .step(&mut state, &Step::Complete(q(90001)))
            .map_err(|e| e.to_string())?;
        assert_eq!(state.skills.get(&Profession::FirstAid), Some(&20));
        Ok((report.seconds, report.kills))
    };
    let (farmed, kills) = run(false)?;
    let (on_hand, no_kills) = run(true)?;
    assert!(kills > 0, "candles are farmed from kobolds");
    assert_eq!(no_kills, 0, "nothing to farm with the materials on hand");
    // 19 skill points at the default 30 s each, either way.
    assert!(on_hand >= 19.0 * 30.0, "{on_hand}");
    assert!(farmed > on_hand, "{farmed} vs {on_hand}");
    Ok(())
}

#[test]
fn respawns_are_awaited_at_the_biggest_camp() -> TestResult {
    let mut data = thornvale();
    // Young Wolves: a camp of 5, and a single wolf a short walk away. They respawn slowly, so
    // the planner walks to the single wolf, then waits for the rest at the camp of 5.
    let wolves = data.npcs.get_mut(&NpcId(90120)).ok_or("Young Wolf")?;
    let mut spawns: Vec<Position> = (0..5)
        .map(|i| Position::new(MapId(0), 300.0 + 15.0 * i as f32, 600.0))
        .collect();
    spawns.push(Position::new(MapId(0), 650.0, 600.0));
    wolves.spawns = spawns;
    wolves.respawn = Some(model::Sourced::new(600.0, model::Source::Fixture));
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let report = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(report.kills, 8);
    // 2 kills beyond the 6 spawns: 600 s ÷ 5 each at the big camp, not 600 s each at the
    // single wolf.
    assert!(report.seconds < 900.0, "{}", report.seconds);
    let last = report.waypoints.last().ok_or("waypoints")?;
    assert!(
        last.x < 400.0,
        "waits at the camp of 5: {:?}",
        report.waypoints
    );
    Ok(())
}

#[test]
fn spread_out_objects_are_used_camp_by_camp() -> TestResult {
    let mut data = thornvale();
    // Six uses of the Arcane Focus, found in three pairs 300 yards apart.
    let focus = data
        .objects
        .get_mut(&model::ObjectId(90204))
        .ok_or("Arcane Focus")?;
    focus.spawns = (0..3)
        .flat_map(|camp| {
            let x = 400.0 + 300.0 * camp as f32;
            [
                Position::new(MapId(0), x, 640.0),
                Position::new(MapId(0), x + 20.0, 650.0),
            ]
        })
        .collect();
    let quest = data.quests.get_mut(&q(90010)).ok_or("Arcane Study")?;
    if let Some(model::Objective::Interact { count, .. }) = quest.objectives.first_mut() {
        count.value = 6;
    }
    let world = World::new(&data);
    let mut mage = settings(ABBEY, 4);
    mage.class = Class::Mage;
    let sim = simulator(&world, mage);
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90010)))?;
    let report = sim.step(&mut state, &Step::Complete(q(90010)))?;
    assert_eq!(report.waypoints.len(), 3, "{:?}", report.waypoints);
    // Waiting at one pair would take 4 uses × 300 s ÷ 2.
    assert!(report.seconds < 300.0, "{}", report.seconds);
    Ok(())
}

#[test]
fn reports_say_where_the_work_was_done() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let (_, reports) = sim
        .run(&[
            Step::Accept(q(90001)),
            Step::TurnIn(q(90001)),
            Step::Accept(q(90002)),
            Step::Complete(q(90002)),
        ])
        .map_err(|(i, e)| format!("step {i}: {e}"))?;
    assert!(reports[0].areas.is_empty(), "accepting works nowhere");
    let wolves = &reports[3].areas;
    assert!(!wolves.is_empty(), "the wolf camp");
    for area in wolves {
        assert!(area.radius >= 15.0 && area.radius <= 400.0, "{area:?}");
    }
    Ok(())
}

#[test]
fn spells_are_cast_right_where_you_are() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(
        &world,
        Settings {
            race: Race::NightElf,
            ..settings(ABBEY, 1)
        },
    );
    let rite = QuestId(90026);
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(rite))?;
    let report = sim.step(&mut state, &Step::Complete(rite))?;
    // Two casts, no travel.
    assert_eq!(report.travel_seconds, 0.0);
    assert_eq!(report.seconds, 2.0 * TimeModel::default().cast_seconds);
    assert_eq!(report.position, state.position);
    sim.step(&mut state, &Step::TurnIn(rite))?;
    assert!(state.completed.contains(&rite));
    Ok(())
}

#[test]
fn a_new_character_knows_its_home_city_flight_point() {
    // Thornvale has no Stormwind: add it, far from everything.
    let mut data = thornvale();
    let stormwind = model::TaxiNodeId(2);
    data.taxi_nodes.insert(
        stormwind,
        model::TaxiNode {
            id: stormwind,
            name: "Stormwind, Elwynn".to_owned(),
            position: Position::new(MapId(0), -9000.0, -9000.0),
            faction: Some(model::Faction::Alliance),
        },
    );
    let world = World::new(&data);
    let known = |race, flights| {
        simulator(
            &world,
            Settings {
                race,
                flights,
                ..settings(BROOKMERE, 1)
            },
        )
        .start()
        .flights
    };
    let brookmere = model::TaxiNodeId(901);
    assert_eq!(
        known(Race::Human, FlightAccess::Known(Default::default())),
        [stormwind].into()
    );
    assert_eq!(
        known(Race::Human, FlightAccess::Known([brookmere].into())),
        [stormwind, brookmere].into()
    );
    assert!(known(Race::Human, FlightAccess::None).is_empty());
    // A dwarf's home is Ironforge, which Thornvale hasn't got either.
    assert!(known(Race::Dwarf, FlightAccess::Known(Default::default())).is_empty());
}

#[test]
fn flights_need_their_flight_paths_learned() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(
        &world,
        Settings {
            flights: FlightAccess::Known(Default::default()),
            ..settings(BROOKMERE, 5)
        },
    );
    let highport = Position::new(MapId(0), 5980.0, 2020.0);
    let state = sim.start();
    assert!(state.flights.is_empty());
    assert!(
        !sim.route(&state, &highport)
            .ok_or("route")?
            .legs
            .iter()
            .any(|leg| matches!(leg, travel::Leg::Fly { .. })),
        "nothing known: no flying"
    );
    // Brookmere's flight master, then Highport's: now the flight between them is open.
    let mut state = sim.start();
    sim.step(&mut state, &Step::FlightPath(NpcId(90109)))?;
    assert!(state.flights.contains(&model::TaxiNodeId(901)));
    assert_eq!(
        sim.step(&mut state, &Step::FlightPath(NpcId(90109))),
        Err(StepError::FlightPathKnown(NpcId(90109)))
    );
    assert_eq!(
        sim.flight_masters(&state)
            .into_iter()
            .map(|(npc, _)| npc)
            .collect::<Vec<_>>(),
        vec![NpcId(90111)]
    );
    sim.step(&mut state, &Step::FlightPath(NpcId(90111)))?;
    let back = Position::new(MapId(0), 1380.0, 280.0);
    assert!(
        sim.route(&state, &back)
            .ok_or("route")?
            .legs
            .iter()
            .any(|leg| matches!(leg, travel::Leg::Fly { .. })),
        "both known: flies back"
    );
    // Knowing them all needs no flight paths.
    let all = simulator(&world, settings(BROOKMERE, 5));
    assert!(all.flight_masters(&all.start()).is_empty());
    Ok(())
}
