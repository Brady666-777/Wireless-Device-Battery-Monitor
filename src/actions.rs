//! What a key can be made to do: the groups of the catalog, the names of the functions, the search
//! and where everything stands. Only functions the keyboard takes are offered (`wave::offered`);
//! there is nothing here for looks.
use super::keys::{FN, TRANSPARENT, legend, name};
use super::wave75::{self as wave, Via};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Basic,
    Nav,
    Pad,
    Media,
    Layers,
    Lighting,
    Special,
    /// What only this keyboard has.
    Own,
}

const GROUPS: [Group; 8] = [Group::Basic, Group::Nav, Group::Pad, Group::Media, Group::Layers, Group::Lighting, Group::Special, Group::Own];

impl Group {
    pub(super) fn title(self) -> String {
        match self {
            Group::Basic => tr("Basic"),
            Group::Nav => tr("Fn & Nav"),
            Group::Pad => tr("Numpad"),
            Group::Media => tr("Media"),
            Group::Layers => tr("Layers"),
            Group::Lighting => tr("Lighting"),
            Group::Special => tr("Special"),
            Group::Own => "Wave 75".into(),
        }
    }
}

/// The usual keys as they stand on a keyboard, with their widths. Fn is there when the keyboard's
/// own Fn key leads to a layer.
const BASIC: [&[(u16, f32)]; 5] = [
    &[(41, 1.0), (53, 1.0), (30, 1.0), (31, 1.0), (32, 1.0), (33, 1.0), (34, 1.0), (35, 1.0), (36, 1.0), (37, 1.0), (38, 1.0), (39, 1.0), (45, 1.0), (46, 1.0), (42, 2.0)],
    &[(43, 1.5), (20, 1.0), (26, 1.0), (8, 1.0), (21, 1.0), (23, 1.0), (28, 1.0), (24, 1.0), (12, 1.0), (18, 1.0), (19, 1.0), (47, 1.0), (48, 1.0), (49, 1.5), (76, 1.0)],
    &[(57, 1.75), (4, 1.0), (22, 1.0), (7, 1.0), (9, 1.0), (10, 1.0), (11, 1.0), (13, 1.0), (14, 1.0), (15, 1.0), (51, 1.0), (52, 1.0), (40, 2.25), (74, 1.0)],
    &[(225, 2.25), (29, 1.0), (27, 1.0), (6, 1.0), (25, 1.0), (5, 1.0), (17, 1.0), (16, 1.0), (54, 1.0), (55, 1.0), (56, 1.0), (229, 1.75), (82, 1.0), (77, 1.0)],
    &[(224, 1.25), (227, 1.25), (226, 1.25), (44, 6.25), (230, 1.0), (FN, 1.0), (228, 1.0), (80, 1.0), (81, 1.0), (79, 1.0)],
];
/// F1 to F12, F13 to F24, the keys around the arrows and the arrows.
const F_KEYS: [u16; 24] = [58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115];
const NAV_KEYS: [u16; 13] = [70, 71, 72, 73, 76, 74, 77, 75, 78, 82, 80, 81, 79];
/// Column, row, width and height on the number pad.
const PAD: [(u16, i32, i32, i32, i32); 17] = [
    (83, 0, 0, 1, 1), (84, 1, 0, 1, 1), (85, 2, 0, 1, 1), (86, 3, 0, 1, 1), (95, 0, 1, 1, 1), (96, 1, 1, 1, 1), (97, 2, 1, 1, 1), (87, 3, 1, 1, 2), (92, 0, 2, 1, 1),
    (93, 1, 2, 1, 1), (94, 2, 2, 1, 1), (89, 0, 3, 1, 1), (90, 1, 3, 1, 1), (91, 2, 3, 1, 1), (88, 3, 3, 1, 2), (98, 0, 4, 2, 1), (99, 2, 4, 1, 1),
];
const MEDIA: [(u16, &str); 15] = [
    (0xAC, n_("Previous track")), (0xAE, n_("Play / pause")), (0xAB, n_("Next track")), (0xAD, n_("Stop")), (0xA8, n_("Mute")), (0xAA, n_("Volume down")),
    (0xA9, n_("Volume up")), (0xBE, n_("Brightness down")), (0xBD, n_("Brightness up")), (0xAF, n_("Media player")), (0xB2, n_("Calculator")),
    (0xB6, n_("Browser back")), (0xB7, n_("Browser forward")), (0xB9, n_("Refresh")), (0xB5, n_("Home page")),
];
const LIGHTING: [(u16, &str); 11] = [
    (0x7820, n_("Lighting on / off")), (0x7821, n_("Next effect")), (0x7822, n_("Previous effect")), (0x7827, n_("Brightness up")), (0x7828, n_("Brightness down")),
    (0x7829, n_("Faster")), (0x782A, n_("Slower")), (0x7823, n_("Hue +")), (0x7824, n_("Hue −")), (0x7825, n_("Saturation +")), (0x7826, n_("Saturation −")),
];
const SPECIAL: [(u16, &str); 15] = [
    (0, n_("Disable")), (TRANSPARENT, n_("As in the layer below")), (0x0A16, n_("Screenshot")), (0x080F, n_("Lock screen")), (0xA6, n_("Sleep")), (0x0106, n_("Copy")),
    (0x0119, n_("Paste")), (0x011B, n_("Cut")), (0x0104, n_("Select all")), (0x011D, n_("Undo")), (0x011C, n_("Redo")), (0xD1, n_("Left click")),
    (0xD2, n_("Right click")), (0xD9, n_("Wheel up")), (0xDA, n_("Wheel down")),
];
/// The logo's own codes do what the codes for the keys' lighting do, in this order.
const LOGO: std::ops::RangeInclusive<u16> = 0x7E09..=0x7E13;
const LOGO_AS: [u16; 11] = [0x7820, 0x7821, 0x7822, 0x7823, 0x7824, 0x7825, 0x7826, 0x7827, 0x7828, 0x7829, 0x782A];

