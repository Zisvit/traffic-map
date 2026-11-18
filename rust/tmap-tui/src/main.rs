use std::io::Write;

use clap::Parser;
use tmap_tui::cli::Cli;

fn main() {
    let cli = Cli::parse();
    let code = match cli.config() {
        Ok(mut cfg) => {
            if cli.verbose {
                // The log never goes to stdout: the map and the snapshot own it.
                let _ = std::io::stderr().flush();
            }
            if let Some(path) = cfg.snapshot.clone() {
                tmap_tui::snapshot::snapshot(&cfg, &path, cfg.frames as usize)
            } else {
                cfg.poll_ms = cfg.poll_ms.max(1);
                tmap_tui::app::run(cfg)
            }
        }
        Err(message) => Err(message),
    };
    match code {
        Ok(()) => std::process::exit(0),
        Err(message) => {
            eprintln!("tmap: {message}");
            std::process::exit(2);
        }
    }
}
