//! Simulator tests on the Thornvale fixture.

use model::Class;
use model::Dataset;
use model::FactionId;
use model::ItemId;
use model::MapId;
use model::NpcId;
use model::Objective;
use model::Pass;
use model::Position;
use model::QuestId;
use model::Race;
use model::Snapshot;
use model::Source;
use model::Sourced;
use model::Standing;
use model::StandingNeed;
use model::navigation::NavGraph;
use model::navigation::NavLink;
use model::navigation::NavNode;
use testresult::TestResult;
use travel::FlightAccess;

use crate::Member;
use crate::Members;
use crate::Settings;
use crate::Simulator;
use crate::State;
use crate::Step;
use crate::StepError;
use crate::TimeModel;
use crate::World;

const ABBEY: Position = Position::new(MapId(0), 400.0, 400.0);
const BROOKMERE: Position = Position::new(MapId(0), 1400.0, 300.0);

/// A Human Warrior at this level, who knows every flight point.
fn member(level: u8) -> Member {
    Member {
        race: Race::Human,
        class: Class::Warrior,
        flights: FlightAccess::All,
        start_level: level,
        rested: 0,
    }
}

fn settings(start: Position, level: u8) -> Settings {
    Settings::solo(member(level), start)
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
    assert_eq!(state.main().level, 2);
    assert!(state.main().completed.contains(&q(90002)));
    assert!(state.main().log.is_empty());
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
    state.main_mut().level = 3;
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

    state.main_mut().completed.insert(q(90007));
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
    let progress = &state.main().log[0].progress;
    assert!(
        progress[0] >= 6.0 && progress[1] >= 5.0 - 1e-3,
        "{progress:?}"
    );
    sim.step(&mut state, &Step::TurnIn(q(90008)))?;
    Ok(())
}

#[test]
fn some_of_a_quests_objectives_leave_the_rest() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90008)))?;
    // The 6 Murk Fins only: the scales they drop count, the rest wait.
    let kills = sim.complete_objectives(&mut state, q(90008), &[0])?;
    assert_eq!(kills.step, Step::Complete(q(90008)));
    assert!(
        kills.kills >= 6 && kills.kills < 14,
        "{} kills",
        kills.kills
    );
    let progress = state.main().log[0].progress.clone();
    assert!(progress[0] >= 6.0 && progress[1] < 5.0, "{progress:?}");
    assert!(!sim.is_complete(&state, q(90008)));
    assert_eq!(
        sim.step(&mut state.clone(), &Step::TurnIn(q(90008))),
        Err(StepError::ObjectivesIncomplete(q(90008)))
    );
    // Then the scales, and it is done.
    let scales = sim.complete_objectives(&mut state, q(90008), &[1])?;
    assert!(scales.kills > 0, "{} kills", scales.kills);
    assert!(sim.is_complete(&state, q(90008)));
    // Nothing left of them: done at once.
    let again = sim.complete_objectives(&mut state, q(90008), &[0, 1])?;
    assert_eq!(again.seconds, 0.0);
    sim.step(&mut state, &Step::TurnIn(q(90008)))?;
    Ok(())
}

#[test]
fn a_quests_step_is_offered_while_it_is_taken_and_comes_before_its_work() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 6));
    let mut state = sim.start();
    let (horror, morwen) = (q(90038), q(90039));
    // Hedge Witch Morwen's quest is a step of the magistrate's: offered only while it is in
    // the log, as Witch Doctor Unbagwa's is while Fin Fizracket's is.
    assert_eq!(
        sim.step(&mut state, &Step::Accept(morwen)),
        Err(StepError::ParentNotActive {
            quest: morwen,
            parent: horror
        })
    );
    sim.step(&mut state, &Step::Accept(horror))?;
    assert_eq!(sim.pending_steps(&state, horror), [morwen]);
    // Nor is it hunted on the way to her, right beside where it comes.
    let to_her = sim.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 1500.0, 560.0)),
    )?;
    assert!(
        to_her
            .en_route
            .iter()
            .all(|kills| kills.npc != NpcId(90133)),
        "{:?}",
        to_her.en_route
    );
    // The Marsh Horror only comes once she has the scales.
    let waits = Err(StepError::StepPending {
        quest: horror,
        step: morwen,
    });
    assert_eq!(sim.step(&mut state, &Step::Complete(horror)), waits);
    assert_eq!(sim.step(&mut state, &Step::TurnIn(horror)), waits);
    sim.step(&mut state, &Step::Accept(morwen))?;
    sim.step(&mut state, &Step::Complete(morwen))?;
    let handed = sim.step(&mut state, &Step::TurnIn(morwen))?;
    assert_eq!(handed.xp_gained, 0, "a step's XP isn't guessed");
    assert_eq!(world.quest_xp(morwen), (0, false));
    assert!(sim.pending_steps(&state, horror).is_empty());
    sim.step(&mut state, &Step::Complete(horror))?;
    let report = sim.step(&mut state, &Step::TurnIn(horror))?;
    assert!(report.xp_gained > 0);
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
                members: Members::copies(member(2), group_size),
                start: ABBEY,
                dungeon_runs: Default::default(),
                auction_house: Default::default(),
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
    assert_eq!(sim.start().main().bind, Some(BROOKMERE));
    let mut unset = sim.start();
    unset.main_mut().bind = None;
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
    // Half a minute before the stone is ready, the hearth waits for it.
    sim.step(&mut state, &Step::GoTo(ABBEY))?;
    let ready = state.main().hearth_ready_at;
    state.time = ready - 30.0;
    sim.step(&mut state, &Step::Hearth)?;
    assert_eq!(state.position, inn);
    assert!(state.time >= ready, "{} vs {ready}", state.time);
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
        Settings::solo(
            Member {
                flights: FlightAccess::None,
                ..member(5)
            },
            BROOKMERE,
        ),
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
    // And the map the way run: to the flight master before the flight, on from the other
    // end after it.
    let trail = &flown[1].trail;
    let master = |id| {
        data.taxi_node(model::TaxiNodeId(id))
            .map(|node| node.position)
    };
    let before: Vec<_> = trail.iter().filter(|(rides, _)| *rides == 0).collect();
    assert_eq!(before.last().map(|(_, at)| *at), master(901), "{trail:?}");
    assert!(trail.iter().all(|(rides, _)| *rides <= 1), "{trail:?}");
    assert_eq!(trail.last().map(|(_, at)| *at), Some(flown[1].position));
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
fn a_world_drop_is_never_farmed_but_used_from_the_bags() -> TestResult {
    // The Tarnished Locket, which any mob may drop at a very low chance, starts The Tarnished
    // Locket: no kills are planned for it (the player, of the Pendant of Myzrael: "It should
    // not be used in any guide since there it can't be grinded").
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    assert!(sim.step(&mut state, &Step::Accept(q(90046))).is_err());
    // One already in the bags is used where the character is.
    let locket = ItemId(90326);
    state.members[0].held.insert(locket);
    let report = sim.step(&mut state, &Step::Accept(q(90046)))?;
    assert_eq!(report.kills, 0);
    assert_eq!(report.from_bags, vec![locket]);
    assert!(!state.main().held.contains(&locket), "used");
    Ok(())
}

/// A Human Mage at level 22, at the abbey, with this Auction House setting.
fn shopper(auction_house: crate::AuctionHouse) -> Settings {
    let mage = Member {
        class: Class::Mage,
        ..member(22)
    };
    Settings {
        auction_house,
        ..Settings::solo(mage, ABBEY)
    }
}

const JADE: ItemId = ItemId(90327);
const AUCTIONEER: NpcId = NpcId(90137);

#[test]
fn rare_drops_are_bought_at_the_auction_house() -> TestResult {
    // Stones of Power asks for a Green Jade, which any mob may drop at a very low chance, and
    // six Reef Lurkers: the stone is bought, never farmed (the player, of a run through
    // Razorfen Downs for one: "Jade is not something you can count on to drop").
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, shopper(crate::AuctionHouse::Rare));
    let mut state = sim.start();
    assert!(sim.to_buy(&state).is_empty());
    sim.step(&mut state, &Step::Accept(q(90050)))?;
    assert_eq!(sim.to_buy(&state), [(0, q(90050), 0, JADE)]);
    let mut shopped = state.clone();
    let report = sim.step(&mut shopped, &Step::Auction(AUCTIONEER))?;
    assert_eq!(report.bought, [(JADE, 1)]);
    assert_eq!(report.position, Position::new(MapId(0), 6040.0, 2040.0));
    assert_eq!(report.members[0].finished, [(q(90050), 0)]);
    let model = TimeModel::default();
    let there = report.seconds - report.travel_seconds;
    assert!(
        (there - model.auction_seconds - model.buy_seconds).abs() < 0.1,
        "{there}"
    );
    // Nothing left to buy: nothing to do, wherever the character is.
    assert!(sim.to_buy(&shopped).is_empty());
    let report = sim.step(&mut shopped, &Step::Auction(AUCTIONEER))?;
    assert_eq!((report.seconds, report.bought.len()), (0.0, 0));
    // The rest of the work, without a second one.
    let report = sim.step(&mut shopped, &Step::Complete(q(90050)))?;
    assert_eq!((report.kills, report.bought.len()), (6, 0));
    // Without a visit of its own, the work buys it on the way out.
    let report = sim.step(&mut state, &Step::Complete(q(90050)))?;
    assert_eq!(
        (report.kills, report.bought.as_slice()),
        (6, &[(JADE, 1)][..])
    );
    assert!(sim.is_complete(&state, q(90050)));
    // Not one of the group's: a wolf is no auctioneer.
    assert_eq!(
        sim.step(&mut state, &Step::Auction(NpcId(90120))),
        Err(StepError::NotAuctioneer(NpcId(90120)))
    );
    Ok(())
}

#[test]
fn the_setting_says_what_is_bought_at_the_auction_house() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let bought = |auction_house| -> TestResult<Vec<ItemId>> {
        let sim = simulator(&world, shopper(auction_house));
        let mut state = sim.start();
        // Wolf Pelts drop from wolves six times in ten, and players sell them too.
        sim.step(&mut state, &Step::Accept(q(90020)))?;
        sim.step(&mut state, &Step::Accept(q(90050)))?;
        Ok(sim.to_buy(&state).iter().map(|(.., item)| *item).collect())
    };
    let pelt = ItemId(90305);
    assert!(bought(crate::AuctionHouse::Never)?.is_empty());
    assert_eq!(bought(crate::AuctionHouse::Rare)?, [JADE]);
    assert_eq!(bought(crate::AuctionHouse::Quicker)?, [pelt, JADE]);
    // Never bought, a rare drop is no way to do a quest.
    let sim = simulator(&world, shopper(crate::AuctionHouse::Never));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90050)))?;
    assert!(matches!(
        sim.step(&mut state, &Step::Complete(q(90050))),
        Err(StepError::Unreachable(_))
    ));
    // Bought in Highport when that is quicker, not from the abbey's wolves next door.
    let sim = simulator(&world, shopper(crate::AuctionHouse::Quicker));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90020)))?;
    let mut there = state.clone();
    let report = sim.step(&mut state, &Step::Complete(q(90020)))?;
    assert!(report.kills > 0 && report.bought.is_empty());
    there.position = Position::new(MapId(0), 6000.0, 2000.0);
    let report = sim.step(&mut there, &Step::Complete(q(90020)))?;
    assert_eq!(report.kills, 0);
    assert_eq!(report.bought.first().map(|(item, _)| *item), Some(pelt));
    Ok(())
}

