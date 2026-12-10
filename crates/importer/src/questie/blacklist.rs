//! Questie's quest blacklist: the quests Questie hides because they aren't in the game being
//! played. It lives in the Questie addon, not QuestieDB
//! (`Database/Corrections/QuestieQuestBlacklist.lua`), and QuestieDB's Forever data still has
//! those quests: Season of Discovery's Nightmare Incursion missions ("Duskwood Mission I:
//! Defeat Worgen"), its profession quests, duplicates and quests never finished.
//!
//! Each entry's value is a condition on the client (`not Questie.IsSoD`,
//! `Expansions.Current >= Expansions.Cata or Questie.IsForever`). This evaluates them as Questie
//! does on the Forever client, without running anything: only `true`, `false`, `nil`, numbers,
//! the flavor checks, `not`, `and`, `or` and comparisons. See `docs/data-sources.md`.
//!
//! On Forever, Questie also hides the quests of content phases not out yet
//! (`ContentPhases.BlacklistForeverQuestsByPhase`): Molten Core's, Zul'Gurub's, Ahn'Qiraj's
//! and on, read from its phase files ([`Phases`]).

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use full_moon::ast::BinOp;
use full_moon::ast::Block;
use full_moon::ast::Call;
use full_moon::ast::Expression;
use full_moon::ast::Field;
use full_moon::ast::FunctionArgs;
use full_moon::ast::FunctionCall;
use full_moon::ast::Index;
use full_moon::ast::Prefix;
use full_moon::ast::Stmt;
use full_moon::ast::Suffix;
use full_moon::ast::TableConstructor;
use full_moon::ast::UnOp;
use full_moon::ast::Var;
use full_moon::tokenizer::Symbol;
use full_moon::tokenizer::TokenType;

use crate::lua_literal;
use crate::lua_literal::LuaError;

/// The function that builds the list (`QuestieQuestBlacklist:Load()`).
const LOAD: &str = "QuestieQuestBlacklist:Load";

/// The call that hides Forever's quests of later phases, and the phase it is given.
const FOREVER_BY_PHASE: &str = "ContentPhases.BlacklistForeverQuestsByPhase";
const FOREVER_PHASE: &str = "ContentPhases.activePhases.Forever";

/// Questie's content phase files (`Database/Corrections/ContentPhases/`), for the quests
/// Forever doesn't have yet.
#[derive(Debug, Clone, Copy)]
pub struct Phases<'a> {
    /// `ContentPhases.lua`: each game's active phase (`ContentPhases.activePhases`).
    pub active: &'a str,
    /// `Forever.lua`: Forever's quests by the phase they come out in
    /// (`questsToBlacklistByPhase`).
    pub forever: &'a str,
}

#[derive(Debug, thiserror::Error)]
pub enum BlacklistError {
    #[error(transparent)]
    Lua(#[from] LuaError),
    #[error("no `{LOAD}` function building a table of quests")]
    NoList,
}

/// What Questie's blacklist says on Forever.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Blacklist {
    /// Quests Questie hides on Forever.
    pub hidden: BTreeSet<u32>,
    /// Entries and branches whose condition this can't evaluate, as written. Their quests are
    /// kept.
    pub not_understood: Vec<String>,
    /// Forever's active content phase and the quests hidden as their phase isn't out yet
    /// (also in `hidden`), when the list hides those.
    pub later_phases: Option<(i64, BTreeSet<u32>)>,
}

/// Reads the blacklist's source for the Forever client, with Questie's phase files for the
/// quests of later phases (without them, that branch isn't understood).
pub fn forever(source: &str, phases: Option<Phases<'_>>) -> Result<Blacklist, BlacklistError> {
    let ast = lua_literal::parse(source)?;
    let load = ast
        .nodes()
        .stmts()
        .find_map(|stmt| match stmt {
            Stmt::FunctionDeclaration(function) if function.name().to_string().trim() == LOAD => {
                Some(function.body().block())
            }
            _ => None,
        })
        .ok_or(BlacklistError::NoList)?;
    read_load(load, phases)
}

