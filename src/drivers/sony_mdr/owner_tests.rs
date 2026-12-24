//! Stand-in headphones that speak the real frames. Nothing here opens Bluetooth.
use super::super::{ACK, COMMAND, decode, encode};
use super::*;
use crate::drivers::sony_mdr::timing::Source;
use std::sync::Arc;

/// Answers recorded by libmdr (WH-1000XM3, WF-1000XM5) and read from a WH-ULT900N.
const V1_HELLO: [u8; 4] = [1, 0, 0x40, 0x10];
const V2_HELLO: [u8; 8] = [1, 0, 3, 0, 0x20, 2, 0, 0];
const CANCEL: [u8; 7] = [0x67, 0x17, 1, 1, 0, 0, 20];
const KEY: &str = "bt:x";

#[derive(Clone)]
struct Fake {
    hello: Option<Vec<u8>>,
    functions: Vec<u8>,
    /// The answer to 66.
    mode: Vec<u8>,
    charge: Vec<u8>,
    /// A change shows only after this many readings.
    slow: usize,
    /// Reads after a SET that already echo the target, but still say "changing".
    changing: usize,
    /// Changes are acknowledged and ignored.
    stubborn: bool,
    /// The channel dies right after the next change.
    dies_on_set: bool,
}

#[derive(Default)]
struct World {
    device: Option<Device>,
    pairs: HashMap<Version, Fake>,
    next: Option<Vec<u8>>,
    out: Vec<u8>,
    dead: bool,
    busy: bool,
    /// Channels open now, and the most at once.
    open: usize,
    most: usize,
    opened: Vec<Version>,
    /// Every command, with the version of its channel.
    sent: Vec<(Version, Vec<u8>)>,
    seen: Vec<Mode>,
    log: Vec<Switch>,
    notes: Vec<String>,
    /// So many connections are refused first.
    refuse: usize,
}

type Shared = Arc<Mutex<World>>;
struct Line(Shared, Version);
struct Held(Shared);
struct Air(Shared);

impl Drop for Line {
    fn drop(&mut self) {
        self.0.lock().unwrap().open -= 1;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut w = self.0.lock().unwrap();
        assert_eq!(w.open, 0, "the claim outlives the channel");
        w.busy = false;
    }
}

impl Wire for Line {
    fn send(&self, data: &[u8]) -> bool {
        let mut guard = self.0.lock().unwrap();
        let w = &mut *guard;
        let (kind, seq, p) = decode(&data[1..data.len() - 1]).unwrap();
        if w.dead {
            return false;
        }
        if kind != COMMAND {
            return true;
        }
        w.sent.push((self.1, p.clone()));
        w.out.extend(encode(ACK, 1 - seq, &[]));
        let f = w.pairs.get_mut(&self.1).unwrap();
        let reply = match p[0] {
            0x00 => f.hello.clone(),
            0x04 => Some([&[5, 1, 8][..], b"ULT WEAR"].concat()),
            0x06 => Some(f.functions.clone()),
            0x10 | 0x22 => (f.charge[0] == p[0] + 1 && f.charge[1] == p[1]).then(|| f.charge.clone()),
            0x66 if f.changing > 0 && w.next.is_some() => {
                f.changing -= 1;
                let mut pending = w.next.clone().unwrap();
                pending[2] = 0;
                Some(pending)
            }
            0x66 => {
                if f.slow > 0 {
                    f.slow -= 1;
                } else if let Some(next) = w.next.take() {
                    f.mode = next;
                }
                (f.mode[1] == p[1]).then(|| f.mode.clone())
            }
            0x68 => {
                if !f.stubborn {
                    let mut reply = [&[0x67], &p[1..]].concat();
                    if self.1 == Version::V1 && reply[2] == 0x11 {
                        reply[2] = 1;
                    }
                    w.next = Some(reply);
                }
                w.dead |= f.dies_on_set;
                f.dies_on_set = false;
                None
            }
            _ => None,
        };
        if let Some(reply) = reply {
            w.out.extend(encode(COMMAND, seq, &reply));
        }
        true
    }
    fn recv(&self, _: u32) -> Option<Vec<u8>> {
        let mut w = self.0.lock().unwrap();
        let out = std::mem::take(&mut w.out);
        (!w.dead && !out.is_empty()).then_some(out)
    }
    fn waiting(&self) -> bool {
        let w = self.0.lock().unwrap();
        w.dead || !w.out.is_empty()
    }
}

