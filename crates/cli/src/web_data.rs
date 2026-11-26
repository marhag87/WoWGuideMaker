//! `wgm web-data`: the dataset in the compact form the web app loads (CBOR).

use std::error::Error;
use std::fs::create_dir_all;
use std::fs::write;
use std::path::PathBuf;

use clap::Args;

use crate::simulate;

#[derive(Debug, Args)]
pub struct WebDataArgs {
    /// Dataset from `wgm import --out` (RON).
    #[arg(long)]
    dataset: PathBuf,
    /// Where to write it, usually `crates/web/data/dataset.cbor` (not committed: it is
    /// derived from QuestieDB).
    #[arg(long, default_value = "crates/web/data/dataset.cbor")]
    out: PathBuf,
}

pub fn run(args: WebDataArgs) -> Result<(), Box<dyn Error>> {
    let dataset = simulate::load_dataset(&args.dataset)?;
    let mut bytes = Vec::new();
    ciborium::into_writer(&dataset, &mut bytes)?;
    if let Some(folder) = args.out.parent() {
        create_dir_all(folder)?;
    }
    write(&args.out, &bytes)?;
    println!(
        "wrote {} ({:.1} MB)",
        args.out.display(),
        bytes.len() as f64 / 1_000_000.0
    );
    Ok(())
}
