//! The devices at the top of the dashboard: a tile each, with the charge, how long it still lasts
//! and the last 24 hours. The tiles fill whole rows; from the third row on they scroll by
//! themselves, without moving the rest of the window. A right click (or the menu key) opens what
//! can be done with a device.
use std::collections::HashMap;

use super::*;

const DAY: u64 = 24 * 3600;
/// The small chart spans at least this many percent, so that a few percent do not look like a fall.
const MIN_SPAN: u8 = 10;
/// Rows on view before the tiles scroll.
const VISIBLE_ROWS: i32 = 2;
pub(super) const TIMER_SCROLL: usize = 7;
const SHIFT_MS: f32 = 155.0;
const LAND_MS: f32 = 120.0;

struct TileDrag {
    key: String,
    start: POINT,
    at: POINT,
    grab: POINT,
    moving: bool,
    locked: bool,
}

/// Slot coordinates stay fixed while the cards move. The preview and the
/// actual drop both use these slots, including the gaps between them.
fn slot_at(tiles: &[RECT], view: RECT, scroll: i32, p: POINT) -> Option<usize> {
    if p.x < view.left || p.x >= view.right || p.y < view.top || p.y >= view.bottom {
        return None;
    }
    let (x, y) = (p.x - view.left, p.y - view.top + scroll);
    tiles.iter().enumerate().min_by_key(|(_, r)| {
        let dx = x - x.clamp(r.left, r.right);
        let dy = y - y.clamp(r.top, r.bottom);
        (dy.abs(), dx.abs())
    }).map(|(i, _)| i)
}

fn preview_slot(i: usize, from: usize, to: usize) -> usize {
    match i {
        _ if i == from => to,
        _ if from < i && i <= to => i - 1,
        _ if to <= i && i < from => i + 1,
        _ => i,
    }
}

fn between(a: RECT, b: RECT, t: f32) -> RECT {
    let mix = |x: i32, y: i32| x + ((y - x) as f32 * t).round() as i32;
    RECT { left: mix(a.left, b.left), top: mix(a.top, b.top), right: mix(a.right, b.right), bottom: mix(a.bottom, b.bottom) }
}

/// A neighbouring card crossing a row boundary leaves at one edge and
/// enters at the other instead of travelling diagonally over the whole grid.
fn slide_rects(tiles: &[RECT], w: i32, position: f32) -> (RECT, Option<RECT>) {
    let position = position.clamp(0.0, (tiles.len() - 1) as f32);
    let (a, b) = (tiles[position.floor() as usize], tiles[position.ceil() as usize]);
    let t = position.fract();
    if a.top == b.top {
        return (between(a, b, t), None);
    }
    let exit = gui::offset(a, w - a.left, 0);
    let enter = gui::offset(b, -b.right, 0);
    (between(a, exit, t), Some(between(enter, b, t)))
}

struct FloatingTile {
    key: String,
    /// Full strip coordinates, independent of scrolling.
    from: RECT,
    landing: Tween,
}

#[derive(Debug, PartialEq)]
pub(super) enum TileDrop {
    Select(usize),
    Move(String, String),
    Cancel,
}

/// What the tiles take from the history file.
#[derive(Default)]
struct Day {
    points: Vec<Point>,
    stats: Stats,
}

/// State of the tiles between two paintings.
#[derive(Default)]
pub(super) struct Strip {
    days: HashMap<String, Day>,
    /// The device of each tile and whether its name was cut, as painted: a click belongs to what
    /// was on screen, also when the list changed since.
    painted: Vec<(String, bool)>,
    slots: Vec<RECT>,
    drag: Option<TileDrag>,
    shifts: HashMap<String, Tween>,
    floating: Option<FloatingTile>,
    sliding: bool,
    canceled: bool,
    pub(super) scroll: i32,
    scroll_max: i32,
    /// Where the tiles are in the window, and their height (it is part of the window's height).
    view: RECT,
    pub(super) height: i32,
    /// Scroll to the selected tile with the next painting.
    show_selected: bool,
    buffer: Option<Buffer>,
}

impl Strip {
    fn moving(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moving && !d.locked)
    }

    pub(super) fn moving_tiles(&self) -> bool {
        self.moving() || self.floating.is_some() || !self.shifts.is_empty()
    }

    pub(super) fn sliding(&self) -> bool {
        self.sliding
    }
}

/// The tiles of `count` devices in a strip `w` px wide, from (0, 0).
pub(super) struct Grid {
    tiles: Vec<RECT>,
    compact: bool,
    /// Height on view, and of all rows.
    pub(super) view: i32,
    height: i32,
}

pub(super) fn grid(count: usize, w: i32, s: f32) -> Grid {
    if count == 0 || w <= 0 {
        return Grid { tiles: Vec::new(), compact: true, view: 0, height: 0 };
    }
    let px = |v: f32| (v * s).round() as i32;
    let width = w as f32 / s;
    let min_width = if width < 480.0 { 122.0 } else { 145.0 };
    let gap = (width * 0.0122).clamp(8.0, 12.0);
    let capacity = (((width + gap) / (min_width + gap)) as usize).max(1);
    // The devices are spread evenly, the longer rows first; every row fills the width.
    let rows = count.div_ceil(capacity);
    let (short, longer) = (count / rows, count % rows);
    let longest = short + usize::from(longer > 0);
    let compact = rows > 1 || longest > 4 || width / (longest as f32) < 176.0;
    let gap = px(if compact { gap } else { (width * 0.0164).clamp(8.0, 16.0) });
    let row_height = px(match (rows > 1, compact) {
        (true, _) => 130.0,
        (_, true) => 146.6,
        _ => 165.0,
    });
    let mut tiles = Vec::with_capacity(count);
    for row in 0..rows as i32 {
        let across = if (row as usize) < longer { longest } else { short } as i32;
        for i in 0..across {
            let x = |i: i32| i * (w + gap) / across;
            let top = row * (row_height + gap);
            tiles.push(RECT { left: x(i), top, right: x(i + 1) - gap, bottom: top + row_height });
        }
    }
    let rows = rows as i32;
    let height = |rows: i32| rows * row_height + (rows - 1) * gap;
    Grid { tiles, compact, view: height(rows.min(VISIBLE_ROWS)), height: height(rows) }
}

/// The window `r` made `by` px taller for another height of the tiles: it stays where it is, as
/// far as the screen's work area allows.
pub(super) fn grown_window(r: RECT, by: i32, work: RECT) -> RECT {
    let height = (r.bottom - r.top + by).min(work.bottom - work.top);
    let top = r.top.min(work.bottom - height).max(work.top);
    RECT { top, bottom: top + height, ..r }
}

/// The charge as the tile shows it: a dash when the device has not said, 0% when it said so.
pub(super) fn charge_text(d: &DeviceStatus) -> String {
    if d.percent < 0 && d.level_text.is_empty() { "\u{2014}".into() } else { d.level() }
}

