use clap::Parser;
use clickup_cli::cli::Cli;

fn main() {
    let cli = Cli::parse();
    if let Err(e) = clickup_cli::run(cli) {
        eprintln!("error: {e}");
        std::process::exit(e.exit_code());
    }
}
