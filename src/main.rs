use std::process::ExitCode;
fn main() -> ExitCode {
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [flag] if flag == "--version" => println!("truing {}", env!("CARGO_PKG_VERSION")),
        [flag] if flag == "--help" => {
            println!("truing --version | --help\nPreview: run is unavailable.")
        }
        _ => {
            eprintln!("truing: evaluation unavailable in this preview");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
