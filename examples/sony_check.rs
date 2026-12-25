//! What the connected Sony headphones tell about their noise control. Read-only unless --round-trip
//! is given: that tries every mode and restores the one it found.
use batteryhub::drivers::sony_mdr::noise::{Error, Mode, Reading};
use batteryhub::drivers::sony_mdr::owner::{Reply, request, single_pair};
use std::{sync::mpsc, thread::sleep, time::Duration};

fn ask(key: &str, wanted: Option<Mode>) -> Reply {
    let (tx, rx) = mpsc::channel();
    request(key, wanted, None, move |reply| {
        let _ = tx.send(reply);
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap_or(Reply { result: Err(Error::Unavailable), caps: None })
}

fn main() {
    let Some(d) = single_pair() else {
        eprintln!("Expected one connected pair of Sony headphones.");
        std::process::exit(1)
    };
    let first = ask(&d.key, None);
    println!("Can do: {:?}", first.caps);
    println!("Current: {:?}", first.result);
    let Ok(Reading { mode: initial, .. }) = first.result else { std::process::exit(1) };
    if !std::env::args().any(|a| a == "--round-trip") {
        return;
    }
    let mut ok = true;
    for mode in [Mode::Cancel, Mode::Off, Mode::Ambient { level: 16, voice: true }, initial] {
        sleep(Duration::from_millis(600));
        let result = ask(&d.key, Some(mode)).result;
        println!("Requested {mode:?}, read back {result:?}");
        ok &= result.is_ok_and(|r| r.confirmed);
    }
    assert!(ok, "Mode test failed");
}