impl Net for Air {
    type Wire = Line;
    type Claim = Held;
    fn find(&self, _: &str) -> Option<Device> {
        self.0.lock().unwrap().device.clone()
    }
    fn claim(&self, _: &str) -> Option<Held> {
        let mut w = self.0.lock().unwrap();
        (!std::mem::replace(&mut w.busy, true)).then(|| Held(self.0.clone()))
    }
    fn connect(&self, _: &Device, version: Version) -> Result<Line, i32> {
        let mut w = self.0.lock().unwrap();
        if w.refuse > 0 {
            w.refuse -= 1;
            return Err(10048);
        }
        w.pairs.get(&version).ok_or(10051)?;
        w.opened.push(version);
        w.open += 1;
        w.most = w.most.max(w.open);
        w.dead = false;
        w.out.clear();
        Ok(Line(self.0.clone(), version))
    }
    fn seen(&self, _: &str, reading: &Reading) {
        self.0.lock().unwrap().seen.push(reading.mode);
    }
    fn learned(&self, _: &str, _: Caps) {}
    fn log(&self, switch: &Switch) {
        self.0.lock().unwrap().log.push(switch.clone());
    }
    fn note(&self, text: &str) {
        self.0.lock().unwrap().notes.push(text.to_string());
    }
}

fn v2() -> Fake {
    Fake {
        hello: Some(V2_HELLO.to_vec()),
        functions: vec![7, 0, 2, 0x20, 0xFF, 0x6B, 3],
        mode: CANCEL.to_vec(),
        charge: vec![0x23, 0, 74, 0],
        slow: 0,
        changing: 0,
        stubborn: false,
        dies_on_set: false,
    }
}

fn v1() -> Fake {
    Fake { hello: Some(V1_HELLO.to_vec()), functions: vec![7, 0, 2, 0x11, 0x62], mode: vec![0x67, 2, 1, 2, 2, 1, 0, 0], charge: vec![0x11, 0, 60, 0], ..v2() }
}

fn world(pairs: &[(Version, Fake)]) -> Shared {
    let services = pairs.iter().map(|p| p.0.service()).collect();
    Arc::new(Mutex::new(World {
        device: Some(Device { name: "Headphones".into(), container: "x".into(), services, ..Default::default() }),
        pairs: pairs.iter().cloned().collect(),
        ..Default::default()
    }))
}

fn pair(w: &Shared) -> Pair<Air> {
    Pair::new(Air(w.clone()), KEY.into(), KEEP)
}

fn ask(p: &mut Pair<Air>, wanted: Option<Mode>) -> Result<Reading, Error> {
    p.noise(wanted, &mut Steps::default())
}

/// One look at the world (a guard must not live on in the same statement).
fn look<R>(w: &Shared, f: impl FnOnce(&World) -> R) -> R {
    f(&w.lock().unwrap())
}

fn sets(w: &Shared) -> usize {
    w.lock().unwrap().sent.iter().filter(|s| s.1[0] == 0x68).count()
}

#[test]
fn one_channel_serves_battery_and_every_click() {
    let w = world(&[(Version::V2, v2())]);
    let mut p = pair(&w);
    assert_eq!(ask(&mut p, None).unwrap().mode, Mode::Cancel);
    let device = w.lock().unwrap().device.clone().unwrap();
    assert_eq!(p.charge(&device).unwrap().percent, 74);
    let ambient = Mode::Ambient { level: 20, voice: false };
    for want in [Mode::Off, ambient, ambient, Mode::Cancel] {
        let got = ask(&mut p, Some(want)).unwrap();
        assert_eq!((got.mode, got.confirmed), (want, true));
    }
    let w = w.lock().unwrap();
    // Opened and greeted once, its functions asked once; the mode it already has is not written.
    assert_eq!((w.opened.len(), w.most), (1, 1));
    let count = |command: u8| w.sent.iter().filter(|s| s.1[0] == command).count();
    assert_eq!((count(0x00), count(0x06), count(0x68)), (1, 1, 3));
}

