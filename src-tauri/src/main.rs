#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// `kronloop` takes no real CLI arguments — it's a GUI app launched with none.
/// Previously any argument (including `--version`, or a typo) was silently
/// ignored and the full GUI launched anyway, which made `kronloop --version`
/// pop a window instead of printing anything. Handle the conventional flags
/// and reject anything else instead of falling through to `run()`.
///
/// Note: under `windows_subsystem = "windows"` (release builds on Windows),
/// this process has no attached console, so `--version`/`--help` output is
/// invisible there even though it works everywhere else. Not fixed here —
/// would need an explicit `AttachConsole`/`AllocConsole` call on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Launch,
    PrintVersion,
    PrintHelp,
    Reject(String),
}

/// Pure so it's testable without spawning the GUI. Only looks at the first
/// argument — this binary has nothing that takes a value, so anything past
/// it is irrelevant to the decision.
fn classify(first_arg: Option<&str>) -> Action {
    match first_arg {
        None => Action::Launch,
        Some("--version") | Some("-V") => Action::PrintVersion,
        Some("--help") | Some("-h") => Action::PrintHelp,
        Some(other) => Action::Reject(other.to_string()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match classify(args.get(1).map(String::as_str)) {
        Action::Launch => kronloop::run(),
        Action::PrintVersion => println!("kronloop {}", env!("CARGO_PKG_VERSION")),
        Action::PrintHelp => print_help(),
        Action::Reject(other) => {
            eprintln!("kronloop: unrecognized argument '{other}'\n");
            print_help();
            std::process::exit(2);
        }
    }
}

fn print_help() {
    println!(
        "kronloop {}\n{}\n\nUsage: kronloop [OPTIONS]\n\nOptions:\n  -h, --help     Print help\n  -V, --version  Print version\n\nRun with no arguments to launch the app.",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_DESCRIPTION"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_args_launches_the_gui() {
        assert_eq!(classify(None), Action::Launch);
    }

    #[test]
    fn version_flags_print_version() {
        assert_eq!(classify(Some("--version")), Action::PrintVersion);
        assert_eq!(classify(Some("-V")), Action::PrintVersion);
    }

    #[test]
    fn help_flags_print_help() {
        assert_eq!(classify(Some("--help")), Action::PrintHelp);
        assert_eq!(classify(Some("-h")), Action::PrintHelp);
    }

    #[test]
    fn unknown_argument_is_rejected_not_launched() {
        // Regression test: this used to silently fall through to
        // kronloop::run() and pop a full GUI window for any typo.
        assert_eq!(
            classify(Some("--bogus")),
            Action::Reject("--bogus".to_string())
        );
        assert_eq!(
            classify(Some("banana")),
            Action::Reject("banana".to_string())
        );
    }
}