/// Kinds of layer keys: what "MO 1", "TG 1" and so on mean.
const FOR_LAYER: [(u16, &str); 4] =
    [(0x5220, n_("Hold for {layer}")), (0x5260, n_("Toggle {layer}")), (0x5280, n_("{layer} for one key")), (0x52C0, n_("Hold or tap: {layer}"))];
const TO_LAYER: [(u16, &str); 2] = [(0x5200, n_("Switch to {layer}")), (0x5240, n_("{layer} by default"))];

/// What the keyboard on view takes, in the layer on view.
pub(super) struct Offer<'a> {
    pub via: &'a Via,
    /// The layer its Fn key leads to.
    pub held: Option<u8>,
}

impl Offer<'_> {
    /// Base, Fn, or the number.
    pub(super) fn layer_name(&self, n: u8) -> String {
        match n {
            0 => tr("Base"),
            n if self.held == Some(n) => "Fn".into(),
            n => format!("{} {n}", tr("Layer")),
        }
    }

    pub(super) fn groups(&self) -> Vec<Group> {
        GROUPS.into_iter().filter(|group| !self.codes(*group).is_empty()).collect()
    }

    /// The functions of a group in the order of the catalog.
    pub(super) fn codes(&self, group: Group) -> Vec<u16> {
        let layers = u16::from(self.via.layers);
        let codes: Vec<u16> = match group {
            Group::Basic => BASIC.iter().flat_map(|row| row.iter()).filter_map(|(code, _)| self.real(*code)).collect(),
            Group::Nav => F_KEYS.into_iter().chain(NAV_KEYS).collect(),
            Group::Pad => PAD.iter().map(|key| key.0).collect(),
            Group::Media => MEDIA.iter().map(|(code, _)| *code).collect(),
            Group::Layers if layers < 2 => Vec::new(),
            Group::Layers => {
                let held = (1..layers).flat_map(|n| FOR_LAYER.iter().map(move |(kind, _)| kind | n));
                held.chain(TO_LAYER.iter().flat_map(|(kind, _)| (0..layers).map(move |n| kind | n))).collect()
            }
            Group::Lighting => LIGHTING.iter().map(|(code, _)| *code).collect(),
            // Nothing lies below the first layer.
            Group::Special => SPECIAL.iter().map(|(code, _)| *code).chain([101, 231]).filter(|code| *code != TRANSPARENT || self.via.layer > 0).collect(),
            Group::Own => (0x7E00..=0x7E07).chain(LOGO).collect(),
        };
        codes.into_iter().filter(|code| wave::offered(*code, self.via)).collect()
    }

    /// The code behind a key of the catalog: Fn means this keyboard's Fn layer.
    fn real(&self, code: u16) -> Option<u16> {
        if code == FN { self.held.map(|n| 0x5220 | u16::from(n)) } else { Some(code) }
    }

    /// The function's name in the user's language; keys have the names that stand on them.
    pub(super) fn label(&self, code: u16) -> String {
        if let Some((_, text)) = MEDIA.iter().chain(&LIGHTING).chain(&SPECIAL).find(|(c, _)| *c == code) {
            return tr(text);
        }
        if let Some((_, text)) = FOR_LAYER.iter().chain(&TO_LAYER).find(|(kind, _)| code & 0xFFE0 == *kind) {
            return trf(text, &[("layer", &self.layer_name((code & 0x1F) as u8))]);
        }
        if LOGO.contains(&code) {
            return format!("{} \u{B7} {}", tr("Logo"), self.label(LOGO_AS[usize::from(code - LOGO.start())]));
        }
        match code {
            0x7E01..=0x7E03 => format!("Bluetooth {}", code - 0x7E00),
            0x7E05 => tr("Battery level"),
            0x7E06 => tr("Windows key lock"),
            0x7E07 => "NKRO / 6KRO".into(),
            _ => name(code),
        }
    }

    /// Functions whose name, sign or group has `query` in it, the best ones first.
    pub(super) fn find(&self, query: &str) -> Vec<u16> {
        let query = query.trim().to_lowercase();
        let mut found: Vec<(usize, u16)> = Vec::new();
        for group in self.groups() {
            let title = group.title().to_lowercase();
            for code in self.codes(group) {
                if found.iter().any(|(_, known)| *known == code) {
                    continue;
                }
                let english = MEDIA.iter().chain(&LIGHTING).chain(&SPECIAL).find(|(c, _)| *c == code).map_or("", |(_, text)| text);
                let names = [self.label(code), legend(code).text, english.to_string()].map(|text| text.to_lowercase());
                let rank = if names.contains(&query) {
                    0
                } else if names.iter().any(|text| text.starts_with(&query)) {
                    1
                } else if names.iter().any(|text| text.contains(&query)) {
                    2
                } else if title.starts_with(&query) {
                    3
                } else {
                    continue;
                };
                found.push((rank, code));
            }
        }
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, code)| code).collect()
    }
}