#[test]
fn a_v1_pair_never_hears_the_battery_question_of_v2() {
    for pairs in [vec![(Version::V1, v1())], vec![(Version::V1, v1()), (Version::V2, Fake { hello: None, charge: vec![0, 0], ..v2() })]] {
        let w = world(&pairs);
        let mut p = pair(&w);
        let device = w.lock().unwrap().device.clone().unwrap();
        // Again after the channel died, and after the pair came back.
        for _ in 0..3 {
            assert_eq!(p.charge(&device).unwrap().percent, 60);
            w.lock().unwrap().dead = true;
        }
        let w = w.lock().unwrap();
        assert!(w.sent.iter().any(|s| s.0 == Version::V1 && s.1[0] == 0x10));
        assert!(w.sent.iter().all(|s| s.0 != Version::V1 || s.1[0] != 0x22), "22 switches a V1 pair off");
        assert!(w.sent.iter().all(|s| s.0 != Version::V2 || s.1[0] != 0x10), "10 is another command in V2");
    }
    // Unknown services (nothing listed) with a V1 pair that gives no battery level at all.
    let w = world(&[(Version::V1, Fake { charge: vec![0, 0], ..v1() })]);
    w.lock().unwrap().device.as_mut().unwrap().services.clear();
    let device = w.lock().unwrap().device.clone().unwrap();
    assert!(pair(&w).charge(&device).is_none());
    assert!(w.lock().unwrap().sent.iter().all(|s| s.1[0] != 0x22));
}

#[test]
fn the_version_is_the_one_of_the_open_service() {
    // Both services: the newer one.
    let w = world(&[(Version::V1, v1()), (Version::V2, v2())]);
    assert!(ask(&mut pair(&w), None).is_ok());
    assert_eq!(w.lock().unwrap().opened, [Version::V2]);
    // An answer of the other generation: nothing more is sent on that channel.
    let w = world(&[(Version::V1, v1()), (Version::V2, Fake { hello: Some(V1_HELLO.to_vec()), ..v2() })]);
    assert_eq!(ask(&mut pair(&w), Some(Mode::Off)).unwrap().mode, Mode::Off);
    {
        let w = w.lock().unwrap();
        assert_eq!(w.opened, [Version::V2, Version::V1]);
        assert_eq!(w.sent.iter().filter(|s| s.0 == Version::V2).count(), 1);
    }
    for hello in [vec![1, 0, 3, 0, 0x20, 2, 1, 0], vec![1, 0, 3], vec![1; 12]] {
        let w = world(&[(Version::V2, Fake { hello: Some(hello), ..v2() })]);
        assert_eq!(ask(&mut pair(&w), Some(Mode::Off)), Err(Error::Unavailable));
        assert_eq!(w.lock().unwrap().sent.len(), 1);
    }
}

#[test]
fn nothing_is_written_without_a_proven_type_and_a_valid_reading() {
    let refused = [
        (Version::V2, Fake { functions: vec![7, 0, 1, 0x67, 1], mode: vec![0x67, 0x22, 1, 1, 0, 21], ..v2() }, Error::Unavailable),
        (Version::V2, Fake { functions: vec![7, 0, 1, 0x20, 1], ..v2() }, Error::Unsupported),
        (Version::V1, Fake { functions: vec![7, 0, 1, 0x61], ..v1() }, Error::Unsupported),
        (Version::V1, Fake { mode: vec![0x67, 2, 1, 2, 2], ..v1() }, Error::Unavailable),
        // It lists the function, but its answer does not fit.
        (Version::V2, Fake { mode: vec![0x67, 0x17, 1, 7, 0, 0, 20], ..v2() }, Error::Unavailable),
        (Version::V2, Fake { mode: vec![0x67, 0x17, 1, 1], ..v2() }, Error::Unavailable),
        // It never said which protocol it speaks, or what it can do.
        (Version::V2, Fake { hello: None, ..v2() }, Error::Unavailable),
        (Version::V2, Fake { functions: vec![7, 0, 9, 0x6B, 3], ..v2() }, Error::Unavailable),
    ];
    for (version, fake, error) in refused {
        let w = world(&[(version, fake)]);
        assert_eq!(ask(&mut pair(&w), Some(Mode::Off)), Err(error));
        assert_eq!(sets(&w), 0);
    }
}

