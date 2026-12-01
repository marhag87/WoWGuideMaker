//! A tester's report from the web app ("Copy report"): which page, its settings and the
//! characters pasted in (each the addon's string, with its event log), and what went wrong, as
//! one string to paste to the developer: `WGM1R:` + base64 of Deflate-compressed CBOR, like
//! the addon's strings. `wgm report` reads it back.

use ciborium::Value;
use serde::Deserialize;
use serde::Serialize;

use crate::codec::decode_game_string;
use crate::codec::encode_game_string;

pub const REPORT_PREFIX: &str = "WGM1R:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The page's commit (`48aae62`; `+` with changes not committed yet).
    pub build: String,
    /// Its release (`wgm release`), when it is one.
    pub release: Option<String>,
    /// When the report was copied: Unix time.
    pub time: i64,
    /// The browser (`navigator.userAgent`).
    pub browser: String,
    /// The page's settings as it holds them (the web app's `Form`).
    pub settings: Value,
    /// The character strings pasted in, the main first, exactly as pasted.
    pub characters: Vec<String>,
    /// The last plan's summary ("Predicted 27:58 to level 34, 140 quests"), when there is one.
    pub plan: Option<String>,
    /// What went wrong: the data not loading, the planner failing.
    pub errors: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("not a report from the web app (it starts with {REPORT_PREFIX})")]
    NotAReport,
    #[error("the report is damaged: {0}")]
    Damaged(String),
}

/// The report as a string to paste.
pub fn to_string(report: &Report) -> String {
    let mut cbor = Vec::new();
    // Writing to a Vec can't fail.
    let _ = ciborium::into_writer(report, &mut cbor);
    encode_game_string(REPORT_PREFIX, &cbor)
}

/// A report pasted back, wrapped or not.
pub fn from_string(text: &str) -> Result<Report, ReportError> {
    if !text.trim().starts_with(REPORT_PREFIX) {
        return Err(ReportError::NotAReport);
    }
    let cbor = decode_game_string(REPORT_PREFIX, text)
        .ok_or_else(|| ReportError::Damaged("not valid base64 and Deflate".to_owned()))?;
    ciborium::from_reader(cbor.as_slice()).map_err(|error| ReportError::Damaged(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use testresult::TestResult;

    #[test]
    fn a_report_round_trips() -> TestResult {
        let report = Report {
            build: "48aae62".to_owned(),
            release: Some("5cf99135db27".to_owned()),
            time: 1_796_140_000,
            browser: "Mozilla/5.0".to_owned(),
            settings: Value::Map(vec![(
                Value::Text("target_level".to_owned()),
                Value::Integer(34.into()),
            )]),
            characters: vec!["WGM1S:abc".to_owned()],
            plan: Some("Predicted 27:58 to level 34, 140 quests".to_owned()),
            errors: vec!["planning worker: boom".to_owned()],
        };
        let text = to_string(&report);
        assert!(text.starts_with(REPORT_PREFIX));
        // Pasted text may wrap.
        let wrapped = format!("  {}\n{}  ", &text[..20], &text[20..]);
        assert_eq!(from_string(&wrapped)?, report);
        assert!(matches!(
            from_string("WGM1S:abc"),
            Err(ReportError::NotAReport)
        ));
        Ok(())
    }
}
