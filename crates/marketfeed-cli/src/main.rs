mod command;
mod error;
mod handlers;
mod output;

use clap::Parser;
use command::MarketfeedCommand;
use error::CliOutcome;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "marketfeed",
    about = "CLI for the marketfeed crates: query live APIs, parse CSV exports, manage local caches, compose time series, and validate data quality",
    version
)]
struct Cli {
    #[command(flatten)]
    cmd: MarketfeedCommand,
}

impl Cli {
    fn run(self) -> ExitCode {
        match self.cmd.run() {
            Ok(output) => {
                if let Some(json) = output.json {
                    println!("{json}");
                }
                match output.outcome {
                    CliOutcome::Success => ExitCode::SUCCESS,
                    #[cfg(feature = "series")]
                    CliOutcome::ValidationFailed => ExitCode::from(3),
                }
            }
            Err(err) => {
                eprintln!("Error: {err}");
                ExitCode::from(1)
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    cli.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use std::fs;
    use std::path::Path;

    #[googletest::test]
    fn run_cli_default_returns_success() {
        let cli = Cli {
            cmd: MarketfeedCommand::default(),
        };
        assert_that!(cli.run(), eq(ExitCode::SUCCESS));
    }

    #[googletest::test]
    fn verify_msrv_badge_consistency_succeeds() -> Result<(), Box<dyn std::error::Error>> {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace_manifest = fs::read_to_string(manifest_dir.join("../../Cargo.toml"))?;
        let rust_version_line = workspace_manifest
            .lines()
            .find(|line| line.trim().starts_with("rust-version"))
            .ok_or("rust-version not found in workspace Cargo.toml")?;
        let rust_version = rust_version_line
            .split('=')
            .nth(1)
            .ok_or("Invalid rust-version entry")?
            .trim()
            .trim_matches('"');
        let mut parts = rust_version.split('.');
        let major = parts.next().ok_or("Missing major version component")?;
        let minor = parts.next().ok_or("Missing minor version component")?;
        let badge_target = format!("https://img.shields.io/badge/MSRV-{major}.{minor}%2B-");

        let readme_content = fs::read_to_string(manifest_dir.join("README.md"))?;
        assert_that!(readme_content.contains(&badge_target), is_true());
        Ok(())
    }
}