#[test]
fn matching_mode_in_progress_needs_a_finished_read_without_another_set() {
    let w = world(&[(Version::V2, Fake { changing: 2, ..v2() })]);
    let got = ask(&mut pair(&w), Some(Mode::Off)).unwrap();
    assert_eq!((got.mode, got.confirmed), (Mode::Off, true));
    assert_eq!(sets(&w), 1);
    // One read before SET, two transitional replies, then the final value.
    assert_eq!(look(&w, |w| w.sent.iter().filter(|(_, p)| p[0] == 0x66).count()), 4);
    assert_eq!(look(&w, |w| w.opened.len()), 1);
}

#[test]
fn an_ack_is_no_confirmation() {
    let w = world(&[(Version::V2, Fake { stubborn: true, ..v2() })]);
    let got = ask(&mut pair(&w), Some(Mode::Off)).unwrap();
    assert_eq!((got.mode, got.confirmed), (Mode::Cancel, false));
    assert_eq!(sets(&w), 1);
    // A change that shows late is read again, not written again.
    let w = world(&[(Version::V2, Fake { slow: 3, ..v2() })]);
    assert_eq!(ask(&mut pair(&w), Some(Mode::Off)).map(|r| (r.mode, r.confirmed)), Ok((Mode::Off, true)));
    assert_eq!(sets(&w), 1);
}

#[test]
fn a_dead_channel_is_opened_again_but_no_change_is_sent_twice() {
    let w = world(&[(Version::V2, v2())]);
    let mut p = pair(&w);
    ask(&mut p, None).unwrap();
    w.lock().unwrap().dead = true;
    assert_eq!(ask(&mut p, Some(Mode::Off)).unwrap().mode, Mode::Off);
    assert_eq!((look(&w, |w| w.opened.len()), sets(&w)), (2, 1));
    // It died after the change was sent: the pair is asked once what it does now.
    w.lock().unwrap().pairs.get_mut(&Version::V2).unwrap().dies_on_set = true;
    let got = ask(&mut p, Some(Mode::Cancel)).unwrap();
    assert_eq!((got.mode, got.confirmed), (Mode::Cancel, true));
    assert_eq!((look(&w, |w| w.opened.len()), sets(&w)), (3, 2));
    // Gone for good.
    w.lock().unwrap().dead = true;
    w.lock().unwrap().device = None;
    assert_eq!(ask(&mut p, Some(Mode::Off)), Err(Error::Disconnected));
    assert!(p.link.is_none());
    assert_eq!(sets(&w), 2);
}

#[test]
fn a_link_that_is_away_for_a_moment_is_waited_for_and_noted() {
    let w = world(&[(Version::V2, v2())]);
    w.lock().unwrap().refuse = 3;
    let mut p = pair(&w);
    let got = p.patient(Some(Mode::Off), &mut Steps::default()).unwrap();
    assert_eq!((got.mode, got.confirmed), (Mode::Off, true));
    assert_eq!(sets(&w), 1);
    look(&w, |w| {
        let note = &w.notes[0];
        assert!(note.contains("asked=off") && note.contains("connect V2 error 10048") && note.contains("tries=4 recovered"), "{note}");
        assert!(w.notes.len() == 1 && !note.contains("Headphones"));
    });
    // Nothing wrong: nothing noted.
    p.patient(None, &mut Steps::default()).unwrap();
    assert_eq!(look(&w, |w| w.notes.len()), 1);
    // It stays away: an error in the end, and still nothing was written.
    p.link = None;
    p.patience = Duration::from_millis(900);
    w.lock().unwrap().refuse = usize::MAX;
    assert_eq!(p.patient(Some(Mode::Cancel), &mut Steps::default()), Err(Error::Unavailable));
    assert!(look(&w, |w| w.notes[1].contains("gave up")));
    assert_eq!(sets(&w), 1);
}

