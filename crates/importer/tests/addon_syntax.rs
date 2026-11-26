//! The in-game addons are Lua we can't run here; at least make sure they parse.

use std::fs;
use std::path::Path;

#[test]
fn addon_lua_parses() -> testresult::TestResult {
    let addons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addon");
    let mut checked = 0;
    for addon in fs::read_dir(&addons)? {
        for file in fs::read_dir(addon?.path())? {
            let path = file?.path();
            if path.extension().is_some_and(|extension| extension == "lua") {
                let source = fs::read_to_string(&path)?;
                if let Err(errors) = full_moon::parse(&source) {
                    let messages: Vec<String> =
                        errors.iter().map(|error| error.to_string()).collect();
                    return Err(format!("{}: {}", path.display(), messages.join("; ")).into());
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 2, "found {checked} addon files");
    Ok(())
}
