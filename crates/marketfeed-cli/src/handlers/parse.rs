use crate::command::parse::ParseCommand;
use crate::error::CliError;
use crate::output::encode_json;
use marketfeed::investing::InvestingCsvReader;
use marketfeed::xetra::XetraCsvReader;

pub(crate) fn run(source: ParseCommand, compact: bool) -> Result<String, CliError> {
    match source {
        ParseCommand::Xetra { file } => {
            let entries = XetraCsvReader::read_path(&file)?;
            encode_json(&entries, compact)
        }
        ParseCommand::Investing { file } => {
            let entries = InvestingCsvReader::read_path(&file)?;
            encode_json(&entries, compact)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::command::MarketfeedCommand;
    use crate::error::CliOutcome;
    use clap::Parser;
    use googletest::prelude::*;
    use std::fs;
    use tempfile::TempDir;

    #[derive(Parser, Debug)]
    struct TestCli {
        #[command(flatten)]
        cmd: MarketfeedCommand,
    }

    #[googletest::test]
    fn run_parse_xetra_and_investing_subcommands_succeed() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp_dir = TempDir::new()?;
        let xetra_path = temp_dir.path().join("ENR.csv");
        fs::write(
            &xetra_path,
            concat!(
                "Xetra;DE000ENER6Y0;\"\";\"\";\"\";\"\";\"\"\n",
                "Date;Open;Close;High;Low;Volume;Volume units\n",
                "04/04/25;42.10;43.50;44.00;41.80;\"1,234,567\";\"28,500\"\n",
            ),
        )?;

        let xetra_cli = TestCli::try_parse_from([
            "marketfeed",
            "parse",
            "xetra",
            "--file",
            &xetra_path.to_string_lossy(),
        ])?;
        let xetra_out = xetra_cli.cmd.run()?;
        assert_that!(xetra_out.outcome, eq(CliOutcome::Success));
        assert_that!(xetra_out.json.as_deref(), some(contains_substring("43.50")));

        let investing_path = temp_dir.path().join("GOOG.csv");
        fs::write(
            &investing_path,
            concat!(
                "\"Date\",\"Price\",\"Open\",\"High\",\"Low\",\"Vol.\",\"Change %\"\n",
                "\"04/04/2025\",\"152.45\",\"151.00\",\"153.20\",\"150.10\",\"12.5K\",\"+1.25%\"\n",
            ),
        )?;

        let investing_cli = TestCli::try_parse_from([
            "marketfeed",
            "parse",
            "investing",
            "--file",
            &investing_path.to_string_lossy(),
        ])?;
        let investing_out = investing_cli.cmd.run()?;
        assert_that!(investing_out.outcome, eq(CliOutcome::Success));
        assert_that!(
            investing_out.json.as_deref(),
            some(contains_substring("152.45"))
        );
        Ok(())
    }
}
