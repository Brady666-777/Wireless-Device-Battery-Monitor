//! The dashboard without a mouse: Tab and Shift+Tab go from control to control, the arrow keys to the
//! next one in that direction or move the slider that is focused, Enter and the space bar press.
//! Many of a kind, like the keys of a keyboard or the tiles of the devices, are one stop for Tab.
//! The ring around the focused control shows only while the keyboard is used.
use super::*;
use std::collections::HashMap;

/// What a key asks for that has to happen outside the dashboard's borrow.
#[derive(Debug, PartialEq)]
pub(super) enum Nav {
    /// Not a matter of the focus.
    No,
    Done,
    /// Press the focused control.
    Press,
    /// Move the focused slider up or down.
    Step(bool),
}

fn is_slider(id: u32) -> bool {
    (ID_DPI_SLIDER..ID_DEVICE).contains(&id) || matches!(id, ID_SLEEP_TRACK | ID_LIFT_HEIGHT | ID_LANDING_HEIGHT | ID_PREFS_SCALE) || keyboard::is_slider(id)
}

/// Whether the area `id` is something to press.
pub(super) fn is_button(id: u32) -> bool {
    let only_seen = is_chart(Some(id))
        || (ID_SESSION_ROW..=ID_PREFS_BODY).contains(&id)
        || (motion::KNOB..motion::KNOB + motion::KNOBS).contains(&id)
        || matches!(id, ID_HELP_CUTOFF..=ID_HELP_MODE | ID_CHOICE_SHIELD | headphones::LEVEL);
    !only_seen && !is_slider(id)
}

/// Controls of one kind, of which Tab stops only at one. 0: stands for itself.
fn kind(id: u32) -> u32 {
    if (ID_DEVICE..ID_SESSION_ROW).contains(&id) { 1 } else { keyboard::kind(id) }
}

/// How far `to` is from `from` in the direction (x, y); None when it is not there. What is right
/// beside or below comes before what is nearer but to the side.
fn distance(from: RECT, to: RECT, (x, y): (i32, i32)) -> Option<i32> {
    let gap = |a0: i32, a1: i32, b0: i32, b1: i32| (b0 - a1).max(a0 - b1).max(0);
    let middle = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let ((fx, fy), (tx, ty)) = (middle(from), middle(to));
    let (ahead, aside, off) = if x != 0 {
        (if x > 0 { to.left - from.right } else { from.left - to.right }, gap(from.top, from.bottom, to.top, to.bottom), (fy - ty).abs())
    } else {
        (if y > 0 { to.top - from.bottom } else { from.top - to.bottom }, gap(from.left, from.right, to.left, to.right), (fx - tx).abs())
    };
    (ahead >= -4).then(|| ahead.max(0) + 4 * aside + off / 4)
}

impl Dash {
    /// Everything Tab can stop at, in order; the window's own buttons come last. Over the window
    /// only what is open.
    fn stops(&self) -> Vec<u32> {
        let inside = |id: u32| self.motion_content.iter().any(|(content, ..)| *content == id);
        let mut ids: Vec<u32> = Vec::new();
        let mut content = Some(&self.motion_content);
        for (_, id) in self.hits.iter() {
            if inside(id) {
                ids.extend(content.take().into_iter().flatten().map(|(id, ..)| *id));
            } else {
                ids.push(id);
            }
        }
        ids.extend(content.into_iter().flatten().map(|(id, ..)| *id));
        ids.retain(|id| is_button(*id) || is_slider(*id));
        if self.settings_open {
            ids.retain(|id| (ID_PREFS_CLOSE..ID_CHOICE_SHIELD).contains(id));
        }
        let (own, mut stops): (Vec<u32>, Vec<u32>) = ids.into_iter().partition(|id| matches!(*id, ID_MINIMIZE | ID_CLOSE | widget_overview::OPEN | addons_page::OPEN));
        let mut own = own;
        own.sort_by_key(|id| matches!(*id, ID_MINIMIZE | ID_CLOSE));
        stops.extend(own);
        let mut seen = HashSet::new();
        stops.retain(|id| seen.insert(*id));
        stops
    }

