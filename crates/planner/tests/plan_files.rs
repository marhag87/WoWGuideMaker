//! Every plan file in `plans/` and route file in `routes/` still reads, so a change to the
//! settings' format can't leave them behind. Needs no dataset.

use std::fs::read_dir;
use std::fs::read_to_string;
use std::path::Path;
use std::path::PathBuf;

use planner::PlanFile;
use sim::RouteFile;
use testresult::TestResult;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The `.ron` files in a folder and its subfolders.
fn ron_files(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(ron_files(&path)?);
        } else if path.extension().is_some_and(|extension| extension == "ron") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[test]
fn plan_and_route_files_read() -> TestResult {
    let plans: Vec<PathBuf> = ron_files(&root().join("plans"))?
        .into_iter()
        .filter(|path| path.file_name().is_some_and(|name| name != "baseline.ron"))
        .collect();
    assert!(plans.len() >= 4, "{plans:?}");
    for path in &plans {
        ron::from_str::<PlanFile>(&read_to_string(path)?)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    let routes = ron_files(&root().join("routes"))?;
    assert!(!routes.is_empty());
    for path in &routes {
        ron::from_str::<RouteFile>(&read_to_string(path)?)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}