/// The line under the name: the time left, or the state that takes its place.
fn state_line(d: &DeviceStatus, st: Option<&Stats>) -> String {
    let on_battery = d.has_live_state() && !d.shows_full() && !d.charging && !d.is_charging_estimated();
    match st.filter(|_| on_battery).and_then(|st| st.time_left(d.percent, false)) {
        Some((hours, _)) => trf("{time} left", &[("time", &fmt_hours(hours))]),
        None => tr(state_label(d)),
    }
}

/// The last 24 hours in `area`, from the lowest to the highest level measured in them. Times
/// without readings stay open.
fn draw_day(b: &mut Buffer, area: RECT, points: &[Point], now: u64, width: f32, c: COLORREF, glow: f32) {
    let from = now.saturating_sub(DAY);
    let stretches = history::segments(points, from, now);
    let levels = || stretches.iter().flatten().map(|p| p.level);
    let (Some(low), Some(high)) = (levels().min(), levels().max()) else { return };
    let (w, h) = ((area.right - area.left) as f32, (area.bottom - area.top) as f32);
    let top = area.top as f32 + h * 0.08;
    let x = |t: u64| area.left as f32 + w * (t.saturating_sub(from) as f32 / DAY as f32).min(1.0);
    let y = |level: u8| top + h * 0.73 * f32::from(high - level) / f32::from((high - low).max(MIN_SPAN));
    for stretch in &stretches {
        let line = smoothed(charts::turns(stretch).iter().map(|p| (x(p.t), y(p.level))).collect());
        b.area(&line, top, area.bottom as f32, c, 0.23);
        charts::signal(b, &line, width, c, 1.0, glow);
    }
}

/// Whole percents make stairs: the corners are cut a few times (Chaikin), the ends stay.
fn smoothed(mut line: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    for _ in 0..3 {
        if line.len() < 3 {
            break;
        }
        let mut next = vec![line[0]];
        for p in line.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            next.push((ax + (bx - ax) * 0.25, ay + (by - ay) * 0.25));
            next.push((ax + (bx - ax) * 0.75, ay + (by - ay) * 0.75));
        }
        next.push(line[line.len() - 1]);
        line = next;
    }
    line
}

impl Dash {
    /// Takes the history of every device for its tile.
    pub(super) fn load_days(&mut self, h: &history::History) {
        let from = history::now_secs().saturating_sub(DAY);
        self.strip.days = self
            .devices
            .iter()
            .map(|(s, _)| {
                let mut points = h.series(&s.key);
                let stats = stats::compute(&points, None);
                // The last reading before the day is the level the day starts with.
                points.drain(..points.partition_point(|p| p.t < from).saturating_sub(1));
                (s.key.clone(), Day { points, stats })
            })
            .collect();
    }

    /// A device came whose history was not read yet.
    pub(super) fn misses_a_day(&self) -> bool {
        self.devices.iter().any(|(s, _)| !self.strip.days.contains_key(&s.key))
    }

    /// Scrolls to the selected device with the next painting.
    pub(super) fn show_selected_tile(&mut self) {
        self.strip.show_selected = true;
    }

    /// The device whose tile was painted with the hit area `id`.
    pub(super) fn device_at(&self, id: u32) -> Option<usize> {
        let (key, _) = self.strip.painted.get(id.checked_sub(ID_DEVICE)? as usize)?;
        self.devices.iter().position(|(s, _)| s.key == *key)
    }

    pub(super) fn start_tile(&mut self, x: i32, y: i32) -> bool {
        self.strip.canceled = false;
        if self.settings_open || self.choice.is_some() {
            return false;
        }
        let Some(id) = self.hits.at(x, y).filter(|id| (ID_DEVICE..ID_SESSION_ROW).contains(id)) else { return false };
        let (Some(i), Some(r)) = (self.device_at(id), self.strip.slots.get((id - ID_DEVICE) as usize)) else { return false };
        let at = POINT { x, y };
        self.strip.drag = Some(TileDrag {
            key: self.devices[i].0.key.clone(),
            start: at,
            at,
            grab: POINT { x: x - self.strip.view.left - r.left, y: y - self.strip.view.top + self.strip.scroll - r.top },
            moving: false,
            locked: self.devices.len() < 2 || (!self.hwnd.0.is_null() && crate::util::reg_get_dword(SETTINGS_KEY, "LockDeviceOrder").unwrap_or(0) != 0),
        });
        true
    }

    pub(super) fn move_tile(&mut self, x: i32, y: i32) -> bool {
        let threshold = self.px(5.0).max(1);
        let Some(drag) = &mut self.strip.drag else { return false };
        drag.at = POINT { x, y };
        if !drag.moving {
            if (x - drag.start.x).abs().max((y - drag.start.y).abs()) < threshold {
                return true;
            }
            drag.moving = true;
            if !drag.locked {
                self.strip.floating = None;
                self.strip.shifts = self.strip.painted.iter().enumerate()
                    .map(|(i, (key, _))| (key.clone(), Tween::new(i as f32))).collect();
            }
            if !drag.locked && !self.hwnd.0.is_null() && self.strip.scroll_max > 0 {
                unsafe { let _ = SetTimer(Some(self.hwnd), TIMER_SCROLL, 40, None); }
            }
            self.release_press();
            self.hover = None;
            self.mouse = None;
        } else if !drag.locked && !self.hwnd.0.is_null() {
            // Only the strip changed. Leave the charts and settings in the base buffer.
            unsafe { let _ = InvalidateRect(Some(self.hwnd), Some(&self.strip.view), false); }
            return true;
        }
        self.invalidate();
        true
    }

    pub(super) fn scroll_dragged_tile(&mut self) {
        let Some(drag) = &self.strip.drag else { return };
        let (v, p) = (self.strip.view, drag.at);
        if p.x < v.left || p.x >= v.right || p.y < v.top || p.y >= v.bottom {
            return;
        }
        let edge = self.px(22.0);
        let direction = i32::from(p.y >= v.bottom - edge) - i32::from(p.y < v.top + edge);
        self.scroll_devices(self.strip.scroll + direction * self.px(14.0));
    }