#[test]
fn a_run_is_not_counted_on_for_what_hardly_drops_there() -> TestResult {
    // Murk Fin Scales come from the murlocs outside, 35 in 100: a ghoul in the barrow that
    // carries one once in a thousand kills doesn't make a run the way to get them, as
    // Blackfathom Deeps was for Seeking the Kor Gem.
    let mut data = thornvale();
    let scale = ItemId(90306);
    let stray = |chance: f32| model::ItemSource::Drop {
        npc: NpcId(90130),
        chance: model::Sourced::new(model::DropChance::new(chance, None), model::Source::Fixture),
    };
    let collects = |data: &Dataset| -> Option<model::Objective> {
        data.quests
            .values()
            .flat_map(|quest| &quest.objectives)
            .find(|objective| {
                matches!(objective, model::Objective::Collect { item, .. } if *item == scale)
            })
            .cloned()
    };
    let objective = collects(&data).ok_or("a quest for the scales")?;
    let counted = |data: &Dataset| -> TestResult<bool> {
        let barrow = data
            .dungeon(model::DungeonId(9101))
            .ok_or("the barrow")?
            .clone();
        Ok(World::new(data).done_inside(&barrow, &objective))
    };
    assert!(!counted(&data)?);
    data.items
        .get_mut(&scale)
        .ok_or("the scale")?
        .sources
        .push(stray(0.001));
    assert!(!counted(&data)?, "one in a thousand");
    // Most ghouls carrying some, the run's forty kills are enough.
    data.items.get_mut(&scale).ok_or("the scale")?.sources[1] = stray(0.9);
    assert!(counted(&data)?);
    // Found nowhere else, or asked for by the dungeon's own quest: the run gets them all.
    data.items.get_mut(&scale).ok_or("the scale")?.sources = vec![stray(0.001)];
    assert!(counted(&data)?);
    Ok(())
}

#[test]
fn a_named_mobs_quest_starter_is_kept_from_its_kill() -> TestResult {
    // Gruk the Breaker, killed for The Old Mine, always drops the Bloodied Orders that start
    // Gruk's Orders: taken right after, with no kill of its own (the player: "I got this when
    // killing the mob for "The Broodmother", the guide doesn't care about it").
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 8));
    let orders = ItemId(90321);
    let mut state = sim.start();
    for step in [Step::Accept(q(90012)), Step::Complete(q(90012))] {
        sim.step(&mut state, &step)?;
    }
    assert!(state.main().held.contains(&orders));
    let at = state.position;
    let report = sim.step(&mut state, &Step::Accept(q(90040)))?;
    assert_eq!(report.kills, 0);
    assert_eq!(report.from_bags, vec![orders]);
    assert_eq!(state.position, at, "taken where Gruk fell");
    assert!(report.seconds < 10.0, "{}", report.seconds);
    assert!(!state.main().held.contains(&orders), "used");
    // Gruk not killed before: killed for them.
    let mut fresh = sim.start();
    let report = sim.step(&mut fresh, &Step::Accept(q(90040)))?;
    assert_eq!(report.kills, 1);
    assert!(report.from_bags.is_empty());
    Ok(())
}

#[test]
fn what_a_quests_work_needs_first_is_got_before_it() -> TestResult {
    // Water from the Font asks for what the Abbey Font fills, into an Etched Vial the Kobold
    // Laborers carry: the kobolds first, then the font, as The Sacred Flame's phial comes from
    // the Raynewood dryads before the moonwell (the player: "This one requires a drop before
    // you can fill it").
    let data = thornvale();
    let world = World::new(&data);
    let vial = ItemId(90322);
    let font = Position::new(MapId(0), 620.0, 460.0);
    let laborer = NpcId(90121);
    let work = |sim: &Simulator<'_>| -> TestResult<(crate::StepReport, State)> {
        let mut state = sim.start();
        sim.step(&mut state, &Step::Accept(q(90041)))?;
        let report = sim.step(&mut state, &Step::Complete(q(90041)))?;
        Ok((report, state))
    };
    let sim = simulator(&world, settings(ABBEY, 5));
    let (report, mut state) = work(&sim)?;
    assert!(report.kills >= 1, "{}", report.kills);
    assert!(report.hunted.iter().any(|(npc, _)| *npc == laborer));
    assert_eq!(state.position, font, "filled last");
    assert!(!state.main().held.contains(&vial), "used up");
    sim.step(&mut state, &Step::TurnIn(q(90041)))?;
    // Each in a group needs their own.
    let group = simulator(&world, pair(ABBEY, 5));
    let (both, _) = work(&group)?;
    assert!(both.kills > report.kills, "{} {}", both.kills, report.kills);
    // Without the vial to get, straight to the font.
    let mut without = data.clone();
    without
        .quests
        .get_mut(&q(90041))
        .ok_or("the quest")?
        .needs
        .clear();
    let world = World::new(&without);
    let sim = simulator(&world, settings(ABBEY, 5));
    let (straight, _) = work(&sim)?;
    assert_eq!(straight.kills, 0);
    assert!(straight.seconds < report.seconds);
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
    assert!(state.main().completed.contains(&q(90009)));
    Ok(())
}

#[test]
fn taming_uses_the_rod_without_killing() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let hunter = Member {
        class: Class::Hunter,
        ..member(5)
    };
    let sim = simulator(&world, Settings::solo(hunter, ABBEY));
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
    assert!(state.main().completed.contains(&q(90025)));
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
    // Where each was, for a guide's step at them: wolf spawns, on the one run (no rides).
    let den = &data.npc(NpcId(90120)).ok_or("wolves")?.spawns;
    assert_eq!(wolves.spots.len(), wolves.kills as usize);
    assert!(
        wolves
            .spots
            .iter()
            .all(|(ride, at)| *ride == 0 && den.contains(at)),
        "{wolves:?}"
    );
    let progress = state.main().log[0].progress[0];
    assert!((progress - wolves.kills as f32).abs() < 1e-3, "{progress}");
    assert!(through.xp_gained > 0);

    // Doing the rest of the quest needs only the wolves still missing.
    let rest = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(rest.kills, 8 - wolves.kills);
    assert!(rest.en_route.is_empty(), "the camp itself isn't en route");
    Ok(())
}

/// The player: "hard cap +2". A carried quest's mobs more than 2 levels above aren't fought on
/// the way: a Dwarf Paladin at 14, carrying Banner of the Fallen, killed Headsplitter (15-17).
#[test]
fn quest_mobs_more_than_two_above_are_not_killed_on_the_way() -> TestResult {
    for (top, killed) in [(3, true), (4, false)] {
        let mut data = thornvale();
        let wolf = data.npcs.get_mut(&NpcId(90120)).ok_or("wolves")?;
        wolf.level.min = top;
        wolf.level.max = top;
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
        let through = sim.step(
            &mut state,
            &Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
        )?;
        let wolves = through
            .en_route
            .iter()
            .any(|kills| kills.npc == NpcId(90120));
        assert_eq!(wolves, killed, "level {top} wolves at level 1");
    }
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
fn a_quest_set_aside_gets_no_kills_on_the_way() -> TestResult {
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
    state.aside.insert(q(90002));
    // Through the wolf den: none killed for Wolves at the Fence.
    let through = sim.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 250.0, 720.0)),
    )?;
    assert!(through.en_route.is_empty(), "{:?}", through.en_route);
    assert_eq!(state.main().log[0].progress[0], 0.0);
    // Worked all the same when a step does it.
    let camp = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(camp.kills, 8);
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
    assert_eq!(state.main().trained_level, 4);
    assert_eq!(sim.trainers(), vec![NpcId(90105)]);
    Ok(())
}

#[test]
fn a_starting_areas_trainer_teaches_up_to_its_level() -> TestResult {
    let mut data = thornvale();
    if let Some(tomas) = data.npcs.get_mut(&NpcId(90105)) {
        tomas.trains_up_to = Some(Sourced::new(6, Source::Fixture));
    }
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 10));
    let mut state = sim.start();
    state.main_mut().trained_level = 1;
    assert!(sim.ranks_taught(&state, NpcId(90105), 0) > 0);
    sim.step(&mut state, &Step::Train(NpcId(90105)))?;
    // Its spells up to 6 learned, the rest still due, and nothing more to learn there.
    assert_eq!(state.main().trained_level, 6);
    assert!(sim.ranks_due(state.main()) > 0);
    assert_eq!(sim.ranks_taught(&state, NpcId(90105), 0), 0);
    // Trained past it elsewhere: training there again unlearns nothing.
    state.main_mut().trained_level = 8;
    sim.step(&mut state, &Step::Train(NpcId(90105)))?;
    assert_eq!(state.main().trained_level, 8);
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
    assert!(
        state.main().completed.contains(&q(90023)),
        "delivered in time"
    );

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

/// A rogue in Highport, whose Fresh from the Reef wants a gland that spoils in ten minutes, as
/// the Undamaged Venom Sac does in thirty (the player: "Keep in mind that the venom sac is
/// timed").
fn reef_rogue() -> Settings {
    Settings::solo(
        Member {
            class: Class::Rogue,
            ..member(22)
        },
        Position::new(MapId(0), 6000.0, 2000.0),
    )
}

#[test]
fn what_a_quest_collects_spoils_from_when_it_is_looted() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, reef_rogue());
    let fresh = q(90051);
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(fresh))?;
    // No hurry to loot it: the clock starts then.
    state.time += 3600.0;
    let before = state.time;
    let work = sim.step(&mut state, &Step::Complete(fresh))?;
    let looted = state.main().spoiling[&fresh];
    // The one it wants is the last of the work, done as the step ends.
    assert_eq!(looted.since, state.time);
    assert!(looted.since > before + work.travel_seconds);
    assert!((looted.ends() - looted.since - 600.0).abs() < 0.1);
    assert!((looted.latest() - looted.since - 300.0).abs() < 0.1);
    assert_eq!(looted.noted, state.time);

    let mut handed_in = state.clone();
    sim.step(&mut handed_in, &Step::TurnIn(fresh))?;
    assert!(handed_in.main().completed.contains(&fresh));
    assert!(handed_in.main().spoiling.is_empty());

    // A wait first: gone on the way back. Any other step that would let it go fails, too.
    let mut late = state.clone();
    late.time += 500.0;
    assert_eq!(
        sim.step(&mut late, &Step::TurnIn(fresh)),
        Err(StepError::TimeExpired(fresh))
    );
    assert_eq!(
        sim.step(
            &mut late,
            &Step::GoTo(Position::new(MapId(0), 6000.0, 2000.0))
        ),
        Err(StepError::TimeExpired(fresh))
    );
    // Given up, nothing spoils any more.
    sim.step(&mut late, &Step::Abandon(fresh))?;
    assert!(late.main().spoiling.is_empty());
    Ok(())
}

#[test]
fn what_is_looted_at_another_quests_work_spoils_from_its_start() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, reef_rogue());
    let (fresh, lights_out) = (q(90051), q(90049));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90048)),
        Step::TurnIn(q(90048)),
        Step::Accept(lights_out),
        Step::Accept(fresh),
    ] {
        sim.step(&mut state, &step)?;
    }
    let before = state.time;
    sim.step(&mut state, &Step::Complete(lights_out))?;
    assert!(sim.is_complete(&state, fresh), "from one of the six");
    let looted = state.main().spoiling[&fresh];
    // Which one isn't known, so as early as it may be, but never past half its time: the
    // hand-in has to come next then, and can.
    assert_eq!(looted.since, before.max(state.time - 300.0));
    assert!(looted.latest() >= state.time);
    assert_eq!(looted.noted, state.time);
    Ok(())
}