/// The group a key's function is shown in first.
pub(super) fn group_of(code: u16) -> Group {
    if BASIC.iter().any(|row| row.iter().any(|(c, _)| *c == code && code != FN)) {
        Group::Basic
    } else if F_KEYS.contains(&code) || NAV_KEYS.contains(&code) {
        Group::Nav
    } else if PAD.iter().any(|key| key.0 == code) {
        Group::Pad
    } else if MEDIA.iter().any(|(c, _)| *c == code) {
        Group::Media
    } else if (0x5200..=0x52DF).contains(&code) {
        Group::Layers
    } else if LIGHTING.iter().any(|(c, _)| *c == code) {
        Group::Lighting
    } else if (0x7E00..=0x7E3F).contains(&code) {
        Group::Own
    } else {
        // A key that does nothing, or what the layer below has: the usual keys are nearest.
        if SPECIAL.iter().any(|(c, _)| *c == code && *c > TRANSPARENT) || matches!(code, 101 | 231) { Group::Special } else { Group::Basic }
    }
}

/// Rows on view in the catalog, and how many results a search shows.
const ROWS: i32 = 5;
pub(super) const FOUND: usize = 4 * ROWS as usize;

/// Height of the catalog's functions for rows `lane` high and `gap` apart.
pub(super) fn height(codes: usize, group: Option<Group>, lane: i32, gap: i32) -> i32 {
    let usual = ROWS * (lane + gap) - gap;
    let tiles = matches!(group, Some(Group::Media | Group::Layers | Group::Lighting | Group::Special | Group::Own));
    let rows = (codes as i32 + 3) / 4;
    if tiles && rows > ROWS { rows * (lane + gap) - gap } else { usual }
}

