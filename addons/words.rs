//! The add-on's own translations: `lang/<code>.txt` beside its sources, built into the DLL. The
//! same format as BatteryHub's ("English = translation", `\n` for a line break). BatteryHub asks
//! for them (`bh_addon_words`), says the language with that, and shows the add-on's texts with them.
use std::collections::HashMap;
use std::sync::RwLock;

static WORDS: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

fn parse(text: &str) -> HashMap<String, String> {
    let plain = |s: &str| s.trim().replace("\\n", "\n");
    text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(" = ")).map(|(k, v)| (plain(k), plain(v))).collect()
}

/// `english` in BatteryHub's language.
pub fn tr(english: &str) -> String {
    WORDS.read().ok().and_then(|w| w.as_ref()?.get(english).cloned()).unwrap_or_else(|| english.to_owned())
}

#[allow(dead_code)]
pub fn trf(english: &str, args: &[(&str, &str)]) -> String {
    args.iter().fold(tr(english), |t, (k, v)| t.replace(&format!("{{{k}}}"), v))
}

/// Marks a text that is translated where it is shown.
#[allow(dead_code)]
pub const fn n_(english: &'static str) -> &'static str {
    english
}

/// `x` with `digits` decimals and the language's separator.
#[allow(dead_code)]
pub fn decimal(x: f64, digits: usize) -> String {
    let comma = WORDS.read().ok().and_then(|w| w.as_ref()?.get("@decimal").cloned());
    let text = format!("{x:.digits$}");
    comma.map_or(text.clone(), |c| text.replace('.', &c))
}

/// # Safety
/// `code` points at `len` bytes, `buf` has room for `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_words(code: *const u8, len: usize, buf: *mut u8, cap: usize) -> usize {
    let code = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(code, len) }).into_owned();
    let text = crate::lang::ALL.iter().find(|l| l.0.eq_ignore_ascii_case(&code)).map_or("", |l| l.1);
    if let Ok(mut w) = WORDS.write() {
        *w = Some(parse(text));
    }
    // Only whole: BatteryHub asks again with the room it takes.
    if text.len() <= cap {
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), buf, text.len()) };
    }
    text.len()
}
