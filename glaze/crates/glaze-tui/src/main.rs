//! `glaze-tui`: settings in a terminal, for experiments and for what Glaze
//! Settings doesn't have yet. Changes are saved at once, and the desktop picks
//! them up while it runs.

#[cfg(unix)]
mod knobs;
#[cfg(unix)]
mod screen;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("-V" | "--version") => {
            println!("glaze-tui {}", glaze_common::VERSION);
            return std::process::ExitCode::SUCCESS;
        }
        Some(arg) => {
            println!("usage: glaze-tui\n\nExperiments and settings that Glaze Settings doesn't have yet.");
            let asked = matches!(arg, "-h" | "--help");
            return std::process::ExitCode::from(u8::from(!asked));
        }
    }
    match screen::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("glaze-tui: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("glaze-tui: only for Unix terminals");
}
