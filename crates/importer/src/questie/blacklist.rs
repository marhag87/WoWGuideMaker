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

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use full_moon::ast::BinOp;
use full_moon::ast::Block;
use full_moon::ast::Expression;
use full_moon::ast::Field;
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
}

/// Reads the blacklist's source for the Forever client.
pub fn forever(source: &str) -> Result<Blacklist, BlacklistError> {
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
    read_load(load)
}

/// What an entry means on Forever. A later entry for the same quest replaces an earlier one,
/// as in a Lua table.
enum Verdict {
    Hidden,
    Shown,
    NotUnderstood(String),
}

fn read_load(load: &Block) -> Result<Blacklist, BlacklistError> {
    let mut verdicts = BTreeMap::new();
    let mut not_understood = Vec::new();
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
            // Branches for other clients (`if Questie.IsSoD then`, phase by phase). One that
            // runs on Forever would change the list in a way this doesn't follow.
            Stmt::If(branch) => {
                let conditions = std::iter::once(branch.condition()).chain(
                    branch
                        .else_if()
                        .into_iter()
                        .flatten()
                        .map(|e| e.condition()),
                );
                for condition in conditions {
                    if forever_value(condition).is_none_or(|value| value.truthy()) {
                        not_understood.push(format!("if {}", condition.to_string().trim()));
                    }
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
        let blacklist = forever(SOURCE)?;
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
        let blacklist = forever(&source)?;
        assert_eq!(
            blacklist.not_understood,
            ["if Questie.IsForever", "[102] = SomethingNew()"]
        );
        Ok(())
    }

    #[test]
    fn a_file_without_the_list_is_an_error() {
        assert!(matches!(
            forever("local x = {}"),
            Err(BlacklistError::NoList)
        ));
    }
}