/// What an entry means on Forever. A later entry for the same quest replaces an earlier one,
/// as in a Lua table.
enum Verdict {
    Hidden,
    Shown,
    NotUnderstood(String),
}

fn read_load(load: &Block, phases: Option<Phases<'_>>) -> Result<Blacklist, BlacklistError> {
    let mut verdicts = BTreeMap::new();
    let mut not_understood = Vec::new();
    let mut later = None;
    let mut found = false;
    for stmt in load.stmts() {
        match stmt {
            Stmt::LocalAssignment(local) => {
                for expression in local.expressions() {
                    if let Expression::TableConstructor(table) = expression {
                        found = true;
                        read_table(table, &mut verdicts, &mut not_understood);
                    }
                }
            }
            // Branches by client (`if Questie.IsSoD then`, phase by phase). Lua takes the first
            // whose condition holds: on Forever, the one hiding its quests of later phases.
            // Any other that runs there, or one whose condition this can't tell, would change
            // the list in a way this doesn't follow.
            Stmt::If(branch) => {
                let branches = std::iter::once((branch.condition(), branch.block())).chain(
                    branch
                        .else_if()
                        .into_iter()
                        .flatten()
                        .map(|e| (e.condition(), e.block())),
                );
                for (condition, block) in branches {
                    let value = forever_value(condition);
                    if value.as_ref().is_some_and(|value| !value.truthy()) {
                        continue;
                    }
                    let hidden = value
                        .and(phases)
                        .and_then(|phases| later_phases(block, phases));
                    match hidden {
                        Some((phase, quests)) => {
                            for &id in &quests {
                                verdicts.insert(id, Verdict::Hidden);
                            }
                            later = Some((phase, quests));
                        }
                        None => {
                            not_understood.push(format!("if {}", condition.to_string().trim()));
                        }
                    }
                    break;
                }
            }
            _ => {}
        }
    }
    if !found {
        return Err(BlacklistError::NoList);
    }
    let mut blacklist = Blacklist {
        hidden: BTreeSet::new(),
        not_understood,
        later_phases: later,
    };
    for (id, verdict) in verdicts {
        match verdict {
            Verdict::Hidden => {
                blacklist.hidden.insert(id);
            }
            Verdict::Shown => {}
            Verdict::NotUnderstood(text) => blacklist.not_understood.push(text),
        }
    }
    Ok(blacklist)
}

fn read_table(
    table: &TableConstructor,
    verdicts: &mut BTreeMap<u32, Verdict>,
    not_understood: &mut Vec<String>,
) {
    for field in table.fields() {
        let entry = || field.to_string().trim().to_owned();
        let Field::ExpressionKey { key, value, .. } = field else {
            not_understood.push(entry());
            continue;
        };
        let Some(Value::Number(id)) = forever_value(key) else {
            not_understood.push(entry());
            continue;
        };
        let Ok(id) = u32::try_from(id) else {
            not_understood.push(entry());
            continue;
        };
        let verdict = match forever_value(value) {
            // `true` hides the quest. A string (`HIDE_ON_MAP`) only keeps its start off the
            // map: the quest is in the game, started some other way.
            Some(Value::Bool(true)) => Verdict::Hidden,
            Some(_) => Verdict::Shown,
            None => Verdict::NotUnderstood(entry()),
        };
        verdicts.insert(id, verdict);
    }
}

/// A Lua value the conditions use.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Nil,
    Bool(bool),
    Number(i64),
    Text(String),
}

impl Value {
    fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }
}

