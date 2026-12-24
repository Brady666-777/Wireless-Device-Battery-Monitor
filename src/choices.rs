//! The dashboard's drop-down list: one look and one behaviour for everything that is chosen from a
//! list. It opens below its button, or above it where there is more room, lies over everything else
//! in the window and scrolls by itself. The wheel, a click beside it, Esc and the arrow keys work
//! as in any list.
use super::*;

/// Rows on view before the list scrolls.
const ROWS: i32 = 6;
const ROW: f32 = 31.0;
const ROW_GAP: f32 = 2.0;
/// The list's frame and the margin inside it.
const EDGE: f32 = 6.0;
/// The languages' list is a grid of flags: tiles side by side, under the first row.
const COLUMNS: i32 = 3;
const GRID_ROWS: i32 = 10;

/// The row and column of item `i` in a grid; the first item has a row to itself.
fn cell(i: usize) -> (i32, i32) {
    match i.checked_sub(1) {
        None => (0, 0),
        Some(n) => (1 + n as i32 / COLUMNS, n as i32 % COLUMNS),
    }
}

/// For the list of languages ("Windows language", then each by its own name): the code of each
/// item, for its flag. None for any other list.
fn language_codes(chosen: Chosen, items: &[(String, Option<COLORREF>)]) -> Option<Vec<Option<String>>> {
    if chosen != Chosen::Preference || items.len() < 10 {
        return None;
    }
    let known = crate::i18n::available();
    let codes: Vec<Option<String>> = items.iter().map(|(text, _)| known.iter().find(|(_, name)| name == text).map(|(code, _)| code.clone())).collect();
    (codes[0].is_none() && codes.iter().filter(|c| c.is_some()).count() >= 8).then_some(codes)
}

/// What is being chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chosen {
    Preference,
    LabSource,
    Theme,
    /// A setting of the shown mouse.
    Setting(MouseSetting),
    Tuning,
    /// What the keyboard's lighting does.
    Effect,
}

pub(super) struct Choice {
    pub(super) chosen: Chosen,
    /// Hit area of the button it belongs to.
    button: u32,
    /// Texts, with a colour sample in front where there is one.
    items: Vec<(String, Option<COLORREF>)>,
    current: Option<usize>,
    /// The row the keyboard or the pointer is on.
    pub(super) marked: usize,
    pub(super) scroll: i32,
    scroll_max: i32,
    /// The whole list as it was painted, and whether it lies above its button.
    pub(super) frame: RECT,
    pub(super) up: bool,
    /// Where the rows are on view.
    view: RECT,
    /// Not painted yet: it then starts with the current row near the middle, at a whole row.
    fresh: bool,
    /// A grid of flags: the language of each item.
    flags: Option<Vec<Option<String>>>,
}

/// Where a list `width` wide and `wanted` high opens for its button at `anchor`, in a window of
/// `w` x `h`: below, or above when only there is the room; never beyond the window's edge.
fn place(anchor: RECT, width: i32, wanted: i32, (w, h): (i32, i32), gap: i32, margin: i32) -> RECT {
    let (below, above) = (h - margin - anchor.bottom - gap, anchor.top - gap - margin);
    let up = below < wanted && above > below;
    let height = wanted.min(if up { above } else { below }).max(1);
    let left = (anchor.right - width).min(w - margin - width).max(margin);
    rect(left, if up { anchor.top - gap - height } else { anchor.bottom + gap }, width, height)
}