#[test]
fn a_snapshot_with_something_that_spoils_hands_it_in_first() {
    let mut data = thornvale();
    let (fresh, letter) = (q(90051), q(90007));
    // The Abbess' Letter as Apothecary Zamah's spores: a delivery that spoils.
    if let Some(quest) = data.quests.get_mut(&letter) {
        quest.time_limit = Some(Sourced::new(2700.0, Source::Fixture));
    }
    let world = World::new(&data);
    let sim = simulator(&world, reef_rogue());
    let logged = |id: QuestId, title: &str, looted: bool| model::SnapshotQuest {
        id,
        title: title.to_owned(),
        complete: looted,
        objectives: if id == fresh {
            vec![model::SnapshotObjective {
                text: format!("Lurker Venom Gland: {}/1", u32::from(looted)),
                kind: "item".to_owned(),
                fulfilled: Some(u32::from(looted)),
                required: Some(1),
                finished: looted,
            }]
        } else {
            Vec::new()
        },
        time_left: None,
    };
    let snapshot = |log, bags| Snapshot {
        character: "Ilsa".to_owned(),
        level: 22,
        position: Some(Position::new(MapId(0), 6780.0, 2860.0)),
        log,
        bags,
        ..Snapshot::default()
    };
    let title = "Fresh from the Reef";
    // Looted, when isn't known: half its time is taken as gone.
    let restored = sim.restore(&snapshot(
        vec![logged(fresh, title, true)],
        [(ItemId(90328), 1)].into(),
    ));
    let spoiling = restored.state.main().spoiling[&fresh];
    assert_eq!((spoiling.latest(), spoiling.ends()), (0.0, 300.0));
    assert!(
        restored
            .notes
            .iter()
            .any(|note| note.contains("lasts 10 min")),
        "{:?}",
        restored.notes
    );
    // Not looted yet: nothing spoils.
    let restored = sim.restore(&snapshot(
        vec![logged(fresh, title, false)],
        [(ItemId(2589), 3)].into(),
    ));
    assert!(restored.state.main().spoiling.is_empty());

    // The delivery in the bags still: all its time left. Gone from them: out of time.
    let letter_log = || vec![logged(letter, "The Abbess' Letter", true)];
    let held = sim.restore(&snapshot(letter_log(), [(ItemId(90307), 1)].into()));
    assert_eq!(held.state.main().log[0].accepted_at, 0.0);
    let gone = sim.restore(&snapshot(letter_log(), [(ItemId(2589), 3)].into()));
    assert_eq!(gone.state.main().log[0].accepted_at, -2700.0);
    assert!(
        gone.notes.iter().any(|note| note.contains("is gone")),
        "{:?}",
        gone.notes
    );
    // An addon that doesn't list the bags can't tell.
    let unknown = sim.restore(&snapshot(letter_log(), [].into()));
    assert_eq!(unknown.state.main().log[0].accepted_at, 0.0);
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
fn quests_needing_a_profession_are_never_taken() -> TestResult {
    let mut data = thornvale();
    // Welcome to Thornvale needs Mining here. Professions aren't planned: they give little XP
    // and are done on the side.
    let welcome = data.quests.get_mut(&q(90001)).ok_or("Welcome")?;
    welcome.requirements.skill = Some(model::SkillRequirement {
        skill: model::SkillId(186),
        min: 1,
    });
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    assert!(matches!(
        sim.step(&mut state, &Step::Accept(q(90001))),
        Err(StepError::MissingProfession { .. })
    ));
    Ok(())
}

/// A quest asking for a standing is taken only with it: reputation isn't earned for a quest. The
/// player: "This plan wants me to do Magram Alliance, but it requires rep" (Friendly with the
/// Magram, a faction not followed, which counts as Neutral). A logged one is handed in once the
/// standing is reached, or the game says it is.
#[test]
fn quests_asking_for_a_standing_are_taken_only_with_it() -> TestResult {
    use model::SnapshotQuest;

    let magram = FactionId(93);
    let with = |need: fn(&mut model::Requirements)| -> TestResult<Dataset> {
        let mut data = thornvale();
        need(
            &mut data
                .quests
                .get_mut(&q(90001))
                .ok_or("Welcome")?
                .requirements,
        );
        Ok(data)
    };
    let accept = |data: &Dataset, standing: Option<f32>| {
        let world = World::new(data);
        let sim = simulator(&world, settings(ABBEY, 1));
        let mut state = sim.start();
        if let Some(standing) = standing {
            state.members[0].reputation.insert(DIGGERS, standing);
        }
        sim.step(&mut state, &Step::Accept(q(90001))).map(|_| ())
    };
    let short = |faction| {
        Err(StepError::Standing {
            quest: q(90001),
            faction,
        })
    };
    // Friendly with the Magram to hand it in: never taken.
    let magram_alliance = with(|requirements| {
        requirements.reach_standing = Some(StandingNeed {
            faction: FactionId(93),
            value: 3000,
        });
    })?;
    assert_eq!(accept(&magram_alliance, None), short(magram));
    // Unfriendly with the diggers to take it: from -3000.
    let unfriendly = with(|requirements| {
        requirements.min_standing = Some(StandingNeed {
            faction: DIGGERS,
            value: -3000,
        });
    })?;
    assert_eq!(accept(&unfriendly, Some(-3500.0)), short(DIGGERS));
    assert_eq!(accept(&unfriendly, Some(-3000.0)), Ok(()));
    // Neutral with a faction not followed: taken.
    let neutral = with(|requirements| {
        requirements.min_standing = Some(StandingNeed {
            faction: FactionId(93),
            value: 0,
        });
    })?;
    assert_eq!(accept(&neutral, None), Ok(()));
    // At most Hostile with the diggers.
    let hostile = with(|requirements| {
        requirements.max_standing = Some(StandingNeed {
            faction: DIGGERS,
            value: -3001,
        });
    })?;
    assert_eq!(accept(&hostile, Some(-3500.0)), Ok(()));
    assert_eq!(accept(&hostile, Some(-3000.0)), short(DIGGERS));

    // In the log from the game: handed in only once the game says the standing is reached.
    let world = World::new(&magram_alliance);
    let sim = simulator(&world, settings(ABBEY, 1));
    let logged = |complete| Snapshot {
        level: 1,
        xp_max: 400,
        position: Some(ABBEY),
        log: vec![SnapshotQuest {
            id: q(90001),
            title: "Welcome to Thornvale".to_owned(),
            complete,
            objectives: Vec::new(),
            time_left: None,
        }],
        ..Snapshot::default()
    };
    let mut state = sim.restore(&logged(false)).state;
    assert_eq!(
        sim.step(&mut state, &Step::TurnIn(q(90001))),
        Err(StepError::ObjectivesIncomplete(q(90001)))
    );
    // Nor is its work done: the standing isn't the quest's to earn. Doing it did nothing,
    // over and over, until the guide ran out of steps.
    assert_eq!(
        sim.step(&mut state, &Step::Complete(q(90001))).map(|_| ()),
        short(magram)
    );
    let mut state = sim.restore(&logged(true)).state;
    sim.step(&mut state, &Step::TurnIn(q(90001)))?;
    assert!(state.main().completed.contains(&q(90001)));
    Ok(())
}

#[test]
fn a_snapshot_restores_progress_and_reports_differences() -> TestResult {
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
        ..Snapshot::default()
    };
    let restored = sim.restore(&snapshot);
    let state = &restored.state;
    assert_eq!((state.main().level, state.main().xp), (3, 100));
    assert_eq!(state.main().log.len(), 3);
    assert_eq!(state.main().log[2].accepted_at, -300.0);
    assert!((state.main().log[0].progress[0] - 3.0).abs() < 1e-3);
    assert!(
        (state.main().log[1].progress[0] - 2.0).abs() < 1e-3,
        "{:?}",
        state.main().log[1]
    );
    assert!(state.main().completed.contains(&q(90001)));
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
    state.main_mut().log.retain(|active| active.id != q(90023));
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
fn a_quests_step_says_where_each_part_is_worked() -> TestResult {
    // Wolves at the Fence, wanting 6 sacks of grain too, from the farm 500 yards away.
    let mut data = thornvale();
    let quest = data.quests.get_mut(&q(90002)).ok_or("the wolves")?;
    quest.objectives.push(Objective::Collect {
        item: model::ItemId(90301),
        count: model::Sourced::new(6, model::Source::Fixture),
    });
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Accept(q(90020)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let work = |progress: Vec<f32>| -> Result<Vec<crate::ObjectiveWork>, StepError> {
        let mut state = state.clone();
        for active in &mut state.members[0].log {
            if active.id == q(90002) {
                active.progress.clone_from(&progress);
            }
        }
        Ok(sim.step(&mut state, &Step::Complete(q(90002)))?.work)
    };
    let den = data.npc(NpcId(90120)).ok_or("wolves")?.spawns.clone();
    let farm = data
        .objects
        .get(&model::ObjectId(90201))
        .ok_or("grain")?
        .spawns
        .clone();
    let both = work(vec![0.0, 0.0])?;
    let parts: Vec<(Option<usize>, bool)> = both
        .iter()
        .map(|work| (work.objective, work.spare))
        .collect();
    assert_eq!(parts, vec![(Some(0), false), (Some(1), false)]);
    assert!(den.contains(&both[0].spots[0]), "{both:?}");
    assert!(farm.contains(&both[1].spots[0]), "{both:?}");
    // The wolves killed already: where to finish them should the count come short, after the
    // grain.
    let grain = work(vec![8.0, 0.0])?;
    let parts: Vec<(Option<usize>, bool)> = grain
        .iter()
        .map(|work| (work.objective, work.spare))
        .collect();
    assert_eq!(parts, vec![(Some(1), false), (Some(0), true)]);
    assert!(den.contains(&grain[1].spots[0]), "{grain:?}");
    assert_eq!(grain[1].mobs, vec![NpcId(90120)]);
    Ok(())
}

#[test]
fn a_part_done_by_the_others_kills_is_on_their_ground() -> TestResult {
    // Brookmere Bounty with its scales first: farming 5 kills the 6 Murk Fins it wants too.
    let mut data = thornvale();
    let quest = data.quests.get_mut(&q(90008)).ok_or("the bounty")?;
    quest.objectives.reverse();
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90008)))?;
    let report = sim.step(&mut state, &Step::Complete(q(90008)))?;
    let [scales, kills] = report.work.as_slice() else {
        return Err(format!("{:?}", report.work).into());
    };
    assert!(!scales.spare && kills.spare, "{:?}", report.work);
    assert!(kills.spots.is_empty(), "{:?}", report.work);
    assert_eq!(kills.areas, scales.areas);
    Ok(())
}

#[test]
fn a_named_mob_roaming_between_spots_is_looked_for_round_them() -> TestResult {
    // Mysterious Plans' Folded Plans carried by Bandit Captain Vex alone, as Owatanka's
    // Tailspike: one of him, at any of three spots (the player: "Owatanka can spawn in many
    // places").
    let run = |spawns: Vec<Position>| -> Result<crate::StepReport, Box<dyn std::error::Error>> {
        let mut data = thornvale();
        let vex = data.npcs.get_mut(&NpcId(90125)).ok_or("Vex")?;
        vex.spawns = spawns;
        let plans = data
            .items
            .get_mut(&model::ItemId(90308))
            .ok_or("Folded Plans")?;
        plans.sources = vec![model::ItemSource::Drop {
            npc: NpcId(90125),
            chance: model::Sourced::new(
                model::DropChance {
                    chance: 1.0,
                    samples: None,
                },
                model::Source::Fixture,
            ),
        }];
        let world = World::new(&data);
        let sim = simulator(&world, settings(BROOKMERE, 7));
        let mut state = sim.start();
        Ok(sim.step(&mut state, &Step::Accept(q(90019)))?)
    };
    let mine = Position::new(MapId(0), 100.0, 150.0);
    let alone = run(vec![mine])?;
    assert!(alone.waypoints.is_empty());
    let spots = vec![
        Position::new(MapId(0), 60.0, 450.0),
        mine,
        Position::new(MapId(0), 105.0, 160.0),
        Position::new(MapId(0), 20.0, 0.0),
    ];
    let roaming = run(spots)?;
    // From Brookmere: the nearest first, then the nearest not seen yet; the two a few yards
    // apart are one.
    assert_eq!(
        roaming.waypoints,
        vec![
            mine,
            Position::new(MapId(0), 20.0, 0.0),
            Position::new(MapId(0), 60.0, 450.0),
        ]
    );
    assert_eq!(roaming.areas.len(), 3);
    assert_eq!(roaming.kills, 1);
    // Looking round takes longer than walking up to one waiting at the nearest spot: on
    // average, two thirds of the 170 yards to the next spot and a third of the 452 to the
    // last.
    let extra = roaming.seconds - alone.seconds;
    assert!((20.0..60.0).contains(&extra), "{extra}");
    Ok(())
}