/// The expression's value on the Forever client, or `None` if it isn't one this understands.
fn forever_value(expression: &Expression) -> Option<Value> {
    match expression {
        Expression::Symbol(token) => match token.token().token_type() {
            TokenType::Symbol {
                symbol: Symbol::True,
            } => Some(Value::Bool(true)),
            TokenType::Symbol {
                symbol: Symbol::False,
            } => Some(Value::Bool(false)),
            TokenType::Symbol {
                symbol: Symbol::Nil,
            } => Some(Value::Nil),
            _ => None,
        },
        Expression::Number(token) => token.token().to_string().parse().ok().map(Value::Number),
        Expression::Parentheses { expression, .. } => forever_value(expression),
        Expression::UnaryOperator {
            unop: UnOp::Not(_),
            expression,
        } => forever_value(expression).map(|value| Value::Bool(!value.truthy())),
        Expression::BinaryOperator { lhs, binop, rhs } => binary(lhs, binop, rhs),
        Expression::Var(var) => name(var).and_then(|name| forever_name(&name)),
        _ => None,
    }
}

/// `and` and `or` as Lua has them: the deciding operand, the right one only looked at when
/// needed (`Expansions.Current == Expansions.Tbc and ContentPhases.activePhases.TBC < 2`).
fn binary(lhs: &Expression, binop: &BinOp, rhs: &Expression) -> Option<Value> {
    let left = forever_value(lhs)?;
    match binop {
        BinOp::And(_) if !left.truthy() => return Some(left),
        BinOp::And(_) => return forever_value(rhs),
        BinOp::Or(_) if left.truthy() => return Some(left),
        BinOp::Or(_) => return forever_value(rhs),
        _ => {}
    }
    let right = forever_value(rhs)?;
    let order = match (&left, &right) {
        (Value::Number(a), Value::Number(b)) => Some(a.cmp(b)),
        _ => None,
    };
    let result = match binop {
        BinOp::TwoEqual(_) => left == right,
        BinOp::TildeEqual(_) => left != right,
        BinOp::LessThan(_) => order?.is_lt(),
        BinOp::LessThanEqual(_) => order?.is_le(),
        BinOp::GreaterThan(_) => order?.is_gt(),
        BinOp::GreaterThanEqual(_) => order?.is_ge(),
        _ => return None,
    };
    Some(Value::Bool(result))
}

/// What a branch hides by phase on Forever, when that is all it does:
/// `questsToBlacklist = ContentPhases.BlacklistForeverQuestsByPhase(questsToBlacklist,
/// ContentPhases.activePhases.Forever)`, Questie's debug line beside it aside. That hides the
/// quests of every phase after the active one: the active phase and those quests.
fn later_phases(block: &Block, phases: Phases<'_>) -> Option<(i64, BTreeSet<u32>)> {
    let mut active = None;
    for stmt in block.stmts() {
        match stmt {
            Stmt::FunctionCall(call) if call_name(call).as_deref() == Some("Questie.Debug") => {}
            Stmt::Assignment(assignment) => {
                let mut expressions = assignment.expressions().iter();
                let (Some(Expression::FunctionCall(call)), None) =
                    (expressions.next(), expressions.next())
                else {
                    return None;
                };
                if call_name(call)? != FOREVER_BY_PHASE {
                    return None;
                }
                let [_, phase] = call_arguments(call)?[..] else {
                    return None;
                };
                active = Some(match phase {
                    Expression::Var(var) if name(var)? == FOREVER_PHASE => {
                        active_phase(phases.active)?
                    }
                    _ => match forever_value(phase)? {
                        Value::Number(phase) => phase,
                        _ => return None,
                    },
                });
            }
            _ => return None,
        }
    }
    let active = active?;
    let quests = quests_by_phase(phases.forever)?
        .into_iter()
        .filter(|(phase, _)| *phase > active)
        .flat_map(|(_, quests)| quests)
        .collect();
    Some((active, quests))
}