impl Dash {
    /// Opens the list of the button with the hit area `button`, or closes it when it is open.
    pub(super) fn open_choice(&mut self, chosen: Chosen, button: u32, items: Vec<(String, Option<COLORREF>)>, current: Option<usize>) {
        if self.choice.take().is_none_or(|open| open.button != button) && !items.is_empty() {
            let marked = current.unwrap_or(0);
            let flags = language_codes(chosen, &items);
            self.choice = Some(Choice { chosen, button, items, current, marked, scroll: 0, scroll_max: 0, frame: RECT::default(), up: false, view: RECT::default(), fresh: true, flags });
        }
        self.focus = Some(button);
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    /// Closes the open list without a choice; false when there is none.
    pub(super) fn close_choice(&mut self) -> bool {
        let closed = self.choice.take();
        if let Some(choice) = &closed {
            self.focus = Some(choice.button);
            self.hits.clear();
            self.hover = None;
            self.invalidate();
        }
        closed.is_some()
    }

    /// The wheel over an open list moves its rows. True while a list is open: nothing else moves.
    pub(super) fn wheel_choice(&mut self, at: POINT, by: i32) -> bool {
        let Some(choice) = &mut self.choice else { return false };
        let v = choice.view;
        if at.x >= v.left && at.x < v.right && at.y >= v.top && at.y < v.bottom {
            let scroll = (choice.scroll - by).clamp(0, choice.scroll_max);
            if scroll != choice.scroll {
                choice.scroll = scroll;
                self.hits.clear();
                self.hover = None;
                self.invalidate();
            }
        }
        true
    }

    /// A key while a list is open: moves the mark. Returns the row Enter takes.
    pub(super) fn choice_key(&mut self, key: u16) -> Option<usize> {
        let s = self.s;
        let choice = self.choice.as_mut()?;
        let last = choice.items.len() - 1;
        let page = ROWS as usize - 1;
        choice.marked = match VIRTUAL_KEY(key) {
            VK_RETURN | VK_SPACE => return Some(choice.marked),
            VK_UP => choice.marked.saturating_sub(1),
            VK_DOWN => (choice.marked + 1).min(last),
            VK_HOME => 0,
            VK_END => last,
            VK_PRIOR => choice.marked.saturating_sub(page),
            VK_NEXT => (choice.marked + page).min(last),
            _ => return None,
        };
        // The marked row stays in view.
        let pitch = ((ROW + ROW_GAP) * s).round() as i32;
        let row = if choice.flags.is_some() { cell(choice.marked).0 } else { choice.marked as i32 };
        let (top, height) = (row * pitch, choice.view.bottom - choice.view.top);
        choice.scroll = choice.scroll.min(top).max(top + pitch - height).clamp(0, choice.scroll_max);
        self.hover = None;
        self.invalidate();
        None
    }

    /// Draws the open list over everything. It goes when its button is not on screen any more.
    pub(super) fn draw_choice(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let Some(mut choice) = self.choice.take() else { return };
        let Some(anchor) = self.hits.rect_of(choice.button) else { return };
        let t = self.theme;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let f = self.fonts.get(px(13.0), 400, Face::Text);
        let strong = self.fonts.get(px(13.0), 600, Face::Text);
        let icons = self.fonts.get(px(12.0), 400, Face::Icons);
        let edge = px(EDGE);
        let (row_h, pitch) = (px(ROW), px(ROW + ROW_GAP));
        let grid = choice.flags.is_some();
        let count = if grid { cell(choice.items.len() - 1).0 + 1 } else { choice.items.len() as i32 };
        let shown_rows = if grid { GRID_ROWS } else { ROWS };
        let sampled = if choice.items.iter().any(|(_, sample)| sample.is_some()) { px(20.0) } else { 0 };
        let text_w = choice.items.iter().map(|(text, _)| b.measure(text, strong).cx).max().unwrap_or(0);
        let min_width = if choice.chosen == Chosen::Preference { px(160.0) } else { anchor.right - anchor.left };
        let width = if grid { COLUMNS * px(178.0) + 2 * edge } else { (text_w + sampled + px(36.0) + 2 * edge).max(min_width).max(px(124.0)) }.min(w - px(16.0));
        let wanted = shown_rows.min(count) * pitch - px(ROW_GAP) + 2 * edge;
        let list = place(anchor, width, wanted, (w, h), px(5.0), px(8.0));
        let view = RECT { left: list.left + edge, top: list.top + edge, right: list.right - edge, bottom: list.bottom - edge };
        let (view_w, view_h) = (view.right - view.left, (view.bottom - view.top).max(1));
        choice.view = view;
        (choice.frame, choice.up) = (list, list.top < anchor.top);
        choice.scroll_max = (count * pitch - px(ROW_GAP) - view_h).max(0);
        if std::mem::take(&mut choice.fresh) {
            let current = choice.current.unwrap_or(0);
            choice.scroll = ((if grid { cell(current).0 } else { current as i32 }) - shown_rows / 2) * pitch;
        }
        choice.scroll = choice.scroll.clamp(0, choice.scroll_max);
        if let Some(i) = self.hover.and_then(|id| id.checked_sub(ID_CHOICE)).filter(|i| *i < choice.items.len() as u32) {
            choice.marked = i as usize;
        }

        let (lw, lh) = ((list.right - list.left) as f32, (list.bottom - list.top) as f32);
        let (shade, depth) = if t.dark { (crate::ui::rgb(0, 0, 0), 0.33) } else { (crate::ui::rgb(0x15, 0x22, 0x37), 0.13) };
        b.shadow(list.left as f32, list.top as f32 + 8.0 * s, lw, lh, 12.0 * s, 22.0 * s, shade, depth);
        b.card(list.left as f32, list.top as f32, lw, lh, 12.0 * s, t.panel, gui::mix(t.stroke, t.text, 0.18));
        // Everything outside the rows closes the list; the window's own buttons still work.
        let buttons = [ID_MINIMIZE, ID_CLOSE].map(|id| (id, self.hits.rect_of(id)));
        self.hits.add(rect(0, 0, w, h), ID_CHOICE_SHIELD);
        for (id, button) in buttons {
            if let Some(button) = button {
                self.hits.add(button, id);
            }
        }
        if let Some(mut rows) = Buffer::new(view_w, view_h) {
            rows.clear(t.panel);
            for (i, (text, sample)) in choice.items.iter().enumerate() {
                let (row, column) = if grid { cell(i) } else { (i as i32, 0) };
                let top = row * pitch - choice.scroll;
                let cell_w = if grid && i > 0 { view_w / COLUMNS } else { view_w };
                let left = column * cell_w;
                if top + row_h <= 0 || top >= view_h {
                    continue;
                }
                let (current, marked) = (choice.current == Some(i), choice.marked == i);
                let fill = match (current, marked) {
                    (true, true) => Some(gui::mix(t.panel, t.accent, 0.17)),
                    (true, false) => Some(gui::mix(t.panel, t.accent, 0.13)),
                    (false, true) => Some(t.button),
                    _ => None,
                };
                if let Some(fill) = fill {
                    let outline = if marked { gui::mix(fill, t.accent, 0.3) } else { fill };
                    rows.card(left as f32, top as f32, cell_w as f32, row_h as f32, 7.0 * s, fill, outline);
                } else if grid && i == 0 {
                    // "Windows language" is a button over the flags.
                    rows.card(0.0, top as f32, view_w as f32, row_h as f32, 7.0 * s, t.button, t.stroke);
                }
                let mut x = left + px(9.0);
                if let Some(flags) = &choice.flags {
                    let (fw, fh) = (px(21.0), px(14.0));
                    let fy = top + (row_h - fh) / 2;
                    match &flags[i] {
                        Some(code) if crate::ui::flag_color(code, 0.5, 0.5).is_some() => {
                            for yy in 0..fh {
                                for xx in 0..fw {
                                    if let Some(c) = crate::ui::flag_color(code, (xx as f32 + 0.5) / fw as f32, (yy as f32 + 0.5) / fh as f32) {
                                        rows.fill(x + xx, fy + yy, 1, 1, COLORREF((c & 0xFF) << 16 | c & 0xFF00 | c >> 16));
                                    }
                                }
                            }
                        }
                        // Windows' language, and languages people made themselves.
                        _ => rows.text("\u{E774}", icons, t.dim, rect(x, top, fw, row_h), DT_CENTER | DT_VCENTER | DT_SINGLELINE),
                    }
                    x += fw + px(9.0);
                }
                if let Some(sample) = sample {
                    let (cx, cy) = (x as f32 + 5.5 * s, top as f32 + row_h as f32 / 2.0);
                    rows.circle(cx, cy, 6.5 * s, gui::mix(t.panel, t.text, 0.17), 1.0);
                    rows.circle(cx, cy, 5.5 * s, *sample, 1.0);
                    x += px(20.0);
                }
                let line = DT_VCENTER | DT_SINGLELINE;
                let c = if current { t.accent } else { t.text };
                let right = left + cell_w;
                rows.text(text, if current { strong } else { f }, c, rect(x, top, right - x - px(if grid { 22.0 } else { 26.0 }), row_h), DT_LEFT | DT_END_ELLIPSIS | line);
                if current {
                    rows.text("\u{E73E}", icons, c, rect(right - px(22.0), top, px(16.0), row_h), DT_CENTER | line);
                }
                let visible = RECT { left, top: top.max(0), right, bottom: (top + row_h).min(view_h) };
                self.hits.add(gui::offset(visible, view.left, view.top), ID_CHOICE + i as u32);
            }
            unsafe {
                let _ = BitBlt(b.dc, view.left, view.top, view_w, view_h, Some(rows.dc), 0, 0, SRCCOPY);
            }
        }
        self.choice = Some(choice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_opens_where_there_is_room_and_stays_in_the_window() {
        let window = (870, 660);
        let button = rect(300, 200, 130, 28);
        let below = place(button, 130, 180, window, 5, 8);
        assert_eq!((below.top, below.right, below.bottom - below.top), (233, 430, 180));
        // Near the lower edge it opens upwards, also when it is wider than its button.
        let low = rect(300, 600, 130, 28);
        let above = place(low, 200, 180, window, 5, 8);
        assert_eq!((above.bottom, above.right - above.left, above.right), (595, 200, 430));
        // With little room on both sides it takes the larger one and gets as high as that allows.
        let tight = place(rect(300, 150, 130, 28), 130, 400, (870, 320), 5, 8);
        assert!(tight.top >= 8 && tight.bottom <= 150);
        assert_eq!(place(rect(2, 100, 40, 28), 130, 100, window, 5, 8).left, 8);
        assert_eq!(place(rect(840, 100, 28, 28), 130, 100, window, 5, 8).right, 862);
    }
}
