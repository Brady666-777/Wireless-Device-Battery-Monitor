//! Runs an official add-on: a DLL from BatteryHub's releases (sources in addons/), loaded into
//! this process on a thread of its own, or with `--addon <id>` into a process of its own
//! (isolation). Both speak the add-on protocol (docs/ADDONS.md): a JSON line out per change, a
//! command line in.
use super::drawn;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, channel};

/// Runs the add-on until `commands` is closed or `out` says nobody listens.
pub(super) fn run(id: &str, commands: Receiver<String>, out: impl FnMut(&str) -> bool + Send) {
    batteryhub::addons::run_dll(id, commands, out);
}

/// `--addon <id>`: the isolated form. BatteryHub is at the other end of stdin and stdout.
pub(super) fn serve(id: &str) {
    let (to, commands) = channel();
    let this = id.to_owned();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(code) = line.strip_prefix("lang ") {
                batteryhub::addons::words_of(&this, code);
                continue;
            }
            if line.starts_with("draw ") {
                if let Some(answer) = drawn::serve(&this, &line) {
                    say(&answer);
                }
                continue;
            }
            if to.send(line).is_err() {
                break;
            }
        }
    });
    run(id, commands, say);
}

/// A line for BatteryHub; false when nobody listens.
fn say(line: &str) -> bool {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").and_then(|_| out.flush()).is_ok()
}