/// Forever's active phase in `ContentPhases.lua`: `ContentPhases.activePhases = { ...,
/// Forever = 1 }`.
fn active_phase(source: &str) -> Option<i64> {
    let ast = lua_literal::parse(source).ok()?;
    ast.nodes().stmts().find_map(|stmt| {
        let Stmt::Assignment(assignment) = stmt else {
            return None;
        };
        let var = assignment.variables().iter().next()?;
        if name(var)? != "ContentPhases.activePhases" {
            return None;
        }
        let Some(Expression::TableConstructor(table)) = assignment.expressions().iter().next()
        else {
            return None;
        };
        table.fields().iter().find_map(|field| match field {
            Field::NameKey { key, value, .. } if key.token().to_string() == "Forever" => {
                match forever_value(value)? {
                    Value::Number(phase) => Some(phase),
                    _ => None,
                }
            }
            _ => None,
        })
    })
}

/// Forever's quests by phase in `Forever.lua`: `local questsToBlacklistByPhase = { [1] = {},
/// [2] = { [6642] = true, ... }, ... }`. `None` if anything in it is of another shape.
fn quests_by_phase(source: &str) -> Option<BTreeMap<i64, BTreeSet<u32>>> {
    let ast = lua_literal::parse(source).ok()?;
    let table = ast.nodes().stmts().find_map(|stmt| {
        let Stmt::LocalAssignment(local) = stmt else {
            return None;
        };
        let named = local
            .names()
            .iter()
            .any(|name| name.token().to_string() == "questsToBlacklistByPhase");
        match local.expressions().iter().next() {
            Some(Expression::TableConstructor(table)) if named => Some(table),
            _ => None,
        }
    })?;
    let mut phases = BTreeMap::new();
    for field in table.fields() {
        let Field::ExpressionKey { key, value, .. } = field else {
            return None;
        };
        let (Value::Number(phase), Expression::TableConstructor(quests)) =
            (forever_value(key)?, &**value)
        else {
            return None;
        };
        let mut ids = BTreeSet::new();
        for quest in quests.fields() {
            let Field::ExpressionKey { key, value, .. } = quest else {
                return None;
            };
            let (Value::Number(id), Value::Bool(true)) =
                (forever_value(key)?, forever_value(value)?)
            else {
                return None;
            };
            ids.insert(u32::try_from(id).ok()?);
        }
        phases.insert(phase, ids);
    }
    Some(phases)
}

/// A called function's dotted name (`Questie.Debug`), when it is called once, directly.
fn call_name(call: &FunctionCall) -> Option<String> {
    let Prefix::Name(name) = call.prefix() else {
        return None;
    };
    let mut dotted = name.token().to_string();
    let mut suffixes = call.suffixes().peekable();
    while let Some(suffix) = suffixes.next() {
        match suffix {
            Suffix::Index(Index::Dot { name, .. }) => {
                dotted.push('.');
                dotted.push_str(&name.token().to_string());
            }
            Suffix::Call(Call::AnonymousCall(_)) if suffixes.peek().is_none() => {}
            _ => return None,
        }
    }
    Some(dotted)
}

/// A direct call's arguments in parentheses.
fn call_arguments(call: &FunctionCall) -> Option<Vec<&Expression>> {
    match call.suffixes().last()? {
        Suffix::Call(Call::AnonymousCall(arguments)) => match &**arguments {
            FunctionArgs::Parentheses { arguments, .. } => Some(arguments.iter().collect()),
            _ => None,
        },
        _ => None,
    }
}

/// A plain or dotted name (`HIDE_ON_MAP`, `Questie.IsSoD`).
fn name(var: &Var) -> Option<String> {
    match var {
        Var::Name(name) => Some(name.token().to_string()),
        Var::Expression(expression) => {
            let Prefix::Name(name) = expression.prefix() else {
                return None;
            };
            let mut dotted = name.token().to_string();
            for suffix in expression.suffixes() {
                let Suffix::Index(Index::Dot { name, .. }) = suffix else {
                    return None;
                };
                dotted.push('.');
                dotted.push_str(&name.token().to_string());
            }
            Some(dotted)
        }
        _ => None,
    }
}