#[test]
fn a_change_without_an_answer_and_a_foreign_pair_are_not_tried_again() {
    let w = world(&[(Version::V2, Fake { dies_on_set: true, ..v2() })]);
    let mut p = pair(&w);
    p.patient(None, &mut Steps::default()).unwrap();
    w.lock().unwrap().refuse = 1; // the look after the change fails too
    assert_eq!(p.patient(Some(Mode::Off), &mut Steps::default()), Err(Error::Unconfirmed));
    assert_eq!(sets(&w), 1);
    let w = world(&[(Version::V2, Fake { hello: Some(V1_HELLO.to_vec()), ..v2() })]);
    assert_eq!(pair(&w).patient(None, &mut Steps::default()), Err(Error::Unavailable));
    assert_eq!(look(&w, |w| w.opened.len()), 1);
}

#[test]
fn a_pair_another_process_holds_is_left_alone() {
    let w = world(&[(Version::V2, v2())]);
    let other = Air(w.clone()).claim(KEY).unwrap();
    assert_eq!(ask(&mut pair(&w), Some(Mode::Off)), Err(Error::Unavailable));
    assert!(w.lock().unwrap().opened.is_empty());
    drop(other);
    assert!(ask(&mut pair(&w), Some(Mode::Off)).is_ok());
}

#[test]
fn abilities_are_asked_again_only_for_another_protocol() {
    let w = world(&[(Version::V2, v2())]);
    let mut p = pair(&w);
    let asked = || w.lock().unwrap().sent.iter().filter(|s| s.1[0] == 6).count();
    for times in [1, 1] {
        p.link = None;
        ask(&mut p, None).unwrap();
        assert_eq!(asked(), times);
    }
    // New firmware: another protocol number, and the noise control is gone.
    {
        let mut w = w.lock().unwrap();
        let f = w.pairs.get_mut(&Version::V2).unwrap();
        f.hello = Some(vec![1, 0, 3, 0, 0x30, 0, 0, 0]);
        f.functions = vec![7, 0, 1, 0x20, 1];
    }
    p.link = None;
    assert_eq!(ask(&mut p, Some(Mode::Off)), Err(Error::Unsupported));
    assert_eq!((asked(), sets(&w)), (2, 0));
}

