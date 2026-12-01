//! `wgm report`: read a tester's report from the web app ("Copy report") back: which page,
//! when, what it planned and what went wrong, its settings, and each character string pasted
//! in, written out for `wgm replan --snapshot`.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use clap::Args;

#[derive(Args, Debug)]
pub struct ReportArgs {
    /// A file holding the report, as copied from the web app (`WGM1R:…`).
    report: PathBuf,
    /// Where each character string goes, `character-1.txt` on, the main first.
    #[arg(long, default_value = "out/report")]
    out: PathBuf,
}

/// A Unix time as `2026-12-01 16:12 UTC` (days to a date: Howard Hinnant's `civil_from_days`).
fn utc(time: i64) -> String {
    let days = time.div_euclid(86_400);
    let seconds = time.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        seconds / 3600,
        seconds / 60 % 60
    )
}

pub fn run(args: ReportArgs) -> Result<(), Box<dyn Error>> {
    let text = fs::read_to_string(&args.report)?;
    let report = exchange::report::from_string(&text)?;
    println!(
        "page {} ({}), copied {}",
        report.build,
        report
            .release
            .as_deref()
            .map_or("not a release".to_owned(), |release| format!(
                "release {release}"
            )),
        utc(report.time)
    );
    println!("browser: {}", report.browser);
    match &report.plan {
        Some(plan) => println!("plan: {plan}"),
        None => println!("plan: none yet"),
    }
    for error in &report.errors {
        println!("error: {error}");
    }
    println!(
        "settings: {}",
        serde_json::to_string_pretty(&report.settings)?
    );
    fs::create_dir_all(&args.out)?;
    for (index, string) in report.characters.iter().enumerate() {
        let number = index + 1;
        let path = args.out.join(format!("character-{number}.txt"));
        fs::write(&path, string)?;
        match exchange::snapshot::from_string(string) {
            Ok(snapshot) => {
                let following = snapshot.following.as_ref().map_or(
                    "RestedXP on no guide".to_owned(),
                    |following| {
                        format!(
                            "RestedXP on {} step {}",
                            following.guide,
                            following
                                .step
                                .map_or("?".to_owned(), |step| step.to_string())
                        )
                    },
                );
                println!(
                    "character {number}: {} level {}, {} events, addon {}, {following}: {}",
                    snapshot.character,
                    snapshot.level,
                    snapshot.events.len(),
                    snapshot.addon.as_deref().unwrap_or("too old to say"),
                    path.display()
                );
            }
            Err(error) => println!("character {number}: {error}: {}", path.display()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_times_read_as_dates() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(1_796_141_521), "2026-12-01 16:12 UTC");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00 UTC");
    }
}