#[test]
fn a_named_mob_seen_all_along_a_river_is_looked_for_along_it() -> TestResult {
    // Bandit Captain Vex seen at twelve places 30 yards apart, as QuestieDB has Ghostmaw at 169
    // along the Riverglades' river (the player: "Ghostmaw spawns anywhere along the river").
    // Twelve spawn points would make him a kind of mob, unless the item is named after him.
    let run = |name: &str| -> Result<crate::StepReport, Box<dyn std::error::Error>> {
        let mut data = thornvale();
        let vex = data.npcs.get_mut(&NpcId(90125)).ok_or("Vex")?;
        vex.spawns = (0..12)
            .map(|spawn| Position::new(MapId(0), 100.0 + 30.0 * spawn as f32, 150.0))
            .collect();
        let plans = data
            .items
            .get_mut(&model::ItemId(90308))
            .ok_or("Folded Plans")?;
        plans.name = name.to_owned();
        plans.sources = vec![model::ItemSource::Drop {
            npc: NpcId(90125),
            chance: model::Sourced::new(
                model::DropChance {
                    chance: 1.0,
                    samples: None,
                },
                model::Source::Fixture,
            ),
        }];
        let world = World::new(&data);
        let sim = simulator(&world, settings(BROOKMERE, 7));
        let mut state = sim.start();
        Ok(sim.step(&mut state, &Step::Accept(q(90019)))?)
    };
    let named = run("Bandit Captain Vex's Plans")?;
    // Looked for at spots 80 yards apart, where the 40 yards looked round each meet, from the
    // end nearer Brookmere.
    assert_eq!(
        named.waypoints,
        [370.0, 280.0, 190.0, 100.0]
            .map(|x| Position::new(MapId(0), x, 150.0))
            .to_vec()
    );
    assert_eq!(named.kills, 1);
    let kind = run("Folded Plans")?;
    assert!(kind.waypoints.is_empty(), "{:?}", kind.waypoints);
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

/// Thornvale with the Young Wolves in one camp of `count`, slow to respawn, and Wolves at the
/// Fence asking for `kills` of them; the simulator at the fence, the quest taken.
fn wolf_camp(count: u16, kills: u16) -> Result<Dataset, Box<dyn std::error::Error>> {
    let mut data = thornvale();
    let wolves = data.npcs.get_mut(&NpcId(90120)).ok_or("Young Wolf")?;
    wolves.spawns = (0..count)
        .map(|i| Position::new(MapId(0), 300.0 + 10.0 * f32::from(i), 600.0))
        .collect();
    wolves.respawn = Some(Sourced::new(600.0, Source::Fixture));
    let fence = data
        .quests
        .get_mut(&q(90002))
        .ok_or("Wolves at the Fence")?;
    fence.objectives = vec![model::Objective::Kill {
        npc: NpcId(90120),
        count: Sourced::new(kills, Source::Fixture),
    }];
    Ok(data)
}

#[test]
fn a_few_kills_leave_the_rest_of_the_camp_up() -> TestResult {
    // Three kills at a camp of ten: the next quest there finds seven up, not an empty camp
    // (four kills for one quest emptied the Bloodscalp camp for Headhunting, three hours of
    // waiting for respawns).
    let data = wolf_camp(10, 3)?;
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90001)),
        Step::TurnIn(q(90001)),
        Step::Accept(q(90002)),
        Step::Complete(q(90002)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let dead = state
        .cleared
        .iter()
        .filter(|cleared| cleared.npc == NpcId(90120))
        .count();
    assert_eq!(dead, 3);
    Ok(())
}

#[test]
fn a_camp_just_cleared_is_waited_at_by_all_its_spawns() -> TestResult {
    // Eight kills at a camp of five killed a moment ago: all five come back within a respawn,
    // so the wait is about 600 s ÷ 5 a kill, not 600 s a kill as if one stood there.
    let data = wolf_camp(5, 8)?;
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
    let now = state.time;
    state.cleared = (0..5)
        .map(|spawn| crate::Cleared {
            npc: NpcId(90120),
            spawn,
            at: now,
        })
        .collect();
    let report = sim.step(&mut state, &Step::Complete(q(90002)))?;
    assert_eq!(report.kills, 8);
    assert!(report.seconds < 1500.0, "{}", report.seconds);
    assert!(report.seconds > 600.0, "{}", report.seconds);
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
    let mage = Member {
        class: Class::Mage,
        ..member(4)
    };
    let sim = simulator(&world, Settings::solo(mage, ABBEY));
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
fn people_to_talk_to_are_visited_nearest_first() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let dwarf = Member {
        race: Race::Dwarf,
        ..member(1)
    };
    let sim = simulator(&world, Settings::solo(dwarf, ABBEY));
    // Abbey Rounds lists Magistrate Corwin in Brookmere first, then two at the abbey: the
    // abbey's two first, then Brookmere, where the step ends.
    let rounds = QuestId(90028);
    let mut state = sim.start();
    let accept = sim.step(&mut state, &Step::Accept(rounds))?;
    // Taken from Marshal Hale, where the dwarf stands: no trip to it.
    assert!(
        accept.approach_seconds.abs() < 1e-3,
        "{}",
        accept.approach_seconds
    );
    assert_eq!(accept.began, Some(ABBEY), "began where the dwarf stood");
    let report = sim.step(&mut state, &Step::Complete(rounds))?;
    assert_eq!(report.position, Position::new(MapId(0), 1400.0, 300.0));
    // It began at the abbey, a thousand yards from Brookmere, where it ended: a step after
    // it starts from Brookmere, but one before it goes to the abbey.
    let began = report.began.ok_or("began somewhere")?;
    assert!(
        began.distance(&ABBEY).is_some_and(|yards| yards < 100.0),
        "{began:?}"
    );
    // Its approach is the few steps to the first of them; the travel goes on to Brookmere.
    assert!(
        report.approach_seconds > 0.0 && report.approach_seconds * 10.0 < report.travel_seconds,
        "approach {} of travel {}",
        report.approach_seconds,
        report.travel_seconds
    );
    let order = crate::visit_order(
        &data,
        data.quest(rounds).ok_or("Abbey Rounds")?,
        ABBEY,
        &[0, 1, 2],
    )
    .ok_or("all talks")?;
    assert_eq!(
        order.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [2, 1, 0]
    );
    Ok(())
}

#[test]
fn an_escort_goes_at_the_npcs_pace_after_a_wait() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let gnome = Member {
        race: Race::Gnome,
        ..member(1)
    };
    let model = TimeModel::default();
    let walk = Simulator::new(&world, Settings::solo(gnome.clone(), ABBEY), model.clone());
    let fizzwick = Position::new(MapId(0), 420.0, 420.0);
    let farm = Position::new(MapId(0), 900.0, 420.0);
    let escort = QuestId(90027);
    // Accepted from Fizzwick, then walked away from him: the escort starts back at him.
    let mut state = walk.start();
    walk.step(&mut state, &Step::Accept(escort))?;
    walk.step(
        &mut state,
        &Step::GoTo(Position::new(MapId(0), 420.0, 200.0)),
    )?;
    let report = walk.step(&mut state, &Step::Complete(escort))?;
    assert_eq!(report.position, farm);
    let back = walk
        .travel_time(&state, &Position::new(MapId(0), 420.0, 200.0), &fizzwick)
        .ok_or("a way back")?;
    let (length, _) = walk
        .network(&state)
        .run_way(&fizzwick, &farm)
        .ok_or("a way to the farm")?;
    let expected = back
        + model.escort_wait_seconds
        + length / model.escort_speed
        + model.escort_script_seconds;
    assert!(
        (report.seconds - expected).abs() < 1.0,
        "{} s, expected {expected} s",
        report.seconds
    );
    // Far slower than running there.
    let run = walk.travel_time(&state, &fizzwick, &farm).ok_or("a run")?;
    assert!(report.seconds > back + 2.0 * run);
    walk.step(&mut state, &Step::TurnIn(escort))?;
    Ok(())
}

#[test]
fn spells_are_cast_right_where_you_are() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(
        &world,
        Settings::solo(
            Member {
                race: Race::NightElf,
                ..member(1)
            },
            ABBEY,
        ),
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
    assert!(state.main().completed.contains(&rite));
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
            Settings::solo(
                Member {
                    race,
                    flights,
                    ..member(1)
                },
                BROOKMERE,
            ),
        )
        .start()
        .main()
        .flights
        .clone()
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
        Settings::solo(
            Member {
                flights: FlightAccess::Known(Default::default()),
                ..member(5)
            },
            BROOKMERE,
        ),
    );
    let highport = Position::new(MapId(0), 5980.0, 2020.0);
    let state = sim.start();
    assert!(state.main().flights.is_empty());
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
    assert!(state.main().flights.contains(&model::TaxiNodeId(901)));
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

#[test]
fn a_mixed_pair_takes_its_own_class_quests_and_shares_kills_by_level() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let mage = Member {
        class: Class::Mage,
        ..member(4)
    };
    let sim = simulator(
        &world,
        Settings {
            members: Members::new(vec![member(5), mage])?,
            start: ABBEY,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        },
    );
    let mut state = sim.start();
    // Class quests: each takes its own, and the other comes along.
    let report = sim.step(&mut state, &Step::Accept(q(90009)))?;
    let took_part: Vec<bool> = report.members.iter().map(|m| m.took_part).collect();
    assert_eq!(took_part, [true, false]);
    sim.step(&mut state, &Step::Accept(q(90010)))?;
    assert!(state.members[0].has(q(90009)) && !state.members[1].has(q(90009)));
    assert!(state.members[1].has(q(90010)) && !state.members[0].has(q(90010)));
    // The mage trainer trains only the mage.
    for character in &mut state.members {
        character.trained_level = 1;
    }
    sim.step(&mut state, &Step::Train(NpcId(90106)))?;
    let trained: Vec<u8> = state.members.iter().map(|c| c.trained_level).collect();
    assert_eq!(trained, [1, 4]);
    // Kills: shared credit, and XP worked out at level 5, shared 5 to 4.
    sim.step(&mut state, &Step::Accept(q(90020)))?;
    let before: Vec<u32> = state.members.iter().map(|c| c.xp).collect();
    let report = sim.step(&mut state, &Step::Complete(q(90020)))?;
    assert!(sim.is_complete(&state, q(90020)));
    let gained: Vec<u32> = state
        .members
        .iter()
        .zip(&before)
        .map(|(c, before)| c.xp - before)
        .collect();
    let reported: Vec<u32> = report.members.iter().map(|m| m.xp_gained).collect();
    assert_eq!(reported, gained);
    assert_eq!(report.xp_gained, gained[0], "the main's");
    let ratio = gained[0] as f32 / gained[1] as f32;
    assert!((ratio - 1.25).abs() < 0.15, "{gained:?}");
    // One hearthstone home for both, or none.
    state.members[1].bind = Some(BROOKMERE);
    assert_eq!(
        sim.step(&mut state, &Step::Hearth),
        Err(StepError::BindsDiffer)
    );
    Ok(())
}

/// Two copies of a level-`level` Human Warrior.
fn pair(start: Position, level: u8) -> Settings {
    Settings {
        members: Members::copies(member(level), 2),
        start,
        dungeon_runs: Default::default(),
        auction_house: Default::default(),
    }
}

#[test]
fn each_character_talks_to_the_npc_itself() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let model = TimeModel::default();
    let accept = |settings: Settings| -> Result<f32, StepError> {
        let sim = simulator(&world, settings);
        let mut state = sim.start();
        Ok(sim.step(&mut state, &Step::Accept(q(90001)))?.seconds)
    };
    let solo = accept(settings(ABBEY, 1))?;
    let duo = accept(pair(ABBEY, 1))?;
    // The same walk, then a second accept after switching windows.
    let extra = model.accept_seconds + model.switch_seconds;
    assert!((duo - solo - extra).abs() < 1e-3, "{solo} then {duo}");
    Ok(())
}

#[test]
fn drops_are_only_killed_for_who_still_needs_them() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let kills = |settings: Settings, done_by_second: bool| -> Result<(u32, Vec<bool>), StepError> {
        let sim = simulator(&world, settings);
        let mut state = sim.start();
        if done_by_second && let Some(second) = state.members.get_mut(1) {
            second.completed.insert(q(90020));
        }
        let accepted = sim.step(&mut state, &Step::Accept(q(90020)))?;
        let report = sim.step(&mut state, &Step::Complete(q(90020)))?;
        assert!(sim.is_complete(&state, q(90020)));
        Ok((
            report.kills,
            accepted.members.iter().map(|m| m.took_part).collect(),
        ))
    };
    let (solo, _) = kills(settings(ABBEY, 2), false)?;
    let (both, took_part) = kills(pair(ABBEY, 2), false)?;
    assert_eq!(took_part, [true, true]);
    // Wolf Pelts: the second has done it, so only the main's six pelts drop.
    let (one, took_part) = kills(pair(ABBEY, 2), true)?;
    assert_eq!(took_part, [true, false]);
    assert!(one.abs_diff(solo) <= 1, "{one} kills, {solo} alone");
    assert!(both >= 2 * solo - 1, "{both} kills for two, {solo} alone");
    Ok(())
}