    fn take_tile_drag(&mut self) -> Option<TileDrag> {
        let drag = self.strip.drag.take()?;
        if !self.hwnd.0.is_null() {
            unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_SCROLL); }
        }
        self.invalidate();
        Some(drag)
    }

    pub(super) fn cancel_tile(&mut self) -> bool {
        if self.take_tile_drag().is_none() {
            return false;
        }
        self.strip.canceled = true;
        self.release_press();
        true
    }

    pub(super) fn drop_tile(&mut self, x: i32, y: i32) -> Option<TileDrop> {
        if std::mem::take(&mut self.strip.canceled) && self.activated.is_none() {
            return Some(TileDrop::Cancel);
        }
        self.move_tile(x, y);
        let drag = self.take_tile_drag()?;
        if !drag.moving {
            let selected = self.hits.at(x, y).and_then(|id| self.device_at(id)).filter(|&i| self.devices[i].0.key == drag.key);
            return Some(selected.map_or(TileDrop::Cancel, TileDrop::Select));
        }
        let at = slot_at(&self.strip.slots, self.strip.view, self.strip.scroll, drag.at);
        let target = at.and_then(|i| self.strip.painted.get(i));
        Some(if !drag.locked && let Some((key, _)) = target && key != &drag.key
            && self.devices.iter().any(|(s, _)| s.key == drag.key) && self.devices.iter().any(|(s, _)| s.key == *key) {
            TileDrop::Move(drag.key, key.clone())
        } else {
            TileDrop::Cancel
        })
    }

    /// The tray has saved the move. Its broadcast arrives asynchronously.
    /// Don't briefly animate back or apply the move twice if it arrived already.
    pub(super) fn accepted_tile_move(&mut self, from: &str, to: &str) {
        if !self.devices.iter().map(|(s, _)| &s.key).eq(self.strip.painted.iter().map(|(key, _)| key)) {
            return;
        }
        let index = |key: &str| self.devices.iter().position(|(s, _)| s.key == key);
        if let (Some(i), Some(j)) = (index(from), index(to)) {
            let device = self.devices.remove(i);
            self.devices.insert(j, device);
            self.invalidate();
        }
    }

    /// The window with room for another number of rows, when the devices need one.
    pub(super) fn window_for_devices(&mut self) -> Option<RECT> {
        if self.hwnd.0.is_null() || keyboard::tools(&self.status.key) || unsafe { IsIconic(self.hwnd) }.as_bool() {
            return None;
        }
        let w = self.client().0;
        let height = grid(self.devices.len(), w - 2 * Shell::side(w, self.s), self.s).view;
        let by = height - self.strip.height;
        // Without any device the window keeps its size.
        if by == 0 || height == 0 || self.strip.height == 0 {
            self.strip.height = height;
            return None;
        }
        self.strip.height = height;
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            GetWindowRect(self.hwnd, &mut r).ok()?;
            GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).ok().ok()?;
        }
        Some(grown_window(r, by, mi.rcWork))
    }

    pub(super) fn scroll_devices(&mut self, target: i32) {
        let target = target.clamp(0, self.strip.scroll_max);
        if target != self.strip.scroll {
            self.strip.scroll = target;
            self.hits.clear();
            self.hover = None;
            self.invalidate();
        }
    }

    /// The wheel moves what is under the pointer: the tiles, or what scrolls in the panel.
    pub(super) fn wheel(&mut self, at: POINT, delta: i32) {
        let by = delta * self.px(72.0) / WHEEL_DELTA as i32;
        if self.overview.open {
            // Ctrl and the wheel zoom the picture of the taskbars.
            if unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) } < 0 {
                self.overview_zoom(delta, at);
            } else {
                self.overview_scroll(at, by);
            }
            return;
        }
        if self.wheel_choice(at, by) {
            return;
        }
        if self.settings_open || self.addons_open {
            self.preference_scroll(-by);
            return;
        }
        let v = self.strip.view;
        if at.x >= v.left && at.x < v.right && at.y >= v.top && at.y < v.bottom {
            self.scroll_devices(self.strip.scroll - by);
        } else {
            self.scroll_panel(self.panel_scroll - by);
        }
    }

    /// Repaint only the strip while the rest of the window stays still. Its
    /// hit areas remain in the logical grid, even halfway through a slide.
    pub(super) fn redraw_tiles(&mut self) {
        let v = self.strip.view;
        let Some(mut base) = self.base.take() else { return };
        self.paint_tiles(&mut base, v.left, v.top, v.right - v.left, false);
        self.base = Some(base);
    }

    /// Draws the tiles `w` px wide from (x, y) and returns where they end.
    pub(super) fn draw_devices(&mut self, b: &mut Buffer, x: i32, y: i32, w: i32) -> i32 {
        self.paint_tiles(b, x, y, w, true)
    }

    fn paint_tiles(&mut self, b: &mut Buffer, x: i32, y: i32, w: i32, full: bool) -> i32 {
        let grid = grid(self.devices.len(), w, self.s);
        self.strip.view = rect(x, y, w, grid.view);
        self.strip.height = grid.view;
        self.strip.scroll_max = grid.height - grid.view;
        if std::mem::take(&mut self.strip.show_selected)
            && let Some(i) = self.devices.iter().position(|(s, _)| s.key == self.status.key)
            && let Some(r) = grid.tiles.get(i)
        {
            self.strip.scroll = self.strip.scroll.min(r.top).max(r.bottom - grid.view);
        }
        let scroll = self.strip.scroll.clamp(0, self.strip.scroll_max);
        self.strip.scroll = scroll;
        self.strip.painted.clear();
        let was_sliding = std::mem::take(&mut self.strip.sliding);
        if grid.tiles.is_empty() || self.settings_open || self.choice.is_some() {
            self.strip.floating = None;
            self.strip.shifts.clear();
        }
        if grid.tiles.is_empty() {
            self.strip.slots.clear();
            return y;
        }
        if self.strip.buffer.as_ref().is_none_or(|buffer| buffer.size() != (w, grid.view)) {
            self.strip.buffer = Buffer::new(w, grid.view);
        }
        let Some(mut buffer) = self.strip.buffer.take() else { return y + grid.view };
        self.backdrop_at(&mut buffer, x, y);
        let now = history::now_secs();
        let radius = if grid.compact { 20.0 } else { PANEL_RADIUS } * self.s;
        let mut preview = None;
        if let Some(d) = self.strip.drag.as_ref().filter(|d| d.moving && !d.locked)
            && let Some(i) = self.devices.iter().position(|(s, _)| s.key == d.key)
        {
            let r = grid.tiles[i];
            let (tw, th) = (r.right - r.left, r.bottom - r.top);
            let left = (d.at.x - x - d.grab.x).clamp(0, w - tw);
            let top = (d.at.y - y - d.grab.y).clamp(0, grid.view - th);
            let target = slot_at(&grid.tiles, self.strip.view, scroll, d.at);
            preview = Some((i, target.unwrap_or(i)));
            // A quiet outline in the empty slot, never a duplicate device.
            if let Some(j) = target {
                let slot = gui::offset(grid.tiles[j], 0, -scroll);
                let (sx, sy) = (slot.left as f32, slot.top as f32);
                let sw = (slot.right - slot.left) as f32;
                let t = self.theme.for_device(i);
                buffer.rrect(sx, sy, sw, th as f32, radius, t.accent, 0.065);
                buffer.ring(sx, sy, sw, th as f32, radius, self.s.max(1.0), gui::mix(t.panel, t.accent, 0.35));
            }
            self.strip.floating = Some(FloatingTile {
                key: d.key.clone(), from: rect(left, top + scroll, tw, th), landing: Tween::new(0.0),
            });
        }

        let mut front = None;
        for (i, &tile) in grid.tiles.iter().enumerate() {
            let id = ID_DEVICE + i as u32;
            let r = gui::offset(tile, 0, -scroll);
            let visible = RECT { top: r.top.max(0), bottom: r.bottom.min(grid.view), ..r };
            if full && visible.top < visible.bottom {
                self.hits.add(gui::offset(visible, x, y), id);
            }
            let key = &self.devices[i].0.key;
            self.strip.painted.push((key.clone(), false));
            if let Some(f) = self.strip.floating.as_mut().filter(|f| f.key == *key) {
                let t = if preview.is_some() {
                    0.0
                } else if self.look.animations && f.from != tile {
                    f.landing.go(1.0, LAND_MS);
                    self.strip.sliding |= f.landing.running();
                    f.landing.value()
                } else {
                    1.0
                };
                front = Some((i, gui::offset(between(f.from, tile, t), 0, -scroll), 1.0 - t));
                continue;
            }
            let slot = preview.map_or(i, |(from, to)| preview_slot(i, from, to));
            let (first, second) = if self.look.animations && let Some(shift) = self.strip.shifts.get_mut(key) {
                shift.go(slot as f32, SHIFT_MS);
                self.strip.sliding |= shift.from != shift.to && shift.running();
                slide_rects(&grid.tiles, w, shift.value())
            } else {
                (grid.tiles[slot], None)
            };
            for position in [Some(first), second].into_iter().flatten() {
                let r = gui::offset(position, 0, -scroll);
                if r.bottom > 0 && r.top < grid.view {
                    self.paint_device(&mut buffer, r, i, grid.compact, self.hover == Some(id), now);
                }
            }
        }
        if let Some((i, r, lift)) = front {
            if lift > 0.0 {
                buffer.shadow(r.left as f32, r.top as f32 + 3.0 * self.s, (r.right - r.left) as f32, (r.bottom - r.top) as f32,
                    radius, 14.0 * self.s, COLORREF(0), 0.36 * lift);
            }
            self.paint_device(&mut buffer, r, i, grid.compact, preview.is_some() || self.hover == Some(ID_DEVICE + i as u32), now);
        }
        self.strip.slots = grid.tiles;
        if self.strip.sliding && !was_sliding && !self.hwnd.0.is_null() {
            self.start_anim();
        }
        if preview.is_none() && !self.strip.sliding {
            self.strip.floating = None;
            self.strip.shifts.clear();
        }
        unsafe {
            let _ = BitBlt(b.dc, x, y, w, grid.view, Some(buffer.dc), 0, 0, SRCCOPY);
        }
        self.strip.buffer = Some(buffer);
        y + grid.view
    }

    fn paint_device(&mut self, b: &mut Buffer, r: RECT, i: usize, compact: bool, hover: bool, now: u64) {
        let device = if self.devices[i].0.key == self.status.key { self.status.clone() } else { self.devices[i].0.clone() };
        self.strip.painted[i].1 = self.draw_tile(b, r, &device, i, compact, hover, now);
    }

    /// The tile of device number `i`; returns whether the name did not fit.
    #[allow(clippy::too_many_arguments)]
    fn draw_tile(&mut self, b: &mut Buffer, r: RECT, d: &DeviceStatus, i: usize, compact: bool, hover: bool, now: u64) -> bool {
        // Every device has its own accent in themes of several colours.
        let t = self.theme.for_device(i);
        let scale = self.s;
        let size = |small: f32, large: f32| (if compact { small } else { large } * scale).round() as i32;
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let radius = size(20.0, PANEL_RADIUS) as f32;
        let selected = d.key == self.status.key;
        let (fill, stroke) = if selected {
            ((gui::mix(t.card, t.accent, 0.13), gui::mix(t.card, t.accent, 0.04)), gui::mix(t.card, t.accent, 0.87))
        } else if hover {
            let fill = gui::mix(t.card, t.accent, 0.05);
            ((fill, fill), gui::mix(t.stroke, t.accent, 0.5))
        } else {
            ((t.card, t.card), t.stroke)
        };
        if selected && t.glow > 0.0 {
            b.shadow(x, y, w, h, radius, 17.0 * t.glow * scale, t.accent, 0.21);
        }
        b.rrect(x, y, w, h, radius, stroke, 1.0);
        b.rrect_gradient(x + 1.0, y + 1.0, w - 2.0, h - 2.0, radius - 1.0, fill.0, fill.1);

        let (pad, line) = (size(13.0, 18.0), DT_SINGLELINE | DT_VCENTER);
        let (left, right) = (r.left + pad, r.right - pad);
        let (mut top, head) = (r.top + pad, self.px(24.0));
        let offline = !d.connected || d.awaiting_report;

        // The kind of device (or the user's own icon for it) on the left, the charge on the right.
        let icon_c = if offline { t.dim } else if selected || !t.tints.is_empty() { t.accent } else { t.dim };
        let icon = self.px(22.0);
        let middle = top + head / 2;
        if d.kind == DeviceKind::Earbuds {
            let (l, r) = d.buds.map(|buds| (buds.left >= 0, buds.right >= 0)).unwrap_or((true, true));
            draw_buds(b, (left + self.px(9.0)) as f32, middle as f32, self.px(18.0) as f32, icon_c, l, r);
        } else if let Some(sprite) = custom_icon(&d.key, icon) {
            b.rgba(&sprite.px, sprite.w, left + (icon - sprite.w) / 2, middle - sprite.h / 2, if offline { 0.5 } else { 1.0 });
        } else {
            let f = self.fonts.get(self.px(17.0), 400, Face::Icons);
            b.text(&d.kind.glyph().to_string(), f, icon_c, rect(left, top, icon, head), DT_LEFT | line);
        }
        let charge = charge_text(d);
        let f = self.fonts.get(size(20.0, 22.0), 600, Face::Text);
        let low = crate::settings::is_low(d, crate::settings::threshold(SETTINGS_KEY, &d.key));
        let c = if offline { t.faint } else if low { t.red } else { t.text };
        let charge_w = b.measure(&charge, f).cx;
        b.text(&charge, f, c, rect(right - charge_w - 2, top, charge_w + 2, head), DT_RIGHT | line);
        if d.shows_charging() {
            let f = self.fonts.get(self.px(15.0), 400, Face::Icons);
            b.text("\u{E945}", f, t.accent, rect(right - charge_w - self.px(20.0), top, self.px(16.0), head), DT_CENTER | line);
        }
        top += head + size(6.0, 12.0);

        // Name and state.
        let f = self.fonts.get(size(12.0, 13.0), 600, Face::Text);
        let name_h = size(17.0, 18.0);
        let cut = b.measure(&d.name, f).cx > right - left;
        b.text(&d.name, f, if offline { t.dim } else { t.text }, rect(left, top, right - left, name_h), DT_LEFT | DT_END_ELLIPSIS | line);
        top += name_h + size(2.0, 3.0);
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let day = self.strip.days.get(&d.key);
        let state_h = self.px(17.0);
        let state = state_line(d, day.map(|day| &day.stats));
        b.text(&state, f, if offline { t.faint } else { t.dim }, rect(left, top, right - left, state_h), DT_LEFT | DT_END_ELLIPSIS | line);
        top += state_h + size(5.0, 8.0);

        let area = RECT { left, top, right, bottom: r.bottom - size(10.0, 12.0) };
        if let Some(day) = day
            && area.right > area.left
            && area.bottom > area.top
        {
            draw_day(b, area, &day.points, now, 1.55 * scale, if offline { t.faint } else { t.accent }, t.glow * scale);
        }
        cut
    }

    /// What the tooltip over tile `i` says: the whole name when the tile cut it, and the device's
    /// own name when the user gave it another one.
    fn tooltip_text(&self, i: usize) -> Option<String> {
        let (key, cut) = self.strip.painted.get(i)?;
        let (s, reported) = self.devices.iter().find(|(s, _)| s.key == *key)?;
        if !reported.is_empty() && *reported != s.name {
            return Some(format!("{} · {}", s.name, trf("reports itself as \"{name}\"", &[("name", reported)])));
        }
        cut.then(|| s.name.clone())
    }

    pub(super) fn device_tooltip_target(&self, hit: Option<u32>) -> Option<u32> {
        let id = hit?;
        self.tooltip_text(id.checked_sub(ID_DEVICE)? as usize).map(|_| id)
    }

    /// Drawn last, over everything: `side` is the window's margin, `w` its width.
    pub(super) fn device_tooltip(&mut self, b: &mut Buffer, side: i32, w: i32) {
        if self.strip.drag.is_some() || self.strip.moving_tiles() {
            return;
        }
        let hit = self.mouse.and_then(|m| self.hits.at(m.x, m.y));
        let Some(id) = self.device_tooltip_target(hit) else { return };
        let (Some(tile), Some(label)) = (self.hits.rect_of(id), self.tooltip_text((id - ID_DEVICE) as usize)) else { return };
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let size = b.measure(&label, f);
        let width = (size.cx + self.px(20.0)).min(w - 2 * side);
        let height = size.cy + self.px(10.0);
        let (x, y) = (tile.left.min(w - side - width), tile.bottom + self.px(5.0));
        let t = self.theme;
        b.card(x as f32, y as f32, width as f32, height as f32, 8.0 * self.s, t.card_hover, t.stroke);
        let inner = rect(x + self.px(6.0), y, width - self.px(12.0), height);
        b.text(&label, f, t.text, inner, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    /// In place of the panel's contents while BatteryHub knows no device.
    pub(super) fn draw_no_devices(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let t = self.theme;
        let icon = self.px(40.0);
        draw_outline(b, &BATTERY_ICON, ((w - icon) / 2) as f32, (h / 2 - icon) as f32, icon as f32, 1.5, t.dim);
        let f = self.fonts.get(self.px(14.0), 400, Face::Text);
        let pad = self.px(PANEL_PAD);
        let text = tr("No devices yet. Connect one and it appears here.");
        b.text(&text, f, t.dim, rect(pad, h / 2 + self.px(8.0), w - 2 * pad, self.px(48.0)), DT_CENTER | DT_WORDBREAK);
    }
}

// ---- what can be done with a device ------------------------------------------------------------

/// "Delete device": asks, then forgets it and shows another one.
pub(super) fn delete_asked(hwnd: HWND, status: &DeviceStatus) {
    if !confirmed(hwnd, &delete_question(&status.name), &tr("Delete device")) {
        return;
    }
    if let Err(error) = delete_device(hwnd, &status.key) {
        show_history_error(hwnd, &error);
        return;
    }
    // Another device, or close when it was the only one.
    let empty = with(|d| {
        d.devices.retain(|(s, _)| s.key != status.key);
        if d.status.key == status.key && !d.devices.is_empty() {
            d.switch_device(0);
        }
        d.invalidate();
        d.devices.is_empty()
    });
    if empty == Some(true) {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

/// The menu of the device whose tile is at `at` (screen), or of the selected one (`None`: opened
/// with the keyboard).
pub(super) fn open_menu(hwnd: HWND, at: Option<POINT>) -> bool {
    let picked = with(|d| {
        let id = match at {
            Some(p) => {
                let mut p = p;
                let _ = unsafe { ScreenToClient(hwnd, &mut p) };
                d.hits.at(p.x, p.y).filter(|id| *id >= ID_DEVICE)?
            }
            None => ID_DEVICE + d.strip.painted.iter().position(|(key, _)| *key == d.status.key)? as u32,
        };
        let (status, reported) = d.devices[d.device_at(id)?].clone();
        Some((status, reported, d.theme, d.hits.rect_of(id)))
    });
    let Some((status, reported, theme, tile)) = picked.flatten() else { return false };
    let own_icon = crate::settings::icon_file(SETTINGS_KEY, &status.key).is_some();
    let items = [
        (ID_RENAME, n_("Rename..."), true),
        (ID_RESET_ICON, n_("Use the built-in icon"), own_icon),
        (ID_RESET, n_("Reset measurements..."), true),
        (ID_DELETE, n_("Delete device..."), !status.connected || status.asleep),
    ];
    let command = unsafe {
        let mut p = at.unwrap_or_else(|| tile.map_or(POINT::default(), |r| POINT { x: r.left, y: r.bottom }));
        if at.is_none() {
            let _ = ClientToScreen(hwnd, &mut p);
        }
        let Ok(menu) = CreatePopupMenu() else { return true };
        for (id, label, _) in items.into_iter().filter(|item| item.2) {
            let _ = AppendMenuW(menu, MF_STRING, id as usize, &HSTRING::from(tr(label)));
        }
        crate::ui::set_menu_theme(hwnd, theme.dark);
        let style = crate::ui::ModernMenu::apply_dropdown(menu, hwnd, theme, 0);
        let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        drop(style);
        command.0 as u32
    };
    // Outside `with`: the questions run their own message loop.
    match command {
        ID_RENAME => crate::rename::open(&status, &reported),
        ID_RESET_ICON => {
            reset_icon(hwnd, &status.key);
            with(|d| d.invalidate());
        }
        ID_RESET if confirmed(hwnd, &reset_question(&status.name), &tr("Reset measurements")) => {
            if let Err(error) = reset_measurements(hwnd, &status.key) {
                show_history_error(hwnd, &error);
                return true;
            }
            with(|d| {
                d.load_history();
                d.invalidate();
            });
        }
        ID_DELETE => delete_asked(hwnd, &status),
        _ => {}
    }
    true
}

fn confirmed(hwnd: HWND, question: &str, title: &str) -> bool {
    unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(question), &HSTRING::from(title), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{CHARGING, START};

    fn device(key: &str, kind: DeviceKind, percent: i32) -> DeviceStatus {
        DeviceStatus { key: key.into(), name: key.into(), kind, percent, connected: true, ..Default::default() }
    }

    fn panel(list: &[DeviceStatus]) -> Dash {
        let mut d = Dash::new(HWND::default(), list[0].clone(), String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        d.devices = list.iter().map(|s| (s.clone(), String::new())).collect();
        d
    }

    fn many(n: usize) -> Vec<DeviceStatus> {
        (0..n).map(|i| device(&format!("device {i}"), DeviceKind::Mouse, 50)).collect()
    }

    fn paint(d: &mut Dash) -> Buffer {
        let mut b = Buffer::new(1024, 900).unwrap();
        d.paint(&mut b, 1024, 900);
        b
    }

    #[test]
    fn rows_are_even_and_never_end_in_an_empty_slot() {
        let w = 967;
        for (count, rows) in [(1, vec![1]), (4, vec![4]), (5, vec![5]), (7, vec![4, 3]), (12, vec![6, 6]), (13, vec![5, 4, 4])] {
            let g = grid(count, w, 1.0);
            assert_eq!(g.tiles.len(), count);
            let mut tops: Vec<i32> = g.tiles.iter().map(|r| r.top).collect();
            tops.dedup();
            let got: Vec<usize> = tops.iter().map(|top| g.tiles.iter().filter(|r| r.top == *top).count()).collect();
            assert_eq!(got, rows, "{count} devices");
            for top in tops {
                let row: Vec<&RECT> = g.tiles.iter().filter(|r| r.top == top).collect();
                assert_eq!((row[0].left, row[row.len() - 1].right), (0, w), "{count} devices fill the width");
                assert!(row.iter().all(|r| r.right - r.left >= 145));
                assert!(row.windows(2).all(|p| p[1].left - p[0].right >= 8));
            }
        }
        // Measured in the design: one row of five is 146.6 high, two rows are 130 each.
        assert!((grid(5, w, 1.0).view - 147).abs() <= 1);
        assert_eq!(grid(7, w, 1.0).view, 2 * 130 + 12);
        // More than two rows scroll.
        let g = grid(13, w, 1.0);
        assert_eq!((g.view, g.height), (2 * 130 + 12, 3 * 130 + 2 * 12));
        // A narrow window takes narrower tiles; nothing is nothing.
        assert!(grid(3, 400, 1.0).tiles.iter().all(|r| r.right - r.left >= 122));
        assert_eq!((grid(0, w, 1.0).tiles.len(), grid(0, w, 1.0).view), (0, 0));
    }

    #[test]
    fn preview_matches_saved_order_in_both_directions() {
        let keys: Vec<_> = (0..7).map(|i| i.to_string()).collect();
        for from in 0..keys.len() {
            for to in 0..keys.len() {
                let saved = crate::settings::moved(&keys, &[], &keys[from], &keys[to]);
                for (i, key) in keys.iter().enumerate() {
                    assert_eq!(&saved[preview_slot(i, from, to)], key);
                }
            }
        }
    }

    #[test]
    fn cards_wrap_at_the_edges_instead_of_crossing_other_rows() {
        let g = grid(7, 967, 1.0);
        let (right, left) = slide_rects(&g.tiles, 967, 3.5);
        let left = left.unwrap();
        assert_eq!((right.top, left.top), (g.tiles[3].top, g.tiles[4].top));
        assert!(right.left > g.tiles[3].left && right.right > 967);
        assert!(left.left < 0 && left.right < g.tiles[4].right);
        assert_eq!(slide_rects(&g.tiles, 967, 4.0), (g.tiles[4], None));
    }

    #[test]
    fn drag_follows_pointer_and_shifts_reverse_without_moving_hit_areas() {
        let mut d = panel(&many(5));
        d.look.animations = true;
        d.base = Some(paint(&mut d));
        let a = d.hits.rect_of(ID_DEVICE + 1).unwrap();
        let b = d.hits.rect_of(ID_DEVICE + 3).unwrap();
        let count = d.hits.iter().count();
        assert!(d.start_tile(a.left + 21, a.top + 10));
        d.move_tile(b.left + 28, b.top + 10);
        d.redraw_tiles();
        assert_eq!(d.strip.floating.as_ref().unwrap().from.left, b.left + 7 - d.strip.view.left);
        assert_eq!(d.strip.shifts["device 2"].to, 1.0);
        assert_eq!(d.strip.shifts["device 3"].to, 2.0);
        assert_eq!(d.devices[1].0.key, "device 1");
        let shift = d.strip.shifts.get_mut("device 2").unwrap();
        shift.ms = 100_000.0;
        shift.start -= std::time::Duration::from_secs(30);
        d.move_tile(a.left + 25, a.top + 10);
        d.redraw_tiles();
        let shift = d.strip.shifts["device 2"];
        assert!(shift.from > 1.0 && shift.from < 2.0);
        assert_eq!(shift.to, 2.0);
        assert_eq!(d.hits.iter().count(), count);
        assert_eq!(d.hits.rect_of(ID_DEVICE + 3), Some(b));
        assert!(d.cancel_tile());
        d.look.animations = false;
        d.redraw_tiles();
        assert!(!d.strip.moving_tiles() && !d.strip.sliding());
        assert_eq!(d.devices[1].0.key, "device 1");
    }

    #[test]
    fn drop_in_gap_lands_once_and_keeps_selection() {
        let mut d = panel(&many(5));
        d.look.animations = true;
        paint(&mut d);
        let a = d.hits.rect_of(ID_DEVICE).unwrap();
        let b = d.hits.rect_of(ID_DEVICE + 2).unwrap();
        let (x, y) = (b.left - 1, b.top + 16);
        assert!(d.start_tile(a.left + 16, y));
        d.move_tile(x, y);
        paint(&mut d);
        assert_eq!(d.strip.shifts["device 2"].to, 1.0);
        assert_eq!(d.drop_tile(x, y), Some(TileDrop::Move("device 0".into(), "device 2".into())));
        d.accepted_tile_move("device 0", "device 2");
        d.accepted_tile_move("device 0", "device 2");
        paint(&mut d);
        assert_eq!(d.devices[2].0.key, "device 0");
        assert_eq!(d.status.key, "device 0");
        assert_eq!(d.strip.shifts["device 2"].to, 1.0);
        for tween in d.strip.shifts.values_mut() {
            tween.start -= std::time::Duration::from_secs(1);
        }
        d.strip.floating.as_mut().unwrap().landing.start -= std::time::Duration::from_secs(1);
        paint(&mut d);
        assert!(!d.strip.moving_tiles() && !d.strip.sliding());
    }

    #[test]
    fn tile_drag_uses_keys_and_only_moves_on_release() {
        let mut d = panel(&many(5));
        d.devices[3].0.connected = false;
        paint(&mut d);
        let a = d.hits.rect_of(ID_DEVICE + 1).unwrap();
        let b = d.hits.rect_of(ID_DEVICE + 3).unwrap();
        let (x, y) = (a.left + 20, a.top + 20);
        assert!(d.start_tile(x, y));
        assert_eq!(d.drop_tile(x + 2, y + 1), Some(TileDrop::Select(1)));
        assert!(d.start_tile(x, y));
        assert!(d.move_tile(b.left + 20, y));
        paint(&mut d);
        assert_eq!(d.devices[1].0.key, "device 1");
        d.devices.reverse(); // a new status can arrive before the next paint
        assert_eq!(d.drop_tile(b.left + 20, y), Some(TileDrop::Move("device 1".into(), "device 3".into())));
        assert_eq!(d.status.key, "device 0");
        let data = format!("device 1{SEP}device 3");
        assert_eq!(decode_device_move(data.as_bytes()), Some(("device 1", "device 3")));
        for invalid in ["", "a", "a\x1fa", "\x1fb", "a\x1f", "a\x1fb\x1fc", "a\x1fb\0"] {
            assert!(decode_device_move(invalid.as_bytes()).is_none());
        }
    }

    #[test]
    fn tile_drag_cancels_outside_on_capture_loss_on_lock_or_if_the_source_disappears() {
        let mut d = panel(&many(3));
        paint(&mut d);
        let a = d.hits.rect_of(ID_DEVICE).unwrap();
        let b = d.hits.rect_of(ID_DEVICE + 1).unwrap();
        let (x, y, to) = (a.left + 15, a.top + 15, b.left + 15);
        assert!(d.start_tile(x, y));
        assert_eq!(d.drop_tile(-10, y), Some(TileDrop::Cancel));
        assert!(d.start_tile(x, y));
        d.move_tile(to, y);
        assert!(d.cancel_tile());
        assert_eq!(d.drop_tile(to, y), Some(TileDrop::Cancel));
        assert!(d.start_tile(x, y));
        d.strip.drag.as_mut().unwrap().locked = true;
        assert_eq!(d.drop_tile(to, y), Some(TileDrop::Cancel));
        assert!(d.start_tile(x, y));
        d.devices.remove(0);
        assert_eq!(d.drop_tile(to, y), Some(TileDrop::Cancel));
    }

    #[test]
    fn tile_drag_scrolls_to_another_row_without_moving_the_panel() {
        let mut d = panel(&many(20));
        paint(&mut d);
        let v = d.strip.view;
        assert!(d.start_tile(v.left + 20, v.top + 20));
        d.move_tile(v.left + 20, v.bottom - 5);
        for _ in 0..50 {
            d.scroll_dragged_tile();
        }
        paint(&mut d);
        assert!(d.strip.scroll > 0 && d.strip.scroll == d.strip.scroll_max);
        assert_eq!(d.panel_scroll, 0);
        let r = d.hits.rect_of(ID_DEVICE + 19).unwrap();
        assert_eq!(d.drop_tile(r.left + 20, r.top + 20), Some(TileDrop::Move("device 0".into(), "device 19".into())));
    }

    #[test]
    fn every_device_has_a_tile_and_a_click_keeps_its_device_when_the_order_changes() {
        for n in [1, 4, 5, 7, 12] {
            let mut d = panel(&many(n));
            paint(&mut d);
            let tiles: Vec<RECT> = (0..n as u32).map(|i| d.hits.rect_of(ID_DEVICE + i).unwrap()).collect();
            assert!(tiles.iter().all(|r| r.bottom <= d.panel.top && r.right <= 1024), "{n} devices stay above the panel");
        }
        let mut d = panel(&many(5));
        paint(&mut d);
        // The list came back in another order before the window was painted again.
        d.devices.reverse();
        let clicked = d.device_at(ID_DEVICE + 1).unwrap();
        assert_eq!(d.devices[clicked].0.key, "device 1");
        // A device that is gone is not replaced by whatever took its place.
        d.devices.retain(|(s, _)| s.key != "device 1");
        assert_eq!(d.device_at(ID_DEVICE + 1), None);
    }

    #[test]
    fn more_than_two_rows_scroll_inside_the_strip_only() {
        let mut d = panel(&many(20));
        paint(&mut d);
        let view = d.strip.view;
        assert!(d.strip.scroll_max > 0);
        let visible = |d: &Dash| (0..20_u32).filter_map(|i| d.hits.rect_of(ID_DEVICE + i)).collect::<Vec<_>>();
        assert!(visible(&d).iter().all(|r| r.top >= view.top && r.bottom <= view.bottom));
        assert!(d.hits.rect_of(ID_DEVICE + 19).is_none());
        let panel_top = d.panel.top;
        d.scroll_devices(i32::MAX);
        paint(&mut d);
        assert_eq!(d.strip.scroll, d.strip.scroll_max);
        assert!(d.hits.rect_of(ID_DEVICE + 19).is_some() && d.hits.rect_of(ID_DEVICE).is_none());
        assert_eq!(d.panel.top, panel_top);
        // A newly selected device is brought into view.
        assert!(d.select_device(1));
        d.show_selected_tile();
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DEVICE + 1).is_some());
    }

    #[test]
    fn a_vanished_device_gives_way_to_an_available_one() {
        let mouse = device("mouse", DeviceKind::Mouse, 30);
        let mut off = device("off", DeviceKind::Headset, 10);
        off.connected = false;
        let headset = device("headset", DeviceKind::Headset, 48);
        let mut d = panel(&[mouse.clone(), off.clone(), headset.clone()]);
        d.set_tab(MOUSE_TAB as usize);
        paint(&mut d);
        assert!(d.hits.rect_of(ID_TAB + u32::from(MOUSE_TAB)).is_some());
        d.series = vec![Point { t: 1, level: 5, flags: START }];
        d.update_statuses(&[&off, &headset].map(|s| encode_live_status(s, "")).join("\n"));
        assert_eq!(d.status.key, "headset", "the connected one, not merely the first");
        assert_eq!(d.tab, BATTERY_TAB);
        assert!(d.series.is_empty(), "no readings of the device that went away");
        paint(&mut d);
        assert!(d.hits.rect_of(ID_TAB + u32::from(MOUSE_TAB)).is_none());

        d.update_statuses("");
        assert!(d.devices.is_empty() && !d.status.connected);
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DEVICE).is_none());
        assert!(d.hits.rect_of(ID_CLOSE).is_some());
        // And back again.
        d.update_statuses(&encode_live_status(&mouse, ""));
        assert_eq!(d.status.key, "mouse");
    }

    #[test]
    fn an_unknown_charge_is_a_dash_and_a_real_zero_is_zero() {
        assert_eq!(charge_text(&device("a", DeviceKind::Mouse, -1)), "\u{2014}");
        assert_eq!(charge_text(&device("a", DeviceKind::Mouse, 0)), "0%");
        assert_eq!(charge_text(&device("a", DeviceKind::Mouse, 100)), "100%");
        assert_eq!(charge_text(&DeviceStatus { level_text: "Low".into(), ..device("a", DeviceKind::Mouse, -1) }), "Low");
    }

    #[test]
    fn the_second_line_is_the_time_left_or_why_there_is_none() {
        let on = device("a", DeviceKind::Mouse, 50);
        // 10 % in 10 hours: 1 %/h, so 50 % last 50 hours.
        let points: Vec<Point> = (0..=10).map(|h| Point { t: h * 3600, level: 60 - h as u8, flags: if h == 0 { START } else { 0 } }).collect();
        let st = stats::compute(&points, Some((50, false)));
        assert_eq!(state_line(&on, Some(&st)), trf("{time} left", &[("time", &fmt_hours(50.0))]));
        assert_eq!(state_line(&on, None), tr("On battery"));
        assert_eq!(state_line(&DeviceStatus { charging: true, ..on.clone() }, Some(&st)), tr("Charging"));
        assert_eq!(state_line(&DeviceStatus { connected: false, ..on.clone() }, Some(&st)), tr("Disconnected"));
        assert_eq!(state_line(&DeviceStatus { asleep: true, ..on.clone() }, Some(&st)), tr("Asleep"));
    }

    #[test]
    fn the_small_chart_follows_the_readings_and_leaves_gaps_open() {
        let p = |t, level, flags| Point { t, level, flags };
        // Repeated readings of one level are one straight stretch between its changes.
        assert_eq!(charts::turns(&[p(0, 80, START), p(600, 80, 0), p(1200, 79, 0), p(1800, 79, 0), p(2400, 79, 0)]).len(), 3);
        assert_eq!(charts::turns(&[p(0, 80, START)]).len(), 1);

        let now = 10 * DAY;
        let at = |part: f64| now - DAY + (DAY as f64 * part) as u64;
        let points = [p(at(0.0), 90, START), p(at(0.3), 70, 0), p(at(0.7), 60, START), p(at(1.0), 50, CHARGING)];
        let (w, h) = (200, 50);
        let mut b = Buffer::new(w, h).unwrap();
        let back = crate::ui::rgb(0, 0, 0);
        b.clear(back);
        draw_day(&mut b, rect(0, 0, w, h), &points, now, 1.5, crate::ui::rgb(255, 255, 255), 0.0);
        let px = b.px();
        let inked = |x: i32| (0..h).any(|y| px[(y * w + x) as usize] & 0xFF_FFFF != 0);
        assert!(inked(30) && inked(170));
        assert!((70..130).all(|x| !inked(x)), "nothing is drawn where nothing was measured");
        // A few percent stay a small step instead of filling the height.
        b.clear(back);
        draw_day(&mut b, rect(0, 0, w, h), &[p(at(0.0), 79, START), p(at(0.5), 77, 0), p(at(1.0), 77, 0)], now, 1.5, crate::ui::rgb(255, 255, 255), 0.0);
        let px = b.px();
        let line_at = |x: i32| (0..h).max_by_key(|y| px[(y * w + x) as usize] & 0xFF).unwrap();
        assert!((1..=h / 4).contains(&(line_at(190) - line_at(5))), "{} {}", line_at(5), line_at(190));
        // Nothing older than a day, and no panic without readings.
        b.clear(back);
        draw_day(&mut b, rect(0, 0, w, h), &[p(now - 2 * DAY, 90, START)], now, 1.5, crate::ui::rgb(255, 255, 255), 0.0);
        assert!(b.px().iter().all(|v| v & 0xFF_FFFF == 0));
    }

    #[test]
    fn the_full_name_shows_up_over_a_tile_that_cut_it_and_goes_away_again() {
        let mut long = device("long", DeviceKind::Headset, 48);
        long.name = "A headset with a very long product name that fits in no tile at all".into();
        let mut list = many(5);
        list[2] = long;
        let mut d = panel(&list);
        let plain = paint(&mut d).px().to_vec();
        let middle = |r: RECT| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
        let short = middle(d.hits.rect_of(ID_DEVICE + 1).unwrap());
        let cut = middle(d.hits.rect_of(ID_DEVICE + 2).unwrap());
        assert_eq!(d.device_tooltip_target(d.hits.at(short.x, short.y)), None);
        assert_eq!(d.device_tooltip_target(d.hits.at(cut.x, cut.y)), Some(ID_DEVICE + 2));
        assert!(d.update_pointer(Some(cut)));
        let below = d.hits.rect_of(ID_DEVICE + 2).unwrap().bottom;
        let shown = paint(&mut d).px().to_vec();
        let row = |px: &[u32]| px[((below + 10) * 1024) as usize..((below + 16) * 1024) as usize].to_vec();
        assert!(row(&shown) != row(&plain), "the full name below the tile");
        assert!(d.update_pointer(None));
        assert!(*paint(&mut d).px() == *plain.as_slice(), "nothing of it is left behind");
    }

    #[test]
    fn another_number_of_rows_changes_the_window_height_by_the_same_amount() {
        let one = grid(5, 967, 1.0).view;
        let two = grid(7, 967, 1.0).view;
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let r = RECT { left: 100, top: 50, right: 1124, bottom: 829 };
        let grown = grown_window(r, two - one, work);
        assert_eq!((grown.left, grown.top, grown.right), (r.left, r.top, r.right), "the top left corner stays");
        assert_eq!(grown.bottom - r.bottom, two - one);
        assert_eq!(grown_window(grown, one - two, work), r);
        // Near the bottom of the screen it moves up, and it never gets taller than the screen.
        let low = grown_window(gui::offset(r, 0, 190), two - one, work);
        assert_eq!(low.bottom, work.bottom);
        let small = RECT { bottom: 800, ..work };
        let all = grown_window(r, two - one, small);
        assert_eq!((all.top, all.bottom), (0, 800));
    }

    #[test]
    fn tile_texts_fit_in_every_language() {
        for s in [0.85_f32, 1.0, 1.5] {
            let g = grid(5, (967.0 * s) as i32, s);
            let room = g.tiles[0].right - g.tiles[0].left - (26.0 * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let f = fonts.get((12.0 * s).round() as i32, 400, Face::Text);
            for (code, source) in crate::i18n::BUILT_IN {
                let texts = crate::i18n::parse(source).texts;
                let time = format!("3 {} 20 {}", texts["h"], texts["min"]);
                let left = crate::i18n::fill(&texts["{time} left"], &[("time", &time)]);
                for text in [left.as_str(), &texts["Charging"], &texts["Disconnected"], &texts["Asleep"], &texts["Fully charged"], &texts["On battery"]] {
                    assert!(b.measure(text, f).cx <= room, "{code}: {text} at {s}");
                }
            }
        }
    }
}
