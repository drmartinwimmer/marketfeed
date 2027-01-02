use clap::Parser;
use marketfeed_server::MarketfeedServerCli;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = MarketfeedServerCli::parse();
    match cli.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