    /// The area with the ring, while the keyboard is used.
    pub(super) fn focus_ring(&self) -> Option<RECT> {
        // An open list has its own mark.
        self.focus.filter(|_| self.focus_shown && self.choice.is_none()).and_then(|id| self.hits.rect_of(id))
    }

    pub(super) fn focus_on(&mut self, id: u32) {
        (self.focus, self.focus_shown) = (Some(id), true);
        self.dpi_slider_focus = (ID_DPI_SLIDER..ID_DEVICE).contains(&id).then(|| (id - ID_DPI_SLIDER) as u8);
        // Scrolled away: it comes into view, with some room around it.
        if self.hits.rect_of(id).is_none()
            && let Some((_, top, bottom)) = self.motion_content.iter().find(|(content, ..)| *content == id).copied()
        {
            let room = self.px(14.0);
            let view = self.scroll_body.as_ref().map_or(0, |body| body.size().1);
            let by = if top < 0 { top - room } else { (bottom + room - view).max(0) };
            self.glide_panel(self.panel_scroll + by);
        }
        if !self.hwnd.0.is_null() {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    /// Tab, and Shift+Tab with `back`.
    fn next_stop(&mut self, back: bool) {
        let mut stops = self.stops();
        // Of many of a kind the one that is focused, else the one that is chosen, else the first.
        let chosen = |id: u32| self.focus == Some(id);
        let shown = self.devices.iter().position(|(s, _)| s.key == self.status.key).map(|i| ID_DEVICE + i as u32);
        let mut kinds: HashMap<u32, u32> = HashMap::new();
        for id in &stops {
            let kind = kind(*id);
            if kind != 0 {
                let best = kinds.entry(kind).or_insert(*id);
                if chosen(*id) || (Some(*id) == shown && !chosen(*best)) {
                    *best = *id;
                }
            }
        }
        stops.retain(|id| kinds.get(&kind(*id)).is_none_or(|best| best == id));
        if stops.is_empty() {
            return;
        }
        let at = self.focus.and_then(|focus| stops.iter().position(|id| *id == focus));
        let n = stops.len();
        let next = match (at, back) {
            // After a click the ring first shows where it is.
            (Some(i), _) if !self.focus_shown => i,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.focus_on(stops[next]);
    }

    /// The control that comes next in the direction (x, y).
    fn neighbour(&self, direction: (i32, i32)) -> Option<u32> {
        let focus = self.focus?;
        let from = self.hits.rect_of(focus)?;
        let allowed = self.stops();
        let near = self.hits.iter().filter(|(_, id)| *id != focus && allowed.contains(id));
        near.filter_map(|(r, id)| Some((distance(from, r, direction)?, id))).min().map(|(_, id)| id)
    }

    /// A key that has nothing to do with an open list or a field.
    pub(super) fn nav_key(&mut self, key: u16, back: bool) -> Nav {
        let focus = self.focus.filter(|_| self.focus_shown).filter(|id| self.hits.rect_of(*id).is_some());
        match VIRTUAL_KEY(key) {
            VK_TAB => {
                self.next_stop(back);
                Nav::Done
            }
            VK_RETURN | VK_SPACE => match focus {
                Some(id) if is_button(id) => Nav::Press,
                Some(_) => Nav::Done,
                None => Nav::No,
            },
            key @ (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) => {
                let Some(id) = focus else { return Nav::No };
                if is_slider(id) {
                    return Nav::Step(matches!(key, VK_RIGHT | VK_UP));
                }
                let direction = match key {
                    VK_LEFT => (-1, 0),
                    VK_RIGHT => (1, 0),
                    VK_UP => (0, -1),
                    _ => (0, 1),
                };
                if let Some(next) = self.neighbour(direction) {
                    self.focus_on(next);
                }
                Nav::Done
            }
            _ => Nav::No,
        }
    }

    /// Moves the focused slider by one step. A DPI change is left to the caller, as after a click.
    pub(super) fn step_slider(&mut self, up: bool) -> Option<DpiDashboardChange> {
        match self.focus? {
            ID_SLEEP_TRACK => self.step_sleep(up),
            ID_PREFS_SCALE => self.step_scale(up),
            id @ (ID_LIFT_HEIGHT | ID_LANDING_HEIGHT) => self.step_lift_off(id, up),
            id if keyboard::is_slider(id) => self.step_light(id, up),
            _ => return self.step_dpi_slider(up),
        }
        None
    }

    /// A control was clicked: Tab goes on from there, without a ring.
    pub(super) fn focus_clicked(&mut self, x: i32, y: i32) {
        if let Some(id) = self.hits.at(x, y).filter(|id| is_button(*id) || is_slider(*id)) {
            self.focus = Some(id);
        }
        if std::mem::take(&mut self.focus_shown) && !self.hwnd.0.is_null() {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 1024;
    const H: i32 = 779;

    fn dash(tab: usize) -> Dash {
        let mouse = DeviceStatus { key: "m 0".into(), name: "Mouse".into(), kind: DeviceKind::Mouse, percent: 40, connected: true, ..Default::default() };
        let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::onyx(), 1.0, tab);
        d.devices = (0..4).map(|i| (DeviceStatus { key: format!("m {i}"), ..mouse.clone() }, String::new())).collect();
        paint(&mut d);
        d
    }

    fn paint(d: &mut Dash) {
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
    }

    /// In a window that is too low for what is open.
    fn paint_low(d: &mut Dash) {
        let mut b = Buffer::new(W, 620).unwrap();
        d.paint(&mut b, W, 620);
    }

    fn tab(d: &mut Dash, back: bool) -> u32 {
        assert_eq!(d.nav_key(VK_TAB.0, back), Nav::Done);
        paint(d);
        d.focus.unwrap()
    }

    #[test]
    fn tab_goes_round_everything_and_back_the_same_way() {
        let mut d = dash(HISTORY_TAB);
        let first = tab(&mut d, false);
        assert_eq!(first, ID_DEVICE, "the devices are one stop, at the one that is shown");
        let mut round = vec![first];
        loop {
            let next = tab(&mut d, false);
            if next == first {
                break;
            }
            assert!(!round.contains(&next), "{next} twice: {round:?}");
            assert!(d.focus_ring().is_some(), "{next} has no ring");
            round.push(next);
        }
        for id in [ID_TAB + BATTERY_TAB as u32, ID_SETTINGS, ID_RANGE + 2, ID_SESSIONS, ID_SESSIONS_USE] {
            assert!(round.contains(&id), "{id} is not in {round:?}");
        }
        assert_eq!(round[round.len() - 2..], [ID_MINIMIZE, ID_CLOSE]);
        assert!(round.iter().all(|id| !is_chart(Some(*id))), "a chart is only looked at");
        let mut backwards: Vec<u32> = round.iter().map(|_| tab(&mut d, true)).collect();
        backwards.reverse();
        assert_eq!(backwards[1..], round[1..], "Shift+Tab");
    }

    #[test]
    fn arrows_go_to_the_neighbour_and_enter_presses_it() {
        let mut d = dash(BATTERY_TAB);
        tab(&mut d, false);
        d.nav_key(VK_RIGHT.0, false);
        assert_eq!(d.focus, Some(ID_DEVICE + 1));
        d.nav_key(VK_LEFT.0, false);
        d.nav_key(VK_LEFT.0, false);
        assert_eq!(d.focus, Some(ID_DEVICE), "there is nothing further to the left");
        assert_eq!(d.nav_key(VK_RETURN.0, false), Nav::Press);
        assert_eq!(d.nav_key(VK_SPACE.0, false), Nav::Press);
        // Down to the sections, and along them.
        d.nav_key(VK_DOWN.0, false);
        let first = d.focus.unwrap();
        assert!((ID_TAB..ID_RANGE).contains(&first), "{first}");
        d.nav_key(VK_DOWN.0, false);
        assert!((ID_TAB..ID_RANGE).contains(&d.focus.unwrap()) && d.focus != Some(first));
        // Without a ring the arrows and Enter are for something else.
        d.focus_clicked(0, 0);
        assert!(d.focus_ring().is_none());
        assert_eq!([VK_RIGHT, VK_RETURN].map(|key| d.nav_key(key.0, false)), [Nav::No, Nav::No]);
        // Tab goes on from where it was.
        assert!((ID_TAB..ID_RANGE).contains(&tab(&mut d, false)) && d.focus_ring().is_some());
    }

    #[test]
    fn open_settings_keep_the_focus_and_lists_give_it_back() {
        let mut d = dash(BATTERY_TAB);
        d.toggle_settings();
        d.prefs.page = preferences::APPEARANCE;
        paint(&mut d);
        let mut seen: Vec<u32> = (0..17).map(|_| tab(&mut d, false)).collect();
        assert_eq!(seen.iter().filter(|id| (ID_PREFS_CLOSE..=ID_PREFS_ANIMATIONS).contains(id)).count(), 7, "{seen:?}");
        seen.sort();
        seen.dedup();
        assert!(seen.contains(&ID_PREFS_THEME) && seen.contains(&ID_PREFS_SCALE) && seen.contains(&ID_PREFS_ANIMATIONS));
        while d.focus != Some(ID_PREFS_THEME) {
            tab(&mut d, false);
        }
        d.settings_click(ID_PREFS_THEME);
        paint(&mut d);
        assert!(d.focus_ring().is_none(), "the list has its own mark");
        d.close_choice();
        paint(&mut d);
        assert_eq!(d.focus, Some(ID_PREFS_THEME));
        assert!(d.focus_ring().is_some());
        // The scale with the arrows.
        while d.focus != Some(ID_PREFS_SCALE) {
            tab(&mut d, false);
        }
        // Closed, the button that opens them has it.
        d.close_topmost();
        paint(&mut d);
        assert!(d.focus == Some(ID_SETTINGS) && d.focus_ring().is_some());
        d.toggle_settings();
        d.prefs.page = preferences::APPEARANCE;
        paint(&mut d);
        while d.focus != Some(ID_PREFS_SCALE) {
            tab(&mut d, false);
        }
        let before = d.look.scale;
        assert_eq!(d.nav_key(VK_RIGHT.0, false), Nav::Step(true));
        assert!(d.step_slider(true).is_none() && d.look.scale == before + 5);
    }

    #[test]
    fn what_is_scrolled_away_comes_into_view() {
        let mut d = dash(BATTERY_TAB);
        paint_low(&mut d);
        assert!(d.panel_scroll_max > 0 && d.hits.rect_of(ID_METHOD).is_none(), "the heading is below the edge");
        for _ in 0..20 {
            d.nav_key(VK_TAB.0, false);
            paint_low(&mut d);
            if d.focus == Some(ID_METHOD) {
                break;
            }
        }
        assert_eq!(d.focus, Some(ID_METHOD));
        assert!(d.focus_ring().is_some() && d.panel_scroll > 0);
    }

    #[test]
    fn the_nearest_in_a_direction_is_the_one_beside() {
        let here = rect(100, 100, 50, 30);
        let beside = distance(here, rect(160, 100, 50, 30), (1, 0)).unwrap();
        let diagonal = distance(here, rect(155, 140, 50, 30), (1, 0)).unwrap();
        assert!(beside < diagonal);
        assert_eq!(distance(here, rect(20, 100, 50, 30), (1, 0)), None);
        assert!(distance(here, rect(90, 140, 70, 30), (0, 1)).unwrap() < distance(here, rect(200, 132, 50, 30), (0, 1)).unwrap());
    }
}