#[test]
fn an_item_needed_once_drops_for_everyone() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    // The Bandit Captain's Seal: one each, a quarter of the bandits drop it.
    let kills = |settings: Settings| -> Result<u32, StepError> {
        let sim = simulator(&world, settings);
        let mut state = sim.start();
        for character in &mut state.members {
            character.completed.insert(q(90033));
        }
        sim.step(&mut state, &Step::Accept(q(90035)))?;
        let report = sim.step(&mut state, &Step::Complete(q(90035)))?;
        assert!(sim.is_complete(&state, q(90035)));
        assert!(
            state
                .members
                .iter()
                .all(|character| character.has(q(90035)))
        );
        Ok(report.kills)
    };
    let solo = kills(settings(ABBEY, 6))?;
    let both = kills(pair(ABBEY, 6))?;
    assert!(solo >= 3, "{solo} kills for a quarter chance");
    assert!(
        both.abs_diff(solo) <= 1,
        "{both} kills for two, {solo} alone"
    );
    Ok(())
}

#[test]
fn a_quest_starting_drop_mostly_drops_for_everyone() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    // Folded Plans start Mysterious Plans: 8% of the bandits drop them.
    let kills = |settings: Settings| -> Result<u32, StepError> {
        let sim = simulator(&world, settings);
        let mut state = sim.start();
        let report = sim.step(&mut state, &Step::Accept(q(90019)))?;
        assert!(
            state
                .members
                .iter()
                .all(|character| character.has(q(90019)))
        );
        Ok(report.kills)
    };
    let solo = kills(settings(ABBEY, 5))?;
    let both = kills(pair(ABBEY, 5))?;
    // A pair needs 1 + 0.25 of them, not 2.
    let expected = solo as f32 * (1.0 + (1.0 - TimeModel::default().starter_for_all));
    assert!(
        (both as f32 - expected).abs() <= 2.0,
        "{both} kills for two, {solo} alone"
    );
    assert!(both < 2 * solo - 2, "{both} kills for two, {solo} alone");
    Ok(())
}

#[test]
fn a_starting_item_the_quest_asks_for_is_held() -> TestResult {
    // Mysterious Plans asking for the Folded Plans that start it, as Mirage Mirror does ("Find
    // someone in the Badlands that would be interested in this discovery"): taken, it is done.
    let mut data = thornvale();
    let plans = data.quests.get_mut(&q(90019)).ok_or("Mysterious Plans")?;
    plans.objectives = vec![model::Objective::Collect {
        item: model::ItemId(90308),
        count: model::Sourced::new(1, model::Source::Fixture),
    }];
    let world = World::new(&data);
    let sim = simulator(&world, settings(BROOKMERE, 5));
    let mut state = sim.start();
    let report = sim.step(&mut state, &Step::Accept(q(90019)))?;
    assert!(
        sim.is_complete(&state, q(90019)),
        "the plans are in the bag"
    );
    assert_eq!(
        report
            .hunted
            .iter()
            .map(|(npc, _)| *npc)
            .collect::<Vec<_>>(),
        [NpcId(90124)],
        "the bandits hunted for them, for the guide's target"
    );
    Ok(())
}

#[test]
fn a_sure_quest_starter_drops_for_everyone() -> TestResult {
    // The Folded Plans as a named mob's starter would be: every kill gives them, to everyone
    // in the group (the player: "All of those quest items have 100% and drop for everyone in
    // the party").
    let mut data = thornvale();
    let plans = data
        .items
        .get_mut(&model::ItemId(90308))
        .ok_or("Folded Plans")?;
    plans.sources = vec![model::ItemSource::Drop {
        npc: model::NpcId(90124),
        chance: model::Sourced::new(model::DropChance::certain(), model::Source::Fixture),
    }];
    let world = World::new(&data);
    let kills = |settings: Settings| -> Result<u32, StepError> {
        let sim = simulator(&world, settings);
        let mut state = sim.start();
        Ok(sim.step(&mut state, &Step::Accept(q(90019)))?.kills)
    };
    assert_eq!(kills(settings(ABBEY, 5))?, 1);
    assert_eq!(kills(pair(ABBEY, 5))?, 1, "one kill for both");
    Ok(())
}

#[test]
fn a_drop_is_farmed_from_every_kind_at_its_camp() -> TestResult {
    // Kobold Diggers work among the Kobold Laborers and carry candles as often: the candles
    // come from both, sooner than from the laborers alone (the player, of Satyr Horns: "they
    // drop from many different satyrs").
    // Diggers of these levels, when there are any.
    let candles =
        |diggers: Option<(u8, u8)>| -> Result<(f32, Vec<NpcId>), Box<dyn std::error::Error>> {
            let mut data = thornvale();
            if let Some((min, max)) = diggers {
                let laborer = data.npcs.get(&NpcId(90121)).ok_or("laborer")?.clone();
                let digger = model::Npc {
                    id: NpcId(90199),
                    name: "Kobold Digger".to_owned(),
                    level: model::LevelRange { min, max },
                    spawns: laborer
                        .spawns
                        .iter()
                        .map(|spawn| Position::new(spawn.map, spawn.x + 10.0, spawn.y + 10.0))
                        .collect(),
                    ..laborer
                };
                data.npcs.insert(digger.id, digger);
                data.items
                    .get_mut(&model::ItemId(90304))
                    .ok_or("candle")?
                    .sources
                    .push(model::ItemSource::Drop {
                        npc: NpcId(90199),
                        chance: model::Sourced::new(
                            model::DropChance::new(0.45, Some(2100)),
                            model::Source::Fixture,
                        ),
                    });
            }
            let world = World::new(&data);
            let sim = simulator(&world, settings(ABBEY, 3));
            let mut state = sim.start();
            state.main_mut().completed.insert(q(90002));
            sim.step(&mut state, &Step::Accept(q(90004)))?;
            let report = sim.step(&mut state, &Step::Complete(q(90004)))?;
            let hunted = report.hunted.iter().map(|(npc, _)| *npc).collect();
            Ok((report.seconds, hunted))
        };
    let (alone, hunted) = candles(None)?;
    assert_eq!(hunted, [NpcId(90121)]);
    // Diggers far above the level 3 character (orange, 6 to 7) are left alone while the
    // laborers drop candles too (the player, at 30 among level 34-35 Sparkleshell Snappers:
    // "I'm being told to kill mobs in a camp that has 34-35 when I'm 30").
    let (_, hunted) = candles(Some((6, 7)))?;
    assert_eq!(hunted, [NpcId(90121)]);
    let (both, hunted) = candles(Some((3, 4)))?;
    assert_eq!(
        hunted,
        [NpcId(90121), NpcId(90199)],
        "both kinds, for the guide's list"
    );
    assert!(both < alone, "{both} s with the diggers, {alone} s without");
    Ok(())
}

#[test]
fn work_the_data_doesnt_list_is_never_planned() -> TestResult {
    // Wolves at the Fence as QuestieDB would give one of Forever's own quests: no objectives,
    // handed in where taken (the player: "my tester didn't see it as a task to do").
    let mut data = thornvale();
    let wolves = data
        .quests
        .get_mut(&q(90002))
        .ok_or("Wolves at the Fence")?;
    wolves.objectives.clear();
    wolves.tags.push(model::QuestTag::UnknownWork);
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 2));
    let mut state = sim.start();
    state.main_mut().completed.insert(q(90001));
    assert_eq!(
        sim.step(&mut state, &Step::Accept(q(90002))),
        Err(StepError::UnknownWork(q(90002)))
    );
    // Taken in game: not done until the game says so, and never worked on.
    let taken = |finished: bool| crate::ActiveQuest {
        id: q(90002),
        progress: Vec::new(),
        accepted_at: 0.0,
        finished,
        found: true,
    };
    state.main_mut().log.push(taken(false));
    assert_eq!(
        sim.step(&mut state.clone(), &Step::Complete(q(90002))),
        Err(StepError::UnknownWork(q(90002)))
    );
    assert_eq!(
        sim.step(&mut state.clone(), &Step::TurnIn(q(90002))),
        Err(StepError::ObjectivesIncomplete(q(90002)))
    );
    state.main_mut().log[0] = taken(true);
    sim.step(&mut state, &Step::TurnIn(q(90002)))?;
    assert!(state.main().completed.contains(&q(90002)));
    Ok(())
}

#[test]
fn each_character_uses_its_own_quest_object() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let mage = Member {
        class: Class::Mage,
        ..member(4)
    };
    // Arcane Study, for mages: the warrior has no part in it, a second mage does.
    let study = |second: Member| -> Result<(f32, State), Box<dyn std::error::Error>> {
        let sim = simulator(
            &world,
            Settings {
                members: Members::new(vec![mage.clone(), second])?,
                start: ABBEY,
                dungeon_runs: Default::default(),
                auction_house: Default::default(),
            },
        );
        let mut state = sim.start();
        sim.step(&mut state, &Step::Accept(q(90010)))?;
        let report = sim.step(&mut state, &Step::Complete(q(90010)))?;
        assert!(sim.is_complete(&state, q(90010)));
        Ok((report.seconds, state))
    };
    let (with_warrior, state) = study(member(4))?;
    assert!(!state.members[1].has(q(90010)));
    let (with_mage, state) = study(mage.clone())?;
    assert!(state.members.iter().all(|c| c.has(q(90010))));
    // One more use, at least.
    let interact = TimeModel::default().interact_seconds;
    assert!(
        with_mage >= with_warrior + interact - 1e-3,
        "{with_mage} s for two mages, {with_warrior} s with a warrior"
    );
    Ok(())
}

#[test]
fn each_character_casts_its_own_spells() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let elf = Member {
        race: Race::NightElf,
        ..member(1)
    };
    let sim = simulator(
        &world,
        Settings {
            members: Members::copies(elf, 2),
            start: ABBEY,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        },
    );
    let rite = QuestId(90026);
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(rite))?;
    let report = sim.step(&mut state, &Step::Complete(rite))?;
    // Two casts each, one after the other.
    let model = TimeModel::default();
    let expected = 2.0 * (2.0 * model.cast_seconds + model.switch_seconds);
    assert!(
        (report.seconds - expected).abs() < 1e-3,
        "{}",
        report.seconds
    );
    assert!(sim.is_complete(&state, rite));
    Ok(())
}

#[test]
fn a_group_restores_from_a_snapshot_each() -> TestResult {
    use model::Snapshot;

    let data = thornvale();
    let world = World::new(&data);
    let plan = Settings {
        members: Members::new(vec![
            member(1),
            Member {
                class: Class::Mage,
                ..member(1)
            },
        ])?,
        start: ABBEY,
        dungeon_runs: Default::default(),
        auction_house: Default::default(),
    };
    let warrior = Snapshot {
        character: "Brannoc".to_owned(),
        race: Some(Race::Human),
        class: Some(Class::Warrior),
        level: 5,
        xp_max: 2800,
        position: Some(BROOKMERE),
        completed: [q(90001)].into(),
        hearth_cooldown: 600.0,
        ..Snapshot::default()
    };
    let mage = Snapshot {
        character: "Ilsa".to_owned(),
        race: Some(Race::Dwarf),
        class: Some(Class::Mage),
        level: 3,
        xp_max: 1400,
        // Across the valley: the plan starts with her beside the main anyway.
        position: Some(ABBEY),
        completed: [q(90002)].into(),
        ..Snapshot::default()
    };
    let settings = crate::group_settings_from(&[Some(&warrior), Some(&mage)], &plan)?;
    // What each snapshot knows better, and the main's place.
    assert_eq!(settings.members[1].race, Race::Dwarf);
    assert_eq!(settings.start, BROOKMERE);
    let sim = simulator(&world, settings);
    let restored = sim.restore_group(&[Some(&warrior), Some(&mage)]);
    let state = &restored.state;
    assert_eq!(state.position, BROOKMERE);
    let levels: Vec<u8> = state.members.iter().map(|c| c.level).collect();
    assert_eq!(levels, [5, 3]);
    assert!(state.members[0].completed.contains(&q(90001)));
    assert!(state.members[1].completed.contains(&q(90002)));
    assert_eq!(state.members[0].hearth_ready_at, 600.0);
    assert_eq!(state.members[1].hearth_ready_at, 0.0);
    // Notes say whose they are, and that the mage is elsewhere.
    assert!(
        restored
            .notes
            .iter()
            .any(|note| note.starts_with("Ilsa is ") && note.contains("yards from Brannoc")),
        "{:?}",
        restored.notes
    );
    // A snapshot of the other faction can't join the group.
    let orc = Snapshot {
        race: Some(Race::Orc),
        ..mage.clone()
    };
    assert!(crate::group_settings_from(&[Some(&warrior), Some(&orc)], &plan).is_err());
    Ok(())
}

