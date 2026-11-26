use clap::Parser;

fn main() {
    let cli = ai_dns::console::Cli::parse();
    std::process::exit(ai_dns::console::main(cli));
}
