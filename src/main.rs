use gitgrove::{app::App, git::Repo, kitty::Mode};
use std::path::Path;
fn usage() -> ! {
    eprintln!("Usage: gitgrove [--graph auto|kitty|unicode] [repository-path]");
    std::process::exit(2);
}
fn main() {
    let mut args = std::env::args().skip(1);
    let mut mode = Mode::Auto;
    let mut path = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("gitgrove {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("gitgrove [--graph auto|kitty|unicode] [repository-path]\nInteractive Git history explorer. Run inside a Git repository.\nAuto detects terminal graphics and theme; unicode disables graphics.\nPress ? for help, : for commands, q to quit.");
                return;
            }
            "--graph" => {
                mode = args
                    .next()
                    .as_deref()
                    .and_then(Mode::parse)
                    .unwrap_or_else(|| usage());
            }
            s if s.starts_with("--graph=") => {
                mode = Mode::parse(&s[8..]).unwrap_or_else(|| usage());
            }
            s if s.starts_with('-') => usage(),
            _ => {
                if path.is_some() {
                    usage();
                }
                path = Some(arg);
            }
        }
    }
    let path = Path::new(path.as_deref().unwrap_or("."));
    if let Err(e) = Repo::discover(path)
        .and_then(App::new)
        .and_then(|mut a| a.run_with_mode(mode))
    {
        eprintln!("gitgrove: {e}");
        std::process::exit(1);
    }
}