#[test]
fn a_group_bound_at_one_inn_hearths_together() -> TestResult {
    use model::Snapshot;

    // Both set their hearthstones with Innkeeper Bess, each standing somewhere else: the
    // snapshots' binds are a yard apart, but it is one inn (the player: "I was told to zep and
    // fly to Freewind Post from Undercity even though I have my HS there").
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, pair(ABBEY, 5));
    let bound = |character: &str, x: f32, y: f32| Snapshot {
        character: character.to_owned(),
        level: 5,
        xp_max: 2800,
        position: Some(ABBEY),
        bind: Some("Brookmere".to_owned()),
        bind_position: Some(Position::new(MapId(0), x, y)),
        ..Snapshot::default()
    };
    let (first, second) = (
        bound("Brannoc", 1405.2, 318.9),
        bound("Osric", 1406.0, 319.6),
    );
    let mut state = sim.restore_group(&[Some(&first), Some(&second)]).state;
    let bess = Position::new(MapId(0), 1410.0, 320.0);
    let binds: Vec<Option<Position>> = state.members.iter().map(|c| c.bind).collect();
    assert_eq!(binds, [Some(bess), Some(bess)]);
    sim.step(&mut state, &Step::Hearth)?;
    assert_eq!(state.position, bess);
    // Bound with no innkeeper near (one the data lacks): where it was set.
    let elsewhere = bound("Brannoc", 900.0, 900.0);
    let restored = sim.restore_group(&[Some(&elsewhere), None]);
    assert_eq!(
        restored.state.members[0].bind,
        Some(Position::new(MapId(0), 900.0, 900.0))
    );
    Ok(())
}

#[test]
fn predictions_are_each_characters_own() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(
        &world,
        Settings {
            members: Members::new(vec![
                member(4),
                Member {
                    class: Class::Mage,
                    ..member(4)
                },
            ])?,
            start: ABBEY,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        },
    );
    let (_, reports) = sim
        .run(&[
            Step::Accept(q(90009)),
            Step::Accept(q(90010)),
            Step::Accept(q(90001)),
            Step::TurnIn(q(90001)),
        ])
        .map_err(|(index, error)| format!("step {index}: {error}"))?;
    let mage = crate::Predictions::for_member("pair", 1, None, &reports, 1);
    let accepted: Vec<QuestId> = mage.accepts.iter().map(|(id, ..)| *id).collect();
    assert_eq!(
        accepted,
        [q(90010), q(90001)],
        "not the warrior's class quest"
    );
    assert_eq!(mage.turn_ins.len(), 1);
    assert!(mage.rewards[&q(90001)] > 0);
    // The main's are what they always were.
    assert_eq!(
        crate::Predictions::from_reports("pair", 1, None, &reports),
        crate::Predictions::for_member("pair", 1, None, &reports, 0)
    );
    Ok(())
}

#[test]
fn mages_teleport_and_open_portals_for_the_group() -> TestResult {
    use crate::Ride;

    let data = thornvale();
    let world = World::new(&data);
    let mage = |level| Member {
        class: Class::Mage,
        flights: FlightAccess::None,
        ..member(level)
    };
    let warrior = |level| Member {
        flights: FlightAccess::None,
        ..member(level)
    };
    let highport = Position::new(MapId(0), 6000.0, 2000.0);
    // The rides of a trip from Brookmere to Highport.
    let rides = |members: Vec<Member>| -> Result<Vec<Ride>, Box<dyn std::error::Error>> {
        let sim = simulator(
            &world,
            Settings {
                members: Members::new(members)?,
                start: BROOKMERE,
                dungeon_runs: Default::default(),
                auction_house: Default::default(),
            },
        );
        let mut state = sim.start();
        Ok(sim.step(&mut state, &Step::GoTo(highport))?.rides)
    };
    let teleported = |rides: &[Ride], spell: &str| {
        rides
            .iter()
            .any(|ride| matches!(ride, Ride::Teleport { spell: name, .. } if name == spell))
    };
    // A mage from level 4 teleports; before that it takes the boat.
    assert!(teleported(&rides(vec![mage(4)])?, "Teleport: Highport"));
    assert!(!teleported(&rides(vec![mage(3)])?, "Teleport: Highport"));
    // A teleport takes only its caster: with a warrior along, the group sails.
    let pair = rides(vec![mage(5), warrior(5)])?;
    assert!(
        !pair
            .iter()
            .any(|ride| matches!(ride, Ride::Teleport { .. })),
        "{pair:?}"
    );
    // Two mages both teleport.
    assert!(teleported(
        &rides(vec![mage(5), mage(5)])?,
        "Teleport: Highport"
    ));
    // From level 6 the mage opens a portal for everyone.
    assert!(teleported(
        &rides(vec![warrior(6), mage(6)])?,
        "Portal: Highport"
    ));
    Ok(())
}

#[test]
fn one_goes_off_alone_until_everyone_hearths() -> TestResult {
    use crate::Ride;

    let data = thornvale();
    let world = World::new(&data);
    let mage = Member {
        class: Class::Mage,
        flights: FlightAccess::None,
        ..member(5)
    };
    let warrior = Member {
        flights: FlightAccess::None,
        ..member(5)
    };
    let sim = simulator(
        &world,
        Settings {
            members: Members::new(vec![warrior, mage.clone()])?,
            start: BROOKMERE,
            dungeon_runs: Default::default(),
            auction_house: Default::default(),
        },
    );
    let highport = Position::new(MapId(0), 6000.0, 2000.0);
    let mut state = sim.start();
    // The mage teleports off alone; the warrior stays in Brookmere.
    let report = sim.step(&mut state, &Step::Alone(1, Box::new(Step::GoTo(highport))))?;
    assert!(
        report
            .rides
            .iter()
            .any(|ride| matches!(ride, Ride::Teleport { .. })),
        "{:?}",
        report.rides
    );
    assert!(report.seconds < 60.0, "{}", report.seconds);
    assert_eq!(state.position, BROOKMERE);
    assert_eq!(state.away.map(|away| away.member), Some(1));
    let took_part: Vec<bool> = report.members.iter().map(|m| m.took_part).collect();
    assert_eq!(took_part, [false, true]);
    // Nothing else until they're together again, the warrior alone included.
    assert_eq!(
        sim.step(&mut state.clone(), &Step::Accept(q(90008))),
        Err(StepError::Apart(1))
    );
    assert_eq!(
        sim.step(
            &mut state.clone(),
            &Step::Alone(0, Box::new(Step::GoTo(ABBEY)))
        ),
        Err(StepError::Apart(1))
    );
    // Or it comes back by its own way, the boat from Highport, to where the warrior waits:
    // they're together again.
    let mut back = state.clone();
    let report = sim.step(&mut back, &Step::Alone(1, Box::new(Step::GoTo(BROOKMERE))))?;
    assert!(report.rejoined);
    assert_eq!(back.away, None);
    assert_eq!(back.position, BROOKMERE);
    assert!(
        report
            .rides
            .iter()
            .all(|ride| !matches!(ride, Ride::Teleport { .. })),
        "{:?}",
        report.rides
    );
    sim.step(&mut back, &Step::GoTo(ABBEY))?;
    // The hearth brings everyone home. The warrior waits at the inn, so only the mage hearths
    // back and the warrior keeps its hearthstone (the player: "It was a split with the mage,
    // who should teleport and then hearth back"); the way back without it is the mage's.
    let before = state.time;
    let report = sim.step(&mut state, &Step::Hearth)?;
    assert_eq!(state.away, None);
    assert_eq!(state.position, BROOKMERE);
    let took_part: Vec<bool> = report.members.iter().map(|m| m.took_part).collect();
    assert_eq!(took_part, [false, true]);
    assert!(
        state.members[0].hearth_ready_at <= before,
        "the warrior's is ready"
    );
    assert!(
        state.members[1].hearth_ready_at > state.time,
        "the mage's cools down"
    );
    assert!(
        report
            .run_instead_seconds
            .is_some_and(|seconds| seconds > 60.0),
        "from Highport: {:?}",
        report.run_instead_seconds
    );

    // Alone, a step alone is just the step.
    let solo = simulator(&world, Settings::solo(mage, BROOKMERE));
    let mut state = solo.start();
    solo.step(&mut state, &Step::Alone(0, Box::new(Step::GoTo(highport))))?;
    assert_eq!(state.position, highport);
    assert_eq!(state.away, None);
    Ok(())
}

const BARROW: Position = Position::new(MapId(0), 200.0, 800.0);

#[test]
fn a_dungeon_run_does_whats_inside_and_takes_the_quests_started_inside() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, pair(ABBEY, 6));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90029)),
        Step::TurnIn(q(90029)),
        Step::Accept(q(90030)),
        Step::Accept(q(90031)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let before = state.clone();
    let report = sim.step(&mut state, &Step::Dungeon(model::DungeonId(9101)))?;
    // The way there and an hour at the dungeon.
    assert!(report.seconds > 3600.0, "{}", report.seconds);
    assert!(report.seconds < 3900.0, "{}", report.seconds);
    assert_eq!(state.position, BARROW);
    assert_eq!(report.kills, 40);
    // 40 elites of level 6 to 8, shared by five: about 44 XP each a kill at level 6.
    for member in &report.members {
        assert!(
            (1400..2200).contains(&member.xp_gained),
            "{}",
            member.xp_gained
        );
    }
    for character in &state.members {
        assert!(character.xp > before.main().xp);
        // The boss's locket starts its quest, taken inside, and so does the captive at the
        // end, whose escort out is done on the same run (Willix the Importer's).
        assert!(character.has(q(90032)));
        assert!(character.has(q(90047)));
    }
    assert!(sim.is_complete(&state, q(90030)));
    assert!(sim.is_complete(&state, q(90031)));
    assert!(sim.is_complete(&state, q(90047)));
    assert_eq!(
        report.done_inside,
        [(q(90030), 0), (q(90031), 0), (q(90047), 0)]
    );
    assert_eq!(report.started, [q(90032), q(90047)]);
    for step in [
        Step::TurnIn(q(90030)),
        Step::TurnIn(q(90031)),
        Step::TurnIn(q(90047)),
        Step::TurnIn(q(90032)),
        Step::Accept(q(90033)),
        Step::TurnIn(q(90033)),
    ] {
        sim.step(&mut state, &step)?;
    }
    Ok(())
}

