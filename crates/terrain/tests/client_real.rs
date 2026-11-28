//! Checks against the installed WoW Forever client. Ignored by default; run them with
//! `WGM_CLIENT` pointing at the Battle.net install (the folder with `.build.info`):
//!
//! ```text
//! WGM_CLIENT="D:/Games/World of Warcraft" cargo test --release -p terrain -- --ignored
//! ```

use std::path::PathBuf;

use terrain::adt::Tile;
use terrain::casc::Storage;
use terrain::coords::CHUNK_SIZE;
use terrain::coords::TileId;
use terrain::wdt::Wdt;
use terrain::wdt::known_wdt;
use testresult::TestResult;

fn open() -> TestResult<(Storage, Wdt)> {
    let client = std::env::var("WGM_CLIENT")
        .map_err(|_| "set WGM_CLIENT to the Battle.net install (see CLAUDE.md)")?;
    let storage = Storage::open(&PathBuf::from(client), "wowf")?;
    let wdt = Wdt::parse(&storage.read_file(known_wdt("Kalimdor").ok_or("Kalimdor")?)?)?;
    Ok((storage, wdt))
}

#[test]
#[ignore = "needs WGM_CLIENT (a local client); run with --ignored"]
fn lists_kalimdors_tiles() -> TestResult {
    let (storage, wdt) = open()?;
    assert_eq!(storage.build.product, "wowf");
    assert!(wdt.tiles.len() > 900, "{} tiles", wdt.tiles.len());
    for tile in &wdt.tiles {
        assert!(
            storage.has_file(tile.root),
            "tile {} has no root ADT",
            tile.id
        );
    }
    Ok(())
}

#[test]
#[ignore = "needs WGM_CLIENT (a local client); run with --ignored"]
fn ratchets_water_and_shore() -> TestResult {
    let (storage, wdt) = open()?;
    let id = TileId { x: 39, y: 33 };
    let entry = wdt.tile(id).ok_or("Ratchet's tile")?;
    let tile = Tile::parse(id, &storage.read_file(entry.root)?)?;

    // The chunk headers' positions agree with where we put each chunk.
    for chunk in &tile.chunks {
        let north = id.north() - f32::from(chunk.row) * CHUNK_SIZE;
        let west = id.west() - f32::from(chunk.column) * CHUNK_SIZE;
        assert!((chunk.position[0] - north).abs() < 0.1, "{chunk:?}");
        assert!((chunk.position[1] - west).abs() < 0.1, "{chunk:?}");
    }

    let sample = |x: f32, y: f32| tile.sample(x, y).ok_or("in the tile");
    let dry = |x: f32, y: f32| -> TestResult<f32> {
        let point = sample(x, y)?;
        assert!(point.depth().is_none_or(|depth| depth <= 0.0), "{point:?}");
        Ok(point.ground)
    };
    let sea = |x: f32, y: f32| -> TestResult<f32> {
        let point = sample(x, y)?;
        let water = point.water.ok_or("water")?;
        assert!(water.level.abs() < 0.5, "sea level: {point:?}");
        Ok(point.depth().ok_or("depth")?)
    };

    // Ratchet itself (Sputtervalve, Bragok the flight master) is dry, above the sea.
    assert!(dry(-902.2, -3759.1)? > 5.0);
    assert!(dry(-898.1, -3769.2)? > 5.0);
    // Wharfmaster Dizzywig stands on the pier, over deep water.
    assert!(sea(-985.3, -3796.5)? > 10.0);
    // The bay east of Ratchet is deep; so is the sea south of it.
    assert!(sea(-950.0, -3950.0)? > 30.0);
    assert!(sea(-1060.0, -4250.0)? > 10.0);
    // Durotar's shore, across the bay, is dry land.
    assert!(dry(-700.0, -4200.0)? > 20.0);
    // The Southfury River above its mouth: shallow, well above the sea.
    let river = sample(-620.8, -3962.5)?;
    let level = river.water.ok_or("the river")?.level;
    assert!(level > 10.0, "{river:?}");
    assert!(
        river
            .depth()
            .is_some_and(|depth| depth > 0.5 && depth < 6.0)
    );
    Ok(())
}