#[test]
fn the_worker_keeps_logs_hears_and_closes() {
    let w = world(&[(Version::V2, v2())]);
    let (jobs, rx) = mpsc::channel();
    let net = Air(w.clone());
    let worker = std::thread::spawn(move || Pair::new(net, KEY.into(), Duration::from_millis(600)).serve(rx));
    let (tx, answers) = mpsc::channel();
    let send = |wanted: Option<Mode>, click: Option<Click>| {
        let tx = tx.clone();
        let done = Done(Some(Box::new(move |r: Reply| tx.send(r).unwrap())));
        jobs.send(Job::Noise { wanted, click, asked_us: now_us(), done }).unwrap();
        answers.recv_timeout(Duration::from_secs(5)).unwrap()
    };
    let click = |source, ipc_us| Some(Click { source, at_us: now_us(), ipc_us });
    let wait = |what: &str, f: &dyn Fn(&World) -> bool| {
        let until = Instant::now() + Duration::from_secs(5);
        while !f(&w.lock().unwrap()) {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // First click after a pause, then one on the open channel: the log tells them apart.
    assert_eq!(send(Some(Mode::Off), click(Source::Card, None)).result.unwrap().mode, Mode::Off);
    let reply = send(Some(Mode::Cancel), click(Source::Tab, Some(900)));
    assert_eq!((reply.result.unwrap().mode, reply.caps.map(|c| c.kind)), (Mode::Cancel, Some(0x17)));
    wait("both clicks are logged", &|w| w.log.len() == 2);
    {
        let w = w.lock().unwrap();
        let (first, second) = (&w.log[0], &w.log[1]);
        assert!(first.steps.connect.is_some() && first.steps.handshake.is_some() && first.click.source == Source::Card);
        assert!(second.steps.connect.is_none() && second.steps.handshake.is_none() && second.steps.write.is_some());
        assert_eq!((second.click.ipc_us, second.model.as_str(), second.version), (Some(900), "ULT WEAR", Some(Version::V2)));
        assert!(second.line().contains(" session=kept ") && !second.line().contains("Headphones"));
    }
    // A reading is no switch. The button: heard while the channel is open.
    send(None, None);
    w.lock().unwrap().out.extend(encode(COMMAND, 0, &[0x69, 0x17, 1, 1, 1, 0, 9]));
    wait("the button is heard", &|w| w.seen == [Mode::Ambient { level: 9, voice: false }]);
    assert_eq!(w.lock().unwrap().log.len(), 2);
    // Nobody asks: the channel and the pair are let go, and the next request opens one.
    wait("the idle channel is closed", &|w| w.open == 0 && !w.busy);
    send(None, None);
    assert_eq!(look(&w, |w| (w.opened.len(), w.most)), (2, 1));
    drop(jobs);
    worker.join().unwrap();
    assert_eq!(w.lock().unwrap().open, 0);
}

#[test]
fn a_battery_poll_does_not_hold_the_channel_and_tells_the_mode() {
    let w = world(&[(Version::V2, v2())]);
    let device = w.lock().unwrap().device.clone().unwrap();
    let (jobs, rx) = mpsc::channel();
    let net = Air(w.clone());
    let worker = std::thread::spawn(move || Pair::new(net, KEY.into(), KEEP).serve(rx));
    let (tx, charge) = mpsc::channel();
    jobs.send(Job::Battery(device, tx)).unwrap();
    assert_eq!(charge.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().percent, 74);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(look(&w, |w| (w.open, w.seen.clone())), (0, vec![Mode::Cancel]));
    drop(jobs);
    worker.join().unwrap();
}

#[test]
fn messages_between_the_processes_lose_nothing() {
    let caps = [None, Some(Caps { version: Version::V1, kind: 2, write: false }), Some(Caps { version: Version::V2, kind: 0x22, write: true })];
    let modes = [Mode::Off, Mode::Cancel, Mode::Ambient { level: 0, voice: true }, Mode::Ambient { level: 20, voice: false }];
    for caps in caps {
        for mode in modes {
            for ambient in [None, Some((0, false)), Some((20, true))] {
                for confirmed in [false, true] {
                    let reply = Reply { result: Ok(Reading { mode, ambient, confirmed }), caps };
                    assert_eq!(Reply::unpack(reply.pack()), reply);
                }
            }
        }
        for error in [Error::Disconnected, Error::Unavailable, Error::Unconfirmed, Error::Unsupported] {
            let reply = Reply { result: Err(error), caps };
            assert_eq!(Reply::unpack(reply.pack()), reply);
        }
    }
    assert_eq!(Reply::unpack(0).result, Err(Error::Unavailable));
    for wanted in modes.map(Some).into_iter().chain([None]) {
        let request = Request { ticket: 7, wanted, at_us: 123_456_789_012, key: KEY };
        assert_eq!(Request::decode(&request.encode()), Some(request));
    }
    let good = Request { ticket: 7, wanted: Some(Mode::Ambient { level: 20, voice: true }), at_us: 1, key: KEY }.encode();
    for (at, value) in [(0, 0), (4, 9), (5, 21)] {
        let mut bad = good.clone();
        bad[at] = value;
        assert_eq!(Request::decode(&bad), None, "{at}");
    }
    assert!(Request::decode(&good[..14]).is_none() && Request::decode(&good[..5]).is_none());
}

#[test]
fn a_lost_request_still_gets_an_answer() {
    let (tx, rx) = mpsc::channel();
    drop(Done(Some(Box::new(move |r: Reply| tx.send(r).unwrap()))));
    assert_eq!(rx.try_recv().unwrap().result, Err(Error::Unavailable));
}

#[test]
fn only_one_process_or_thread_holds_a_pair() {
    let key = format!("bt:test-claim-{}", std::process::id());
    let held = Claim::take(&key).unwrap();
    let other = key.clone();
    assert!(std::thread::spawn(move || Claim::take(&other).is_none()).join().unwrap());
    drop(held);
    assert!(std::thread::spawn(move || Claim::take(&key).is_some()).join().unwrap());
}

#[test]
fn all_supported_transitions_read_back_over_one_channel() {
    let ambient = Mode::Ambient { level: 7, voice: true };
    for (ver, f, anc) in [
        (Version::V1, v1(), true),
        (Version::V1, Fake { functions: vec![7, 0, 1, 0x63], mode: vec![0x67, 3, 0, 1, 0, 12], ..v1() }, false),
        (Version::V2, Fake { functions: vec![7, 0, 1, 0x67, 1], mode: vec![0x67, 0x22, 1, 0, 0, 12], ..v2() }, false),
    ] {
        let w = world(&[(ver, f)]);
        let mut pair = pair(&w);
        for want in [ambient, Mode::Off, Mode::Cancel, ambient, Mode::Cancel, Mode::Off, ambient, ambient] {
            let n = sets(&w);
            let r = ask(&mut pair, Some(want));
            if !anc && want == Mode::Cancel {
                assert_eq!(r, Err(Error::Unsupported));
                assert_eq!(sets(&w), n);
            } else {
                let got = r.unwrap();
                assert_eq!((got.mode, got.confirmed), (want, true));
            }
        }
        assert_eq!(look(&w, |w| w.opened.len()), 1);
        assert!(look(&w, |w| w.sent.iter().all(|(_, p)| p[0] != 0x22)));
    }
}

#[test]
fn battery_failures_include_step_code_and_duration() {
    let w = world(&[(Version::V1, Fake { charge: vec![0, 0], ..v1() })]);
    let d = look(&w, |w| w.device.clone().unwrap());
    w.lock().unwrap().refuse = 1;
    let mut p = pair(&w);
    assert!(p.charge(&d).is_none());
    assert!(p.charge(&d).is_none());
    look(&w, |w| {
        assert!(w.notes[0].contains("step=connect error=10048"));
        assert!(w.notes[1].contains("step=recv error=0"));
        assert!(w.notes.iter().all(|n| n.contains("duration_ms=") && n.contains("asked=battery")));
    });
}

#[test]
fn report_is_cache_only_even_for_unknown_or_identical_models() {
    let w = world(&[(Version::V1, v1())]);
    let mut p = pair(&w);
    let unknown = report("bt:secret");
    assert!(unknown.contains("Protocol: unknown") && !unknown.contains("secret"));
    assert!(p.report().contains("No measurements"));
    assert_eq!(look(&w, |w| w.sent.len()), 0);
    p.run(Job::Noise {
        wanted: Some(Mode::Off),
        click: Some(Click { source: Source::Tab, at_us: now_us(), ipc_us: None }),
        asked_us: now_us(),
        done: Done(None),
    });
    let n = look(&w, |w| w.sent.len());
    let text = p.report();
    assert!(text.contains("Protocol: V1") && text.contains("0x11, 0x62") && text.contains("wanted=off") && text.contains("GET mode: off"));
    assert!(!text.contains(KEY) && !text.contains("Headphones"));
    for bad in ["AA:BB:CC:DD:EE:FF", "012345678900", "My headphones", "WH-1000XM3\nsecret"] {
        p.model = bad.into();
        p.diagnostics.recent[0].model = bad.into();
        assert!(!p.report().contains(bad));
    }
    assert_eq!(look(&w, |w| w.sent.len()), n);
    assert_eq!(sets(&w), 1);
    let mut other = pair(&w);
    other.model = "ULT WEAR".into();
    assert!(!other.report().contains("wanted=off"));
}
