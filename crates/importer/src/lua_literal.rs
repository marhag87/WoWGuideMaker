//! Reading data out of Lua source files without running them.
//!
//! QuestieDB's support files are generated Lua: assignments of table literals
//! (`QuestXP.db[2] = {30, 2450}`), sometimes with the data inside a long string
//! (`X.wowheadData = [[return { ... }]]`). This evaluates literal expressions only:
//! tables, numbers, strings, booleans, `nil` and negation. Anything else (calls, references,
//! functions) reads as `Value::Null`.
//!
//! Values use the same `ciborium::Value` representation as the TOC store, so the helpers in
//! `questie::lua` work on both.

use ciborium::Value;
use full_moon::ast::Expression;
use full_moon::ast::Field;
use full_moon::ast::Index;
use full_moon::ast::LastStmt;
use full_moon::ast::Prefix;
use full_moon::ast::Stmt;
use full_moon::ast::Suffix;
use full_moon::ast::UnOp;
use full_moon::ast::Var;
use full_moon::tokenizer::Symbol;
use full_moon::tokenizer::TokenReference;
use full_moon::tokenizer::TokenType;

#[derive(Debug, thiserror::Error)]
pub enum LuaError {
    #[error("Lua parse error: {0}")]
    Parse(String),
    #[error("Lua source has no `return` statement")]
    NoReturn,
}

/// One top-level assignment: `target[keys...] = value`.
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    /// Dotted name, e.g. `QuestXP.db`.
    pub target: String,
    /// Bracket indices after the dotted name, e.g. `[2]` in `QuestXP.db[2]`.
    pub keys: Vec<Value>,
    pub value: Value,
}