#[test]
fn a_summoned_boss_needs_its_item_which_one_gets_and_keeps() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, pair(ABBEY, 7));
    let crypt = model::DungeonId(9102);
    let (horn, gruk) = (ItemId(90324), NpcId(90126));
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90029)),
        Step::TurnIn(q(90029)),
        Step::Accept(q(90034)),
    ] {
        sim.step(&mut state, &step)?;
    }
    // Without the Barrow Horn, Crypt Lord Vexx doesn't come: the run leaves him to do.
    let mut without = state.clone();
    let report = sim.step(&mut without, &Step::Dungeon(crypt))?;
    assert!(report.done_inside.is_empty(), "{:?}", report.done_inside);
    assert!(without.members.iter().all(|character| {
        character
            .active(q(90034))
            .is_some_and(|active| active.progress[1] < 1.0)
    }));
    // A route from before these were two steps: both in one.
    let mut at_once = state.clone();
    let report = sim.step(&mut at_once, &Step::Fetch(horn))?;
    assert!(report.hunted.iter().any(|(npc, _)| *npc == gruk));
    assert!(at_once.main().held.contains(&horn));
    // Got first: Gruk the Breaker's Cracked Horn, one for the group, which the main keeps.
    let cracked = ItemId(90325);
    let report = sim.step(&mut state, &Step::Fetch(cracked))?;
    assert!(report.hunted.iter().any(|(npc, _)| *npc == gruk));
    assert!(report.members.iter().all(|member| member.took_part));
    assert!(state.main().held.contains(&cracked));
    assert!(!state.members[1].held.contains(&cracked));
    assert!(matches!(
        sim.step(&mut state.clone(), &Step::Fetch(cracked)),
        Err(StepError::Held(item)) if item == cracked
    ));
    // Then the horn, made of it at the Old Cairn with no kill. The main keeps it.
    let report = sim.step(&mut state, &Step::Fetch(horn))?;
    assert_eq!(state.position, Position::new(MapId(0), 130.0, 180.0));
    assert!(report.hunted.is_empty());
    assert_eq!(report.from_bags, [cracked]);
    assert!(state.main().held.contains(&horn) && !state.main().held.contains(&cracked));
    assert!(!state.members[1].held.contains(&horn));
    // With the horn, no other to make it from.
    assert!(matches!(
        sim.step(&mut state.clone(), &Step::Fetch(cracked)),
        Err(StepError::Held(item)) if item == horn
    ));
    // One is enough: a second is refused, and neither the dungeon nor the run uses it up.
    assert!(matches!(
        sim.step(&mut state.clone(), &Step::Fetch(horn)),
        Err(StepError::Held(item)) if item == horn
    ));
    let report = sim.step(&mut state, &Step::Dungeon(crypt))?;
    assert_eq!(report.done_inside, [(q(90034), 1)]);
    assert!(state.main().held.contains(&horn));
    // An item that summons nothing.
    let dust = ItemId(90315);
    assert!(matches!(
        sim.step(&mut state, &Step::Fetch(dust)),
        Err(StepError::SummonsNothing(item)) if item == dust
    ));
    Ok(())
}

#[test]
fn a_snapshot_holds_what_its_bags_have_that_the_plan_counts_on() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, pair(ABBEY, 7));
    let (horn, cracked, gruk) = (ItemId(90324), ItemId(90325), NpcId(90126));
    let linen = ItemId(2589);
    let character = |name: &str| Snapshot {
        character: name.to_owned(),
        level: 7,
        xp_max: 4500,
        position: Some(ABBEY),
        ..Snapshot::default()
    };
    // The second character looted a Cracked Horn before: it makes the Barrow Horn at the Old
    // Cairn, with no hunt for Gruk, and keeps it. Linen is nothing the plan counts on.
    let main = character("Brannoc");
    let other = Snapshot {
        bags: [(cracked, 1), (linen, 20)].into(),
        ..character("Ilsa")
    };
    let mut state = sim.restore_group(&[Some(&main), Some(&other)]).state;
    assert!(state.members[0].held.is_empty());
    assert_eq!(state.members[1].held, [cracked].into());
    let report = sim.step(&mut state, &Step::Fetch(horn))?;
    assert!(report.hunted.iter().all(|(npc, _)| *npc != gruk), "no hunt");
    assert_eq!(report.from_bags, [cracked]);
    assert_eq!(state.position, Position::new(MapId(0), 130.0, 180.0));
    assert_eq!(state.members[1].held, [horn].into(), "the horn made of it");
    assert!(state.members[0].held.is_empty());
    // The horn itself in the main's bank: held, as the group has one, with a note to take it
    // out. A Cracked Horn in the bank would count too; a quest's starter there wouldn't.
    let banked = Snapshot {
        bank: [(horn, 1)].into(),
        ..character("Brannoc")
    };
    let restored = sim.restore_group(&[Some(&banked), None]);
    assert_eq!(restored.state.main().held, [horn].into());
    assert!(
        restored
            .notes
            .iter()
            .any(|note| note.contains("Barrow Horn is in the bank")),
        "{:?}",
        restored.notes
    );
    assert!(matches!(
        sim.step(&mut restored.state.clone(), &Step::Fetch(horn)),
        Err(StepError::Held(item)) if item == horn
    ));
    Ok(())
}

#[test]
fn a_pasted_character_is_read_with_openmaps_flight_points_and_the_items_that_count() {
    let data = thornvale();
    let world = World::new(&data);
    let (horn, cracked, linen) = (ItemId(90324), ItemId(90325), ItemId(2589));
    let pasted = Snapshot {
        flights: [model::TaxiNodeId(902)].into(),
        // OpenMap's record: by name. One no flight point has is left out.
        flight_names: ["Brookmere".to_owned(), "Nowhere".to_owned()].into(),
        bags: [(cracked, 1), (linen, 20)].into(),
        bank: [(horn, 1), (linen, 40)].into(),
        ..Snapshot::default()
    };
    let read = crate::resolved(&pasted, &world);
    assert_eq!(
        read.flights,
        [model::TaxiNodeId(901), model::TaxiNodeId(902)].into()
    );
    assert!(read.flight_names.is_empty());
    assert_eq!(read.bags, [(cracked, 1)].into(), "linen counts for nothing");
    assert_eq!(read.bank, [(horn, 1)].into());
}

#[test]
fn a_flight_point_learned_without_its_map_counts() {
    // The first talk to a flight master teaches its flight point and opens no map: the addon
    // keeps the flight master. Highport's teaches 902; a weaponsmith and an NPC not in the data
    // teach none.
    let data = thornvale();
    let world = World::new(&data);
    let pasted = Snapshot {
        flight_masters: [NpcId(90111), NpcId(90113), NpcId(1)].into(),
        ..Snapshot::default()
    };
    let read = crate::resolved(&pasted, &world);
    assert_eq!(read.flights, [model::TaxiNodeId(902)].into());
    assert!(read.flight_masters.is_empty());
}

#[test]
fn a_run_takes_the_minutes_a_plan_sets() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let quick = Settings {
        dungeon_runs: crate::DungeonRuns { minutes: 25.0 },
        auction_house: Default::default(),
        ..pair(ABBEY, 6)
    };
    let sim = simulator(&world, quick);
    let mut state = sim.start();
    for step in [
        Step::Accept(q(90029)),
        Step::TurnIn(q(90029)),
        Step::Accept(q(90030)),
    ] {
        sim.step(&mut state, &step)?;
    }
    let report = sim.step(&mut state, &Step::Dungeon(model::DungeonId(9101)))?;
    // The way there and the 25 minutes set.
    assert!(report.seconds > 1500.0, "{}", report.seconds);
    assert!(report.seconds < 1800.0, "{}", report.seconds);
    assert!(report.kills > 0);
    assert!(report.members.iter().all(|member| member.xp_gained > 0));
    assert!(sim.is_complete(&state, q(90030)), "the boss's kill counts");
    Ok(())
}

#[test]
fn whats_only_inside_a_dungeon_is_done_on_a_run_not_at_its_entrance() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 6));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90031)))?;
    // The ghouls' spawns stand for ones inside: no camp outside to kill them at.
    assert!(matches!(
        sim.step(&mut state.clone(), &Step::Complete(q(90031))),
        Err(StepError::Unreachable(_))
    ));
    // Nor is the boss's locket to be had outside.
    assert!(matches!(
        sim.step(&mut state.clone(), &Step::Accept(q(90032))),
        Err(StepError::Unreachable(_))
    ));
    assert!(world.only_inside(NpcId(90131)));
    assert!(!world.only_inside(NpcId(90128)), "the warden is outside");
    assert_eq!(
        sim.step(&mut state, &Step::Dungeon(model::DungeonId(1))),
        Err(StepError::UnknownDungeon(model::DungeonId(1)))
    );
    Ok(())
}

/// Grinding where no quest is left: the kobolds' camp near the abbey to the next level, then
/// nothing more to do there.
#[test]
fn grinding_reaches_the_level() -> TestResult {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 3));
    let mut state = sim.start();
    let candidates = sim.grind_candidates(&state, 4);
    let mobs: Vec<NpcId> = candidates.iter().map(|(npc, _)| *npc).collect();
    // Young Wolves (1-2) and Kobold Laborers (3-4) give XP at 3; Murk Fins (4-5) are above
    // the character.
    assert!(mobs.contains(&NpcId(90120)), "{candidates:?}");
    assert!(mobs.contains(&NpcId(90121)), "{candidates:?}");
    assert!(!mobs.contains(&NpcId(90122)), "{candidates:?}");
    let report = sim.step(&mut state, &Step::Grind(NpcId(90121), 4))?;
    assert_eq!(state.main().level, 4);
    assert!(report.seconds > 60.0, "{}", report.seconds);
    assert!(report.hunted.iter().any(|(npc, _)| *npc == NpcId(90121)));
    assert!(!report.areas.is_empty(), "the camp, for guides");
    let again = sim.step(&mut state, &Step::Grind(NpcId(90121), 4))?;
    assert_eq!(again.seconds, 0.0);
    Ok(())
}

/// Neutral beasts are ground as hostile mobs are; others friendly to both factions never.
#[test]
fn neutral_beasts_are_ground() -> TestResult {
    let ground = |neutral: bool| -> Result<bool, Box<dyn std::error::Error>> {
        let mut data = thornvale();
        let wolf = data.npcs.get_mut(&NpcId(90120)).ok_or("wolf")?;
        wolf.friendly_to = vec![model::Faction::Alliance, model::Faction::Horde];
        wolf.neutral = neutral;
        let world = World::new(&data);
        let sim = simulator(&world, settings(ABBEY, 3));
        let state = sim.start();
        Ok(sim
            .grind_candidates(&state, 4)
            .iter()
            .any(|(npc, _)| *npc == NpcId(90120)))
    };
    assert!(ground(true)?, "a neutral beast");
    assert!(!ground(false)?, "townsfolk");
    Ok(())
}

/// Gray mobs give no XP: never a camp to grind at, and a grind there fails.
#[test]
fn gray_mobs_are_not_ground() {
    let data = thornvale();
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 10));
    let mut state = sim.start();
    assert!(
        sim.grind_candidates(&state, 11)
            .iter()
            .all(|(npc, _)| *npc != NpcId(90120))
    );
    assert_eq!(
        sim.step(&mut state, &Step::Grind(NpcId(90120), 11)),
        Err(StepError::NoXp(NpcId(90120)))
    );
}

/// A graph with nothing but a locked door: a link each way between two nodes, opened by `pass`
/// (a key, or a standing).
fn door(pass: Pass) -> NavGraph {
    let link = |from, to| NavLink {
        from,
        to,
        seconds: 3.0,
        pass: Some(pass),
    };
    let node = |x| NavNode { x, y: 0.0, z: 0.0 };
    let links = vec![link(0, 1), link(1, 0)];
    NavGraph {
        map: MapId(5),
        cluster_size: 100.0,
        clusters_per_side: 4,
        samples_per_side: 2,
        nodes: vec![node(0.0), node(10.0)],
        edge_start: vec![0, 1, 2],
        edges: links.iter().map(NavLink::edge).collect(),
        clusters: std::collections::BTreeMap::new(),
        shape_start: Vec::new(),
        shape_points: Vec::new(),
        links,
        blocking: Vec::new(),
        cache: model::navigation::NavCache::default(),
    }
}

#[test]
fn a_door_key_given_by_a_quest_is_held() -> TestResult {
    // The first quest hands out the key to a locked door, as At Last! the Key to Searing Gorge.
    let mut data = thornvale();
    let key = ItemId(5396);
    data.quests.get_mut(&q(90001)).ok_or("quest")?.rewards.items = vec![key];
    data.navigation.push(std::rc::Rc::new(door(Pass::Key(key))));
    let world = World::new(&data);
    assert!(world.door_keys().contains(&key));
    assert!(world.bag_items().contains(&key));
    let sim = simulator(&world, settings(ABBEY, 1));
    let mut state = sim.start();
    sim.step(&mut state, &Step::Accept(q(90001)))?;
    assert!(state.main().held.is_empty());
    sim.step(&mut state, &Step::TurnIn(q(90001)))?;
    assert_eq!(state.main().held, [key].into());
    // A character with it in the bags (the keyring) starts holding it.
    let snapshot = Snapshot {
        character: "Brannoc".to_owned(),
        level: 1,
        xp_max: 400,
        position: Some(ABBEY),
        bags: [(key, 1)].into(),
        ..Snapshot::default()
    };
    assert_eq!(sim.restore(&snapshot).state.main().held, [key].into());
    Ok(())
}

/// The Thornvale Diggers, as Timbermaw Hold: Hostile 2500/3000 to start, their tunnels open from
/// Unfriendly.
const DIGGERS: FactionId = FactionId(9001);