/// What Questie's checks are on the Forever client (`Modules/VersionCheck.lua` and
/// `Modules/Expansions.lua` in Questie): Forever is a project of its own
/// (`WOW_PROJECT_CAMELOT`) with Era's content, so not Classic, nor any season of it.
fn forever_name(name: &str) -> Option<Value> {
    let flag = |on| Some(Value::Bool(on));
    let expansion = |order| Some(Value::Number(order));
    match name {
        "HIDE_ON_MAP" => Some(Value::Text(name.to_owned())),
        "Questie.IsForever" => flag(true),
        "Questie.IsClassic"
        | "Questie.IsEra"
        | "Questie.IsSoD"
        | "Questie.IsSoM"
        | "Questie.IsAnniversaryEra"
        | "Questie.IsAnniversaryHardcore"
        | "Questie.IsAnniversaryTBC"
        | "Questie.IsHardcore"
        | "Questie.IsTBC"
        | "Questie.IsWotlk"
        | "Questie.IsTitanReforged"
        | "Questie.IsCata"
        | "Questie.IsMoP"
        | "Questie.IsChinaRegion" => flag(false),
        "Expansions.Current" | "Expansions.Era" => expansion(1),
        "Expansions.Tbc" => expansion(2),
        "Expansions.Wotlk" => expansion(3),
        "Expansions.Cata" => expansion(4),
        "Expansions.MoP" => expansion(5),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;

    /// The shape of Questie's file, with one entry of each kind it uses.
    const SOURCE: &str = r#"
local QuestieQuestBlacklist = QuestieLoader:CreateModule("QuestieQuestBlacklist")
local HIDE_ON_MAP = "HIDE_ON_MAP"

function QuestieQuestBlacklist:Load()
    local questsToBlacklist = {
        [7462] = true, -- Duplicate of 7877
        [3861] = HIDE_ON_MAP, -- CLUCK!
        [81730] = not Questie.IsSoD, -- Duskwood Mission I: Defeat Worgen
        [7790] = not Questie.IsForever,
        [1374] = Expansions.Current >= Expansions.Cata or Questie.IsForever,
        [996] = Expansions.Current >= Expansions.Cata or HIDE_ON_MAP,
        [2358] = Expansions.Current == Expansions.Era or Expansions.Current >= Expansions.Wotlk,
        [9250] = ((Expansions.Current >= Expansions.Wotlk) and (not Questie.IsTitanReforged)),
        [100] = Expansions.Current >= Expansions.Wotlk or (Expansions.Current == Expansions.Tbc and ContentPhases.activePhases.TBC < 2),
        [101] = false,
        [102] = SomethingNew(),
    }

    if Questie.IsSoD then
        questsToBlacklist = ContentPhases.BlacklistSoDQuestsByPhase(questsToBlacklist, 1)
    elseif Questie.IsTBC then
        questsToBlacklist = ContentPhases.BlacklistTbcQuestsByPhase(questsToBlacklist, 1)
    end

    return questsToBlacklist
end
"#;

    #[test]
    fn hides_what_questie_hides_on_forever() -> TestResult {
        let blacklist = forever(SOURCE, None)?;
        assert_eq!(
            blacklist.hidden.into_iter().collect::<Vec<_>>(),
            [1374, 2358, 7462, 81730]
        );
        assert_eq!(blacklist.not_understood, ["[102] = SomethingNew()"]);
        Ok(())
    }

    #[test]
    fn a_branch_that_runs_on_forever_is_not_understood() -> TestResult {
        let source = SOURCE.replace("if Questie.IsSoD then", "if Questie.IsForever then");
        let blacklist = forever(&source, None)?;
        assert_eq!(
            blacklist.not_understood,
            ["if Questie.IsForever", "[102] = SomethingNew()"]
        );
        Ok(())
    }

    /// Questie's phase files, cut down: Forever in phase 1, quests coming in phases 2 and 3.
    const ACTIVE: &str = r#"
local ContentPhases = QuestieLoader:CreateModule("ContentPhases")
ContentPhases.activePhases = {
    SoD = 7,
    Forever = 1,
}
"#;
    const BY_PHASE: &str = r#"
local ContentPhases = QuestieLoader:ImportModule("ContentPhases")
local questsToBlacklistByPhase = {
    [1] = {}, -- Launch
    [2] = { -- Phase 2 - Molten Core
        [6642] = true, -- Favor Amongst the Brotherhood, Dark Iron Ore
        [7848] = true, -- Attunement to the Core
    },
    [3] = { -- Phase 3 - BWL
        [7761] = true, -- Blackhand's Command BWL pre quest
    },
}
function ContentPhases.BlacklistForeverQuestsByPhase(questsToBlacklist, contentPhase)
    return questsToBlacklist
end
"#;

    /// The branch Questie has for Forever.
    fn with_forever_branch() -> String {
        SOURCE.replace(
            "    end\n\n    return",
            "    elseif Questie.IsForever then\n        \
             Questie.Debug(Questie.DEBUG_DEVELOP, \"Blacklisting quests for Forever...\")\n        \
             questsToBlacklist = ContentPhases.BlacklistForeverQuestsByPhase(questsToBlacklist, \
             ContentPhases.activePhases.Forever)\n    end\n\n    return",
        )
    }

    #[test]
    fn quests_of_later_phases_are_hidden_on_forever() -> TestResult {
        let source = with_forever_branch();
        let phases = Phases {
            active: ACTIVE,
            forever: BY_PHASE,
        };
        let blacklist = forever(&source, Some(phases))?;
        assert_eq!(
            blacklist.hidden.iter().copied().collect::<Vec<_>>(),
            [1374, 2358, 6642, 7462, 7761, 7848, 81730]
        );
        assert_eq!(
            blacklist.later_phases,
            Some((1, BTreeSet::from([6642, 7761, 7848])))
        );
        assert_eq!(blacklist.not_understood, ["[102] = SomethingNew()"]);

        // Once Forever reaches phase 2, only the later phase's quests stay hidden.
        let active = ACTIVE.replace("Forever = 1", "Forever = 2");
        let phases = Phases {
            active: &active,
            forever: BY_PHASE,
        };
        let blacklist = forever(&source, Some(phases))?;
        assert_eq!(blacklist.later_phases, Some((2, BTreeSet::from([7761]))));
        assert!(!blacklist.hidden.contains(&6642));
        Ok(())
    }

    #[test]
    fn the_forever_branch_without_the_phase_files_is_not_understood() -> TestResult {
        let source = with_forever_branch();
        let blacklist = forever(&source, None)?;
        assert_eq!(
            blacklist.not_understood,
            ["if Questie.IsForever", "[102] = SomethingNew()"]
        );
        assert_eq!(blacklist.later_phases, None);
        assert!(!blacklist.hidden.contains(&6642));

        // Nor is a Forever branch doing anything more than that.
        let more = source.replace(
            "ContentPhases.activePhases.Forever)\n",
            "ContentPhases.activePhases.Forever)\n        questsToBlacklist[1] = true\n",
        );
        let phases = Phases {
            active: ACTIVE,
            forever: BY_PHASE,
        };
        let blacklist = forever(&more, Some(phases))?;
        assert_eq!(blacklist.not_understood[0], "if Questie.IsForever");
        assert!(!blacklist.hidden.contains(&6642));
        Ok(())
    }

    #[test]
    fn a_file_without_the_list_is_an_error() {
        assert!(matches!(
            forever("local x = {}", None),
            Err(BlacklistError::NoList)
        ));
    }
}
