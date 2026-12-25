//! What plays and how it is shown: the widgets this add-on offers now, their pictures, and what a
//! press on them does.
use crate::draw::{self, Ask, Take};
use crate::paint::{self, Button, Now, STYLES, Style};
use crate::shared::{self, Host};
use crate::stage;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

const MUSIC: &str = "music";
const LYRICS: &str = "lyrics";

static NOW: Mutex<Option<Now>> = Mutex::new(None);
/// The song that plays has no words, and the user wants no lyrics widget then.
pub static WORDLESS: AtomicBool = AtomicBool::new(false);

fn kept() -> MutexGuard<'static, Option<Now>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now() -> Option<Now> {
    kept().clone()
}

fn style_index() -> usize {
    (shared::number("MusicStyle", 1) as usize).min(STYLES.len() - 1)
}

fn style() -> Style {
    STYLES[style_index()].0
}

fn lyrics_on() -> bool {
    shared::flag("MusicLyrics", false) && !(WORDLESS.load(Ordering::Relaxed) && shared::flag("MusicLyricsHide", false))
}

fn apart() -> bool {
    shared::flag("MusicLyricsApart", false)
}

static SAID: Mutex<String> = Mutex::new(String::new());

/// The widgets there are now and the menu's entries, for BatteryHub; said when they change.
pub fn offer(host: &Host) -> bool {
    let plays = kept().is_some();
    let mut widgets = Vec::new();
    if plays || !shared::flag("MusicHideIdle", false) {
        widgets.push(r#"{"key":"music","name":"Music"}"#);
    }
    if plays && apart() && lyrics_on() {
        widgets.push(r#"{"key":"lyrics","name":"Lyrics"}"#);
    }
    let mut menu: Vec<String> = STYLES.iter().enumerate().map(|(i, s)| format!(r#"{{"command":"style {i}","name":"{}","glyph":"E8D6","on":{}}}"#, s.1, i == style_index())).collect();
    menu.push(r#"{"command":"stage","name":"Full screen","glyph":"E740"}"#.to_owned());
    let line = format!(r#"{{"widgets":[{}],"menu":[{}]}}"#, widgets.join(","), menu.join(","));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == line {
        return true;
    }
    let heard = host.say(&line);
    *said = line;
    heard
}

/// At the add-on's end: started again in the same process, it says everything anew.
pub fn over(host: &Host) {
    *kept() = None;
    stage::close();
    SAID.lock().unwrap_or_else(|e| e.into_inner()).clear();
    host.say(r#"{"widgets":[]}"#);
}

pub fn redraw(host: &Host) -> bool {
    host.say(r#"{"redraw":true}"#)
}

/// What plays now, as the player says it. An empty title: nothing does.
pub fn heard(host: &Host, mut new: Now) -> bool {
    {
        let mut kept = kept();
        new.read = Some(Instant::now());
        if let Some(old) = kept.as_ref() {
            new.flipped = if old.playing != new.playing { Some(Instant::now()) } else { old.flipped };
            new.pressed = old.pressed;
        }
        *kept = (!new.title.is_empty()).then_some(new);
    }
    offer(host) && redraw(host)
}

/// Lyrics in LRC for the song that plays; none: they are gone.
pub fn words(lrc: &str) -> Arc<Vec<(f64, String)>> {
    Arc::new(paint::with_breaks(paint::parse_lrc(lrc)))
}

/// A press on `b`: the button answers at once, the player gets the command.
pub fn press(b: Button, to: &Sender<String>) {
    let id = match b {
        Button::Previous => 0,
        Button::Next => 2,
        _ => 1,
    };
    if !matches!(b, Button::Seek(_))
        && shared::flag("MusicButtonAnimation", true)
        && let Some(n) = kept().as_mut()
    {
        n.pressed = Some((id, Instant::now()));
    }
    let _ = to.send(match b {
        Button::Previous => "previous".to_owned(),
        Button::Play => "play".to_owned(),
        Button::Next => "next".to_owned(),
        Button::Seek(share) => format!("seek {share:.4}"),
    });
}

/// The player's volume goes to `level` (0..1); none: the player only says what it is.
pub fn set_volume(level: Option<f32>, to: &Sender<String>) {
    let by = match (level, paint::volume_level()) {
        (Some(to), Some(now)) => (to - now) * 100.0,
        _ => 0.0,
    };
    let _ = to.send(format!("volume {by:.1}"));
}

/// A line from BatteryHub. Everything that is the player's goes on to it.
pub fn command(host: &Host, line: &str, to: &Sender<String>) {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    match name {
        // press <key> <view> <x> <y> <width> <scale>
        "press" => {
            let v: Vec<&str> = rest.split(' ').collect();
            let n = |i: usize| v.get(i).and_then(|t| t.parse::<f32>().ok()).unwrap_or(0.0);
            let (x, y, w, s) = (n(2) as i32, n(3) as i32, n(4) as i32, n(5).max(0.1));
            let hit = if n(1) == 0.0 { paint::strip_button(style(), x, w, s) } else { paint::button_at(style(), x, y, s) };
            if let Some(b) = hit.filter(|_| v[0] == MUSIC) {
                press(b, to);
                redraw(host);
            }
        }
        "style" => {
            if let Ok(i) = rest.trim().parse::<u32>() {
                shared::set_number("MusicStyle", i.min(STYLES.len() as u32 - 1));
                offer(host);
                redraw(host);
            }
        }
        "stage" => stage::toggle(to.clone()),
        _ => drop(to.send(line.to_owned())),
    }
}

fn shown(n: Option<Now>) -> Now {
    let mut n = n.unwrap_or_else(|| Now { title: crate::words::tr("Nothing playing"), ..Default::default() });
    if apart() || !lyrics_on() {
        n.lyrics = None;
    }
    n
}

/// What the widget says apart from the time: another track, a cover that came, another look.
fn look(n: Option<&Now>) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    (n.map(|n| (&n.title, &n.artist, n.cover.is_some(), n.lyrics.is_some())), style_index()).hash(&mut h);
    h.finish()
}

/// # Safety
/// `ask` is what BatteryHub wants drawn, `take` copies the picture before it returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_draw(ask: *const Ask, ctx: *mut c_void, take: Take) -> i32 {
    let a = unsafe { &*ask };
    let (now, light) = (now(), a.light != 0);
    let step = 1000 / shared::number("MusicFps", 60).clamp(15, 120);
    let lively = now.as_ref().is_some_and(paint::lively) || paint::volume_shown().is_some();
    match (a.key(), a.view) {
        (MUSIC, 0 | 1) => {
            let look = look(now.as_ref());
            let n = shown(now);
            // The ring's light and the bars are as smooth at 30 frames; the record and the words are not.
            let calm = style() != Style::Vinyl && (n.lyrics.is_none() || paint::lyrics_rest(&n, false).is_some());
            let next = if lively { step.min(16) } else if n.playing { if calm { step.max(33) } else { step } } else { 0 };
            let (px, w, h, areas) = if a.view == 0 {
                let (px, w) = paint::strip_picture(style(), &n, a.h, a.scale, light);
                (px, w, a.h, paint::strip_areas(style(), w, a.h, a.scale))
            } else {
                let (px, w, h) = paint::card(style(), &n, a.scale, a.room);
                (px, w, h, paint::card_areas(style(), a.scale, a.room))
            };
            let done = draw::hand(ctx, take, &px, (w, h), next, look, &areas, a.view == 1);
            draw::give_back(px);
            done
        }
        (LYRICS, 0 | 1) => {
            let Some(n) = now else { return 0 };
            let next = if n.playing { paint::lyrics_rest(&n, a.view == 1).map_or(step, |ms| ms.max(step)) } else { 0 };
            let (px, w, h) = if a.view == 0 {
                let (px, w) = paint::lyrics_strip(&n, a.h, a.scale, light);
                (px, w, a.h)
            } else {
                paint::lyrics_card(&n, a.scale)
            };
            let done = draw::hand(ctx, take, &px, (w, h), next, 0, &[], false);
            draw::give_back(px);
            done
        }
        _ => 0,
    }
}