fn tunnel() -> Pass {
    Pass::Standing(DIGGERS, Standing::Unfriendly)
}

/// The Kobold Camp quest's kills and its hand-in give reputation with the diggers; what they
/// leave short, the kobolds' camp makes up ([`Step::Earn`]), and then the tunnels let the
/// character through.
#[test]
fn reputation_from_quests_and_kills_opens_a_tunnel() -> TestResult {
    let mut data = thornvale();
    data.navigation.push(std::rc::Rc::new(door(tunnel())));
    let world = World::new(&data);
    assert_eq!(world.gate(DIGGERS), Some(Standing::Unfriendly));
    let sim = simulator(&world, settings(ABBEY, 3));
    let mut state = sim.start();
    assert_eq!(state.main().standing(DIGGERS), -3500.0);
    assert!(!sim.opens(&state, tunnel()));
    state.members[0].completed.extend([q(90001), q(90002)]);
    for step in [
        Step::Accept(q(90005)),
        Step::Complete(q(90005)),
        Step::TurnIn(q(90005)),
    ] {
        sim.step(&mut state, &step)?;
    }
    // 10 kills at 25 and the hand-in's 150: 100 short of Unfriendly.
    let standing = state.main().standing(DIGGERS);
    assert!((standing - -3100.0).abs() < 0.5, "{standing}");
    assert!(
        sim.short_of_gate(&state, DIGGERS)
            .is_some_and(|short| (short - 100.0).abs() < 0.5)
    );
    assert!(!sim.opens(&state, tunnel()));
    let report = sim.step(&mut state, &Step::Earn(NpcId(90121), DIGGERS))?;
    assert!(report.seconds > 0.0);
    assert!(report.hunted.iter().any(|(npc, _)| *npc == NpcId(90121)));
    assert!(state.main().standing(DIGGERS) >= -3000.0);
    assert_eq!(sim.short_of_gate(&state, DIGGERS), None);
    assert!(sim.opens(&state, tunnel()));
    // Nothing more to do.
    let again = sim.step(&mut state, &Step::Earn(NpcId(90121), DIGGERS))?;
    assert_eq!(again.seconds, 0.0);
    // Wolves give the diggers nothing.
    assert_eq!(
        sim.step(&mut state, &Step::Earn(NpcId(90120), DIGGERS)),
        Err(StepError::NoReputation(NpcId(90120)))
    );
    Ok(())
}

/// Everyone in a group needs the standing: the furbolgs attack whoever is below it. A key one
/// of them holds opens a door for all.
#[test]
fn a_tunnel_needs_everyones_standing() {
    let mut data = thornvale();
    data.navigation.push(std::rc::Rc::new(door(tunnel())));
    let world = World::new(&data);
    let sim = simulator(&world, pair(ABBEY, 3));
    let mut state = sim.start();
    state.members[0].reputation.insert(DIGGERS, -2000.0);
    assert!(!sim.opens(&state, tunnel()));
    assert!(
        sim.short_of_gate(&state, DIGGERS)
            .is_some_and(|short| (short - 500.0).abs() < 0.5)
    );
    state.members[1].reputation.insert(DIGGERS, -3000.0);
    assert!(sim.opens(&state, tunnel()));
    let key = ItemId(5396);
    state.members[1].held.insert(key);
    assert!(sim.opens(&state, Pass::Key(key)));
}

/// A snapshot without the game's standings (an addon from before 2026-12-07) has them follow from
/// the quests it has handed in and the kills in its log. With them, the game's count: kills
/// beyond the quests (a grind for reputation) too.
#[test]
fn a_snapshots_standing_is_the_games_or_follows_from_its_quests() {
    let mut data = thornvale();
    data.navigation.push(std::rc::Rc::new(door(tunnel())));
    let world = World::new(&data);
    let sim = simulator(&world, settings(ABBEY, 4));
    let snapshot = Snapshot {
        character: "Brannoc".to_owned(),
        level: 4,
        xp_max: 1400,
        position: Some(ABBEY),
        completed: [q(90001), q(90002), q(90005)].into(),
        ..Snapshot::default()
    };
    let derived = sim.restore(&snapshot).state;
    let standing = derived.main().standing(DIGGERS);
    assert!((standing - -3100.0).abs() < 0.5, "{standing}");
    assert!(!sim.opens(&derived, tunnel()));
    // Four more kobolds than the quest's ten, in game: Unfriendly, and through.
    let read = Snapshot {
        reputation: [(DIGGERS, -3000)].into(),
        ..snapshot
    };
    let restored = sim.restore(&read).state;
    assert_eq!(restored.main().standing(DIGGERS), -3000.0);
    assert!(sim.opens(&restored, tunnel()));
}

/// Every spawn of `npc` where the ground leaves no way round it, as `wgm terrain docks` marks
/// them on the graph of their map (one with no ground of its own here).
fn no_way_round(data: &mut model::Dataset, npc: NpcId) -> TestResult {
    let mut blocking: Vec<[f32; 2]> = data
        .npc(npc)
        .ok_or("the mob")?
        .spawns
        .iter()
        .map(|spawn| [spawn.x, spawn.y])
        .collect();
    blocking.sort_by(|a, b| a[0].total_cmp(&b[0]));
    data.navigation.push(std::rc::Rc::new(NavGraph {
        map: MapId(0),
        cluster_size: 100.0,
        clusters_per_side: 4,
        samples_per_side: 2,
        nodes: Vec::new(),
        edge_start: vec![0],
        edges: Vec::new(),
        clusters: std::collections::BTreeMap::new(),
        shape_start: Vec::new(),
        shape_points: Vec::new(),
        links: Vec::new(),
        blocking,
        cache: model::navigation::NavCache::default(),
    }));
    Ok(())
}

#[test]
fn mobs_with_room_to_pass_are_gone_round() -> TestResult {
    // A run straight through the Ashgrove Bandits' camp: three of its five spawns stand within
    // 15 yards of it, but nothing says the ground leaves no room to pass them. The player: "I
    // avoid most mobs, unless they are part of a quest".
    let data = thornvale();
    let world = World::new(&data);
    let above = Position::new(MapId(0), 1200.0, 650.0);
    let below = Position::new(MapId(0), 1200.0, 800.0);
    let sim = Simulator::new(&world, settings(above, 5), TimeModel::default());
    let mut state = sim.start();
    let there = sim.step(&mut state, &Step::GoTo(below))?;
    assert!(there.fought.is_empty());
    assert_eq!(there.kills, 0);
    // A run that ends in the camp, 10 yards from one: that one comes for you.
    let mut state = sim.start();
    let into = Position::new(MapId(0), 1200.0, 720.0);
    let report = sim.step(&mut state, &Step::GoTo(into))?;
    assert_eq!(report.fought, vec![(NpcId(90124), 1)]);
    // Starting there, the same: you stand by it.
    let back = Position::new(MapId(0), 1200.0, 600.0);
    let sim = Simulator::new(&world, settings(into, 5), TimeModel::default());
    let mut state = sim.start();
    let report = sim.step(&mut state, &Step::GoTo(back))?;
    assert_eq!(report.fought, vec![(NpcId(90124), 1)]);
    Ok(())
}

#[test]
fn mobs_that_attack_on_sight_are_fought_on_the_way() -> TestResult {
    // A run straight through the Ashgrove Bandits' camp, where the ground leaves no way round
    // them: three of its five spawns stand within 15 yards of it (the other two 20 yards
    // off). The player, of Thunder Ridge: "you have to fight 10-15 lizards on the way out".
    let mut data = thornvale();
    no_way_round(&mut data, NpcId(90124))?;
    let world = World::new(&data);
    let above = Position::new(MapId(0), 1200.0, 650.0);
    let below = Position::new(MapId(0), 1200.0, 800.0);
    let through = |level: u8, model: TimeModel| -> Result<_, StepError> {
        let sim = Simulator::new(&world, settings(above, level), model);
        let mut state = sim.start();
        let there = sim.step(&mut state, &Step::GoTo(below))?;
        // Straight back: the three are dead until they respawn.
        let back = sim.step(&mut state, &Step::GoTo(above))?;
        Ok((there, back))
    };
    let (there, back) = through(5, TimeModel::default())?;
    assert_eq!(there.fought, vec![(NpcId(90124), 3)]);
    assert_eq!(there.kills, 3);
    assert!(there.xp_gained > 0);
    let run = there.travel_seconds;
    assert!(
        (there.seconds - run - there.fought_seconds).abs() < 1e-3,
        "the fights on top of the run"
    );
    assert!(there.fought_seconds > 30.0, "{}", there.fought_seconds);
    assert!(back.fought.is_empty());
    // Bandits of 5 and 6 are let be at 9, three levels above the highest.
    assert!(through(9, TimeModel::default())?.0.fought.is_empty());
    // Riding, nothing catches the group.
    let riding = TimeModel {
        mount_level: 5,
        ..TimeModel::default()
    };
    assert!(through(5, riding)?.0.fought.is_empty());
    // Off, none.
    let off = TimeModel {
        aggro_yards: 0.0,
        ..TimeModel::default()
    };
    assert!(through(5, off)?.0.fought.is_empty());
    Ok(())
}

#[test]
fn mobs_far_above_are_not_fought_on_the_way() -> TestResult {
    // The Ashgrove Bandits made 7 to 8: five or more levels above a level 2, who couldn't
    // fight through them (a level 2 Warrior once won its way through the Barrens' level 10s).
    let mut data = thornvale();
    data.npcs.get_mut(&NpcId(90124)).ok_or("bandits")?.level = model::LevelRange { min: 7, max: 8 };
    no_way_round(&mut data, NpcId(90124))?;
    let world = World::new(&data);
    let above = Position::new(MapId(0), 1200.0, 650.0);
    let below = Position::new(MapId(0), 1200.0, 800.0);
    let through = |level: u8| -> Result<_, StepError> {
        let sim = Simulator::new(&world, settings(above, level), TimeModel::default());
        let mut state = sim.start();
        sim.step(&mut state, &Step::GoTo(below))
    };
    assert!(through(2)?.fought.is_empty());
    assert_eq!(through(3)?.fought, vec![(NpcId(90124), 3)]);
    Ok(())
}

/// A kind that hardly drops an item, as Elder Mottled Boars drop Fizzle's Claw once in 40,000
/// kills (1% after the floor), doesn't count as dropping it: its kills give none.
#[test]
fn a_mob_that_hardly_drops_an_item_gives_none() -> TestResult {
    let mut data = thornvale();
    let pelt = ItemId(90305);
    let (wolf, bandit) = (NpcId(90120), NpcId(90124));
    data.items
        .get_mut(&pelt)
        .ok_or("Wolf Pelt")?
        .sources
        .push(model::ItemSource::Drop {
            npc: bandit,
            chance: model::Sourced::new(
                model::DropChance {
                    chance: 0.000_025,
                    samples: Some(100_000),
                },
                model::Source::Fixture,
            ),
        });
    no_way_round(&mut data, bandit)?;
    let world = World::new(&data);
    assert!(
        world
            .npc_drops(bandit)
            .iter()
            .all(|(item, _)| *item != pelt)
    );
    assert!(world.npc_drops(wolf).iter().any(|(item, _)| *item == pelt));
    // With Wolf Pelts in the log, through the bandits' camp, with no way round: three fought,
    // no pelt.
    let above = Position::new(MapId(0), 1200.0, 650.0);
    let below = Position::new(MapId(0), 1200.0, 800.0);
    let sim = simulator(&world, settings(above, 5));
    let mut state = sim.start();
    let pelts = q(90020);
    sim.step(&mut state, &Step::Accept(pelts))?;
    sim.step(&mut state, &Step::GoTo(above))?;
    let report = sim.step(&mut state, &Step::GoTo(below))?;
    assert_eq!(report.fought, vec![(bandit, 3)]);
    let progress = state
        .main()
        .log
        .iter()
        .find(|quest| quest.id == pelts)
        .ok_or("Wolf Pelts in the log")?
        .progress
        .clone();
    assert_eq!(progress, vec![0.0]);
    // Collected from the wolves alone.
    let report = sim.step(&mut state, &Step::Complete(pelts))?;
    let hunted: Vec<NpcId> = report.hunted.iter().map(|(npc, _)| *npc).collect();
    assert_eq!(hunted, vec![wolf]);
    Ok(())
}
