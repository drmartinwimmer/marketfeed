use clap::Subcommand;
use std::path::PathBuf;

/// Local CSV export formats supported under `marketfeed parse`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParseCommand {
    /// Parse a local Deutsche Börse / Xetra CSV export into JSON.
    Xetra {
        /// Path to the Xetra CSV file to parse.
        #[arg(long)]
        file: PathBuf,
    },
    /// Parse a local Investing.com historical CSV export into JSON.
    Investing {
        /// Path to the Investing.com CSV file to parse.
        #[arg(long)]
        file: PathBuf,
    },
}