/// Every top-level assignment (global or `local`) in `source`, in order.
pub fn assignments(source: &str) -> Result<Vec<Assignment>, LuaError> {
    let ast = parse(source)?;
    let mut found = Vec::new();
    for stmt in ast.nodes().stmts() {
        match stmt {
            Stmt::Assignment(assignment) => {
                for (var, expression) in assignment
                    .variables()
                    .iter()
                    .zip(assignment.expressions().iter())
                {
                    if let Some((target, keys)) = var_path(var) {
                        found.push(Assignment {
                            target,
                            keys,
                            value: eval(expression),
                        });
                    }
                }
            }
            Stmt::LocalAssignment(local) => {
                for (name, expression) in local.names().iter().zip(local.expressions().iter()) {
                    found.push(Assignment {
                        target: name.token().to_string(),
                        keys: Vec::new(),
                        value: eval(expression),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(found)
}

/// The value of `return <expr>` at the end of `source`, as found in long-string data blobs.
pub fn returned(source: &str) -> Result<Value, LuaError> {
    let ast = parse(source)?;
    match ast.nodes().last_stmt() {
        Some(LastStmt::Return(ret)) => Ok(ret.returns().iter().next().map_or(Value::Null, eval)),
        _ => Err(LuaError::NoReturn),
    }
}

pub(crate) fn parse(source: &str) -> Result<full_moon::ast::Ast, LuaError> {
    full_moon::parse(source).map_err(|errors| {
        LuaError::Parse(
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        )
    })
}

fn var_path(var: &Var) -> Option<(String, Vec<Value>)> {
    match var {
        Var::Name(name) => Some((name.token().to_string(), Vec::new())),
        Var::Expression(expression) => {
            let Prefix::Name(name) = expression.prefix() else {
                return None;
            };
            let mut target = name.token().to_string();
            let mut keys = Vec::new();
            for suffix in expression.suffixes() {
                match suffix {
                    Suffix::Index(Index::Dot { name, .. }) if keys.is_empty() => {
                        target.push('.');
                        target.push_str(&name.token().to_string());
                    }
                    Suffix::Index(Index::Dot { name, .. }) => {
                        keys.push(Value::Text(name.token().to_string()));
                    }
                    Suffix::Index(Index::Brackets { expression, .. }) => {
                        keys.push(eval(expression))
                    }
                    _ => return None,
                }
            }
            Some((target, keys))
        }
        _ => None,
    }
}

fn eval(expression: &Expression) -> Value {
    match expression {
        Expression::Number(token) => number(token),
        Expression::String(token) => string(token),
        Expression::Symbol(token) => match token.token().token_type() {
            TokenType::Symbol {
                symbol: Symbol::True,
            } => Value::Bool(true),
            TokenType::Symbol {
                symbol: Symbol::False,
            } => Value::Bool(false),
            _ => Value::Null,
        },
        Expression::UnaryOperator {
            unop: UnOp::Minus(_),
            expression,
        } => match eval(expression) {
            Value::Integer(int) => {
                Value::Integer(i64::try_from(-i128::from(int)).unwrap_or_default().into())
            }
            Value::Float(float) => Value::Float(-float),
            _ => Value::Null,
        },
        Expression::Parentheses { expression, .. } => eval(expression),
        Expression::TableConstructor(table) => {
            let mut next_index: u64 = 1;
            let mut entries = Vec::new();
            for field in table.fields() {
                match field {
                    Field::ExpressionKey { key, value, .. } => {
                        entries.push((eval(key), eval(value)));
                    }
                    Field::NameKey { key, value, .. } => {
                        entries.push((Value::Text(key.token().to_string()), eval(value)));
                    }
                    Field::NoKey(value) => {
                        entries.push((Value::Integer(next_index.into()), eval(value)));
                        next_index += 1;
                    }
                    _ => {}
                }
            }
            Value::Map(entries)
        }
        _ => Value::Null,
    }
}

fn number(token: &TokenReference) -> Value {
    let text = token.token().to_string();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
        && let Ok(int) = i64::from_str_radix(hex, 16)
    {
        return Value::Integer(int.into());
    }
    if let Ok(int) = text.parse::<i64>() {
        return Value::Integer(int.into());
    }
    text.parse::<f64>().map_or(Value::Null, Value::Float)
}

fn string(token: &TokenReference) -> Value {
    match token.token().token_type() {
        TokenType::StringLiteral {
            literal,
            multi_line_depth,
            ..
        } => {
            // Long strings are raw; short strings may contain escapes.
            if *multi_line_depth > 0 || literal.starts_with('\n') || !literal.contains('\\') {
                Value::Text(literal.trim_start_matches('\n').to_string())
            } else {
                Value::Text(unescape(literal))
            }
        }
        _ => Value::Null,
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::*;
    use crate::questie::lua;

    #[test]
    fn reads_table_assignments() -> TestResult {
        let source = r#"
            local QuestXP = QuestieLoader:ImportModule("QuestXP");
            QuestXP.db = {
              [2] = {30, 2450}, -- comment
              [5] = {20, 390},
            }
            QuestXP.db[7] = {2, -170.5}
        "#;
        let found = assignments(source)?;
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].target, "QuestXP");
        assert_eq!(
            found[0].value,
            Value::Null,
            "function calls are not evaluated"
        );
        assert_eq!(found[1].target, "QuestXP.db");
        let entry = lua::get(&found[1].value, 2).ok_or("entry 2")?;
        assert_eq!(lua::get(entry, 2).and_then(lua::int), Some(2450));
        assert_eq!(found[2].keys, vec![Value::Integer(7.into())]);
        assert_eq!(
            lua::get(&found[2].value, 2).and_then(lua::number),
            Some(-170.5)
        );
        Ok(())
    }

    #[test]
    fn reads_long_string_data() -> TestResult {
        let source = "X.wowheadData = [[return {\n  [159] = { [6] = 10.99 },\n}]]";
        let found = assignments(source)?;
        let text = lua::text(&found[0].value).ok_or("long string")?;
        let data = returned(&text)?;
        let item = lua::pairs(&data);
        assert_eq!(lua::int(&item[0].0), Some(159));
        assert_eq!(lua::get(item[0].1, 6).and_then(lua::number), Some(10.99));
        Ok(())
    }

    #[test]
    fn unescapes_short_strings() -> TestResult {
        let found = assignments(r#"name = "Bob\'s \"thing\"""#)?;
        assert_eq!(
            lua::text(&found[0].value).as_deref(),
            Some(r#"Bob's "thing""#)
        );
        Ok(())
    }
}
