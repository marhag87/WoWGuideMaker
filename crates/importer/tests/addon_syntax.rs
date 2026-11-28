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

/// A file-level `local` is only in scope below its declaration: a function above it that uses
/// the name reaches for a global of that name instead, nil in the game. `snapshot()` called
/// `playedNow()`, declared further down, and every snapshot failed. Lua can't run here, so
/// check every reference to a file-level local comes after it.
#[test]
fn addon_locals_are_declared_before_use() -> testresult::TestResult {
    let addons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addon");
    let mut problems = Vec::new();
    for addon in fs::read_dir(&addons)? {
        for file in fs::read_dir(addon?.path())? {
            let path = file?.path();
            if !path.extension().is_some_and(|extension| extension == "lua") {
                continue;
            }
            let source = fs::read_to_string(&path)?;
            for (used, line, at) in used_above_local(&source) {
                problems.push(format!(
                    "{}:{line}: `{used}` is used above its `local` (line {at})",
                    path.display()
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    Ok(())
}

#[test]
fn a_local_used_above_its_declaration_is_found() {
    let late = "local function snapshot()\n  return { played = playedNow() }\nend\n\nlocal function playedNow()\n  return 1\nend\n";
    assert_eq!(used_above_local(late), vec![("playedNow".to_owned(), 2, 5)]);
    // Below it, fine; a parameter of the same name above is a name of its own.
    let fine = "local function say(text)\n  print(text)\nend\n\nlocal function text()\nend\n\nlocal function show()\n  text()\nend\n";
    assert!(used_above_local(fine).is_empty());
}

/// Bare names used above the file-level `local` of that name: (name, line used, line declared).
/// Names declared more than once (a parameter or a function's local with the same name) are
/// left out: which declaration a use means needs scopes.
fn used_above_local(source: &str) -> Vec<(String, usize, usize)> {
    use std::collections::BTreeMap;

    use full_moon::ast;
    use full_moon::node::Node;
    use full_moon::tokenizer::TokenReference;
    use full_moon::visitors::Visitor;

    #[derive(Default)]
    struct Names {
        /// Every bare name read or called, with its line.
        used: Vec<(String, usize)>,
        /// How often each name is declared, as a local or a parameter, anywhere.
        declarations: BTreeMap<String, usize>,
    }

    fn name(token: &TokenReference) -> (String, usize) {
        let line = token.start_position().map_or(0, |position| position.line());
        (token.token().to_string(), line)
    }

    impl Visitor for Names {
        fn visit_var(&mut self, node: &ast::Var) {
            if let ast::Var::Name(token) = node {
                self.used.push(name(token));
            }
        }

        fn visit_prefix(&mut self, node: &ast::Prefix) {
            if let ast::Prefix::Name(token) = node {
                self.used.push(name(token));
            }
        }

        fn visit_parameter(&mut self, node: &ast::Parameter) {
            if let ast::Parameter::Name(token) = node {
                *self.declarations.entry(name(token).0).or_default() += 1;
            }
        }

        fn visit_local_assignment(&mut self, node: &ast::LocalAssignment) {
            for token in node.names() {
                *self.declarations.entry(name(token).0).or_default() += 1;
            }
        }

        fn visit_local_function(&mut self, node: &ast::LocalFunction) {
            *self.declarations.entry(name(node.name()).0).or_default() += 1;
        }
    }

    let Ok(tree) = full_moon::parse(source) else {
        return Vec::new(); // `addon_lua_parses` reports it.
    };
    // The file's own locals, where each is declared.
    let mut declared: BTreeMap<String, usize> = BTreeMap::new();
    for statement in tree.nodes().stmts() {
        let names: Vec<(String, usize)> = match statement {
            ast::Stmt::LocalFunction(function) => vec![name(function.name())],
            ast::Stmt::LocalAssignment(assignment) => assignment.names().iter().map(name).collect(),
            _ => Vec::new(),
        };
        for (local, line) in names {
            declared.entry(local).or_insert(line);
        }
    }
    let mut names = Names::default();
    names.visit_ast(&tree);
    names
        .used
        .iter()
        .filter_map(|(used, line)| {
            let at = *declared.get(used)?;
            let shadowed = names.declarations.get(used).is_some_and(|count| *count > 1);
            (*line < at && !shadowed).then(|| (used.clone(), *line, at))
        })
        .collect()
}