/// Where the functions stand in `width` px; `group` is none for the results of a search.
pub(super) fn places(offer: &Offer, group: Option<Group>, codes: &[u16], width: i32, lane: i32, gap: i32) -> Vec<(u16, RECT)> {
    let row = |r: i32| r * (lane + gap);
    // A cell of `span` of `columns` columns from `column` on: gaps stay equal after rounding.
    let cell = |column: i32, span: i32, columns: i32, y: i32, h: i32, width: i32| {
        let at = |c: i32| (c * (width + gap) + columns / 2) / columns;
        RECT { left: at(column), top: y, right: at(column + span) - gap, bottom: y + h }
    };
    match group {
        Some(Group::Basic) => BASIC
            .iter()
            .enumerate()
            .flat_map(|(r, keys)| {
                let mut x = 0.0;
                keys.iter().filter_map(move |(code, w)| {
                    let from = x;
                    x += w;
                    let quarters = |u: f32| (u * 4.0).round() as i32;
                    offer.real(*code).map(|code| (code, cell(quarters(from), quarters(*w), 64, row(r as i32), lane, width)))
                })
            })
            .collect(),
        Some(Group::Nav) => {
            let f = F_KEYS.iter().enumerate().map(|(i, code)| (*code, cell(i as i32 % 12, 1, 12, row(i as i32 / 12), lane, width)));
            let nav = NAV_KEYS.iter().enumerate().map(|(i, code)| {
                let i = i as i32;
                let (r, column, span) = match i {
                    0..=5 => (2, i * 4, 4),
                    6..=8 => (3, (i - 6) * 4, 4),
                    _ => (3, 12 + (i - 9) * 3, 3),
                };
                (*code, cell(column, span, 24, row(r) + 2 * gap, lane, width))
            });
            f.chain(nav).collect()
        }
        Some(Group::Pad) => {
            let pad = width * 290 / 690;
            PAD.iter()
                .map(|&(code, x, y, w, h)| (code, gui::offset(cell(x, w, 4, row(y), h * (lane + gap) - gap, pad), (width - pad) / 2, 0)))
                .collect()
        }
        _ => {
            let rows = ((codes.len() as i32 + 3) / 4).max(1);
            // Few functions get higher tiles and fill the same height; results of a search do not.
            let tile = if group.is_some() && rows <= ROWS { (ROWS * (lane + gap)) / rows.max(3) - gap } else { lane };
            codes.iter().enumerate().map(|(i, code)| (*code, cell(i as i32 % 4, 1, 4, i as i32 / 4 * (tile + gap), tile, width))).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn via(layers: u8, layer: u8, version: u16) -> Via {
        Via { version, layers, layer, keys: Some([4; wave::SLOTS]), lights: [None, None] }
    }

    #[test]
    fn only_what_the_keyboard_takes_is_offered() {
        let all = via(4, 1, 12);
        let offer = Offer { via: &all, held: Some(1) };
        assert_eq!(offer.groups(), GROUPS);
        let mut seen = HashSet::new();
        for group in offer.groups() {
            for code in offer.codes(group) {
                assert!(wave::offered(code, &all), "{code:04X}");
                assert!(!offer.label(code).is_empty() && (!legend(code).text.is_empty() || code == 0), "{code:04X}");
                assert_ne!(offer.label(code), format!("{code:04X}"), "a function without a name");
                seen.insert(code);
            }
        }
        // The design's examples, and nothing for what this keyboard cannot tell: its macros.
        for code in [95, 0xA9, 0x5221, 0x5202, 0x7820, 0x0106, 0x7E05] {
            assert!(seen.contains(&code), "{code:04X}");
        }
        assert!(!seen.iter().any(|code| (0x7700..=0x777F).contains(code) || *code == 0x7C00));
        // One layer: nothing to switch to. Newer firmware has other codes for the lighting.
        let single = via(1, 0, 13);
        let offer = Offer { via: &single, held: None };
        assert!(!offer.groups().contains(&Group::Layers) && !offer.groups().contains(&Group::Lighting));
        assert!(!offer.codes(Group::Special).contains(&TRANSPARENT), "nothing lies below the first layer");
        assert!(!offer.codes(Group::Basic).iter().any(|code| *code == FN || *code >= 0x5200), "no Fn layer, no Fn key");
    }

    #[test]
    fn layer_keys_name_their_layer() {
        let four = via(4, 0, 12);
        let offer = Offer { via: &four, held: Some(1) };
        assert_eq!(offer.codes(Group::Layers).len(), 3 * 4 + 2 * 4);
        assert_eq!(offer.codes(Group::Layers)[..5], [0x5221, 0x5261, 0x5281, 0x52C1, 0x5222]);
        assert_eq!(offer.label(0x5221), trf("Hold for {layer}", &[("layer", "Fn")]));
        assert_eq!(offer.label(0x5200), trf("Switch to {layer}", &[("layer", &tr("Base"))]));
        assert!(offer.label(0x5263).contains('3'));
        assert_eq!((group_of(0x5221), group_of(95), group_of(0xA9), group_of(9), group_of(0), group_of(1), group_of(0x7E05)), (Group::Layers, Group::Pad, Group::Media, Group::Basic, Group::Basic, Group::Basic, Group::Own));
    }

    #[test]
    fn search_finds_names_signs_and_groups() {
        let four = via(4, 0, 12);
        let offer = Offer { via: &four, held: Some(1) };
        assert_eq!(offer.find("volume up")[0], 0xA9);
        assert_eq!(offer.find("  VOLUME "), [0xAA, 0xA9]);
        assert_eq!(offer.find(",")[0], 54);
        assert_eq!(offer.find("comma"), [54]);
        assert_eq!(offer.find("/")[..2], [56, 84]);
        assert_eq!(offer.find("7")[..2], [36, 95]);
        assert_eq!(offer.find("numpad 7"), [95]);
        assert_eq!(offer.find("f13"), [104]);
        assert_eq!(offer.find("mo 1"), [0x5221]);
        assert!(offer.find("numpad").len() >= 16);
        assert!(offer.find("nothing like this").is_empty());
        let found = offer.find("e");
        assert_eq!(found.iter().collect::<HashSet<_>>().len(), found.len(), "everything once");
    }

    #[test]
    fn functions_stand_apart_and_inside_the_catalog() {
        for layers in [2, 4, 6] {
            let keyboard = via(layers, 1, 12);
            let offer = Offer { via: &keyboard, held: Some(1) };
            for s in [0.7_f32, 0.85, 1.0, 1.5] {
                let (width, lane, gap) = ((690.0 * s) as i32, (34.0 * s) as i32, (5.0 * s) as i32);
                for group in offer.groups().into_iter().map(Some).chain([None]) {
                    let codes = group.map_or_else(|| offer.find("a")[..FOUND.min(offer.find("a").len())].to_vec(), |group| offer.codes(group));
                    let places = places(&offer, group, &codes, width, lane, gap);
                    assert_eq!(places.iter().map(|(code, _)| *code).collect::<Vec<_>>(), codes, "{group:?}: what is named is drawn");
                    let bottom = height(codes.len(), group, lane, gap);
                    for (i, (_, a)) in places.iter().enumerate() {
                        assert!(a.left >= 0 && a.right <= width && a.top >= 0 && a.bottom <= bottom && a.right - a.left > gap && a.bottom - a.top >= lane, "{group:?} at {s}: {a:?} in {bottom}");
                        for (_, b) in &places[i + 1..] {
                            assert!(a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top, "{group:?} at {s}: {a:?} {b:?}");
                        }
                    }
                    if layers <= 4 {
                        assert_eq!(bottom, ROWS * (lane + gap) - gap, "every group is as high as the others");
                    }
                }
            }
        }
        // The usual keys fill the width, as on a keyboard.
        let keyboard = via(2, 0, 12);
        let offer = Offer { via: &keyboard, held: Some(1) };
        let basic = places(&offer, Some(Group::Basic), &offer.codes(Group::Basic), 690, 34, 5);
        for top in (0..5).map(|r| r * 39) {
            let row: Vec<_> = basic.iter().filter(|(_, r)| r.top == top).collect();
            assert_eq!((row[0].1.left, row.last().unwrap().1.right), (0, 690));
        }
    }
}
