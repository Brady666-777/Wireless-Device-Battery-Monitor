//! Configure for a mouse: DPI stages, polling rate, lift-off distance, auto sleep, the low battery
//! threshold and, at the end, diagnostics. It shows what the mouse
//! has confirmed and offers only what its profile and connection allow. Drawing never sends
//! anything to the mouse; a change is sent by a click or when a slider is let go, and shown as the
//! mouse's value once the mouse has confirmed it.
use super::controls::{LANDING_ICON, LIFT_ICON, Sign};
use super::*;

/// Height of a line with one setting.
const LINE: f32 = 54.0;
/// A new stage takes the first of these the mouse has not got yet.
const NEW_STAGES: [u16; 10] = [4800, 6400, 2400, 1200, 600, 200, 1600, 3200, 800, 400];
/// Between two settings that share a line.
const PAIR_GAP: f32 = 32.0;
/// "−" and "+" move the DPI by this much, or by the mouse's own step when that is larger.
const NUDGE: u16 = 50;

/// The next value below or above `value` for "−" and "+".
fn nudged(limits: DpiLimits, value: u16, up: bool) -> u16 {
    let step = limits.step.max(1);
    let stride = u32::from(if step >= NUDGE { step } else { NUDGE / step * step });
    let value = u32::from(value);
    let next = if up { (value / stride + 1) * stride } else { value.saturating_sub(1) / stride * stride };
    let next = next.clamp(u32::from(limits.min), u32::from(limits.max)) as u16;
    if limits.accepts(next) { next } else { limits.adjacent(value as u16, up) }
}

/// "12,800": the limits under the slider are read more easily in groups. Where a comma marks the
/// decimals, a space parts the groups.
fn grouped(value: u16, decimal: char) -> String {
    let mark = if decimal == ',' { '\u{A0}' } else { ',' };
    if value < 1000 { value.to_string() } else { format!("{}{mark}{:03}", value / 1000, value % 1000) }
}

/// The name of a setting that is picked from a list.
fn setting_title(setting: MouseSetting) -> String {
    if setting == MouseSetting::AutoSleep { tr("Auto sleep") } else { tr("Low battery threshold") }
}

impl Dash {
    /// The most stages this mouse keeps.
    fn stage_limit(&self) -> usize {
        let own = self.status.mouse.as_ref().filter(|_| crate::drivers::mouse::handled_here(&self.status)).map(|caps| usize::from(caps.dpi_stages_max));
        own.unwrap_or(MAX_DPI_STAGES)
    }

    /// The change "Add stage" asks for.
    pub(super) fn added_stage(&self) -> Option<DpiDashboardChange> {
        let dpi = self.editable_dpi()?;
        NEW_STAGES
            .iter()
            .filter(|value| dpi.stages.iter().all(|stage| stage.1 != **value))
            .map(|value| DpiDashboardChange::Add(*value))
            .find(|change| crate::drivers::mouse::dpi_change_allowed(&self.status, *change, dpi))
    }

    /// The change "−" or "+" asks for, with the stage and value to show meanwhile.
    pub(super) fn nudged_dpi(&self, up: bool) -> Option<(DpiDashboardChange, (u8, u16))> {
        let dpi = self.editable_dpi()?;
        let &(token, current) = dpi.stages.get(dpi.active)?;
        let value = nudged(self.mouse_profile().dpi?.limits, current, up);
        (value != current).then_some((DpiDashboardChange::SetValue { token, value }, (token, value)))
    }

    /// The settings `profile` has, from `y` on; returns where they end (`y` when there are none).
    pub(super) fn mouse_tab_for_profile(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, mut profile: MouseProfile) -> i32 {
        if self.lift_off.available && self.lift_off.failed && !profile.lift_off_write_unconfirmed
            && self.status.hw != Some(crate::drivers::openmouse::bytech::advanced::HW)
        {
            profile.lift_off_levels = &[];
        }
        if self.lift_off_pair.available && self.lift_off_pair.failed {
            profile.lift_off_pairs = &[];
        }
        let mut bottom = y;
        if !profile.host_control.is_empty() {
            bottom = self.setting_line(b, pad, bottom, w, MouseSetting::HostControl, profile.host_control);
            if profile.dpi.is_some() {
                b.fill(pad, bottom, w - 2 * pad, 1, self.theme.stroke);
                bottom += self.px(16.0);
            }
        }
        if let Some(dpi) = profile.dpi {
            bottom = self.dpi_section(b, pad, bottom, w, dpi);
        }
        for setting in [MouseSetting::PollingRate, MouseSetting::LiftOff] {
            let shown = if setting == MouseSetting::LiftOff { profile.lift_off_modes() != [false, false] } else { !setting.options(profile).is_empty() };
            if !shown {
                continue;
            }
            if bottom != y {
                b.fill(pad, bottom, w - 2 * pad, 1, self.theme.stroke);
            }
            bottom = match setting {
                MouseSetting::LiftOff => self.lift_off_section(b, pad, bottom, w, profile),
                _ => self.setting_line(b, pad, bottom, w, setting, setting.options(profile)),
            };
        }
        if self.s9() && profile.auto_sleep_timeouts.contains(&crate::drivers::openmouse::bytech::NEVER_SLEEP) {
            b.fill(pad, bottom, w - 2*pad, 1, self.theme.stroke);
            return self.draw_sleep(b, pad, bottom, w);
        }
        let power: Vec<MouseSetting> = [MouseSetting::AutoSleep, MouseSetting::LowBatteryThreshold].into_iter().filter(|s| !s.options(profile).is_empty()).collect();
        if !power.is_empty() {
            if bottom != y {
                b.fill(pad, bottom, w - 2 * pad, 1, self.theme.stroke);
            }
            bottom = self.list_settings(b, pad, bottom, w, &power);
        }
        bottom
    }

    /// The whole section: the settings and, always last, the diagnostics.
    pub(super) fn mouse_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let profile = self.mouse_profile();
        let bottom = self.mouse_tab_for_profile(b, pad, y, w, profile);
        let bottom = self.tuning_rows(b, pad, bottom, w);
        if bottom == y {
            return self.diagnostics_section(b, pad, y, w, profile);
        }
        b.fill(pad, bottom, w - 2 * pad, 1, self.theme.stroke);
        self.diagnostics_section(b, pad, bottom + self.px(13.0), w, profile)
    }

    /// The button and the reading of a setting that is picked from a list.
    fn list_setting(&self, setting: MouseSetting) -> Option<(u32, &MouseSettingView)> {
        match setting {
            MouseSetting::AutoSleep => Some((ID_AUTO_SLEEP, &self.auto_sleep)),
            MouseSetting::LowBatteryThreshold => Some((ID_LOW_BATTERY_THRESHOLD, &self.low_battery_threshold)),
            _ => None,
        }
    }

    /// Opens the list of such a setting. Only a value the mouse has confirmed can be changed.
    pub(super) fn open_setting_list(&mut self, setting: MouseSetting) {
        let Some((button, view)) = self.list_setting(setting) else { return };
        let Some(confirmed) = view.confirmed.filter(|_| view.pending.is_none()) else { return };
        let items = view.options.iter().map(|value| (mouse_setting_label(setting, *value), None)).collect();
        let current = view.options.iter().position(|value| *value == confirmed);
        self.open_choice(choices::Chosen::Setting(setting), button, items, current);
    }

    /// Row `i` of that list was taken: asks the mouse for it, unless it already has that value.
    pub(super) fn choose_setting(&mut self, setting: MouseSetting, i: usize) {
        let Some((_, view)) = self.list_setting(setting) else { return };
        if let Some(value) = view.options.get(i).copied().filter(|value| view.confirmed.is_some_and(|confirmed| confirmed != *value)) {
            self.queue_mouse_setting_write(setting, value, false);
        }
    }

    /// Text on the button of a list setting, and its width.
    fn list_button(&mut self, b: &mut Buffer, setting: MouseSetting) -> (String, i32) {
        let text = match self.list_setting(setting).and_then(|(_, view)| view.confirmed) {
            Some(value) => mouse_setting_label(setting, value),
            None => "\u{2014}".into(),
        };
        let f = self.fonts.get(self.px(13.0), 400, Face::Text);
        let width = (b.measure(&text, f).cx + self.px(50.0)).max(self.px(99.0));
        (text, width)
    }

    /// One or two settings with a list each: side by side when both fit, else below each other.
    fn list_settings(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, settings: &[MouseSetting]) -> i32 {
        let t = self.theme;
        let width = w - 2 * pad;
        let height = self.px(LINE);
        let f = self.fonts.get(self.px(13.0), 600, Face::Text);
        let needs: Vec<i32> = settings.iter().map(|s| self.px(40.0) + b.measure(&setting_title(*s), f).cx + self.list_button(b, *s).1).collect();
        let gap = self.px(PAIR_GAP);
        // The design gives the first one a little more; a longer name gets what it needs.
        let first = ((width - gap) as f32 * 1.18 / 2.18) as i32;
        let pair = settings.len() == 2 && needs[0] + needs[1] + gap <= width;
        let mut bottom = y;
        if pair {
            let first = first.clamp(needs[0], width - gap - needs[1]);
            self.list_line(b, pad, y, first, settings[0]);
            let middle = pad + first + gap / 2;
            b.fill(middle, y + self.px(14.0), 1, height - 2 * self.px(14.0), t.stroke);
            self.list_line(b, pad + first + gap, y, width - first - gap, settings[1]);
            bottom += height;
        } else {
            for (i, setting) in settings.iter().enumerate() {
                if i > 0 {
                    b.fill(pad, bottom, width, 1, t.stroke);
                }
                self.list_line(b, pad, bottom, width, *setting);
                bottom += height;
            }
        }
        for setting in settings {
            let remark = self.list_setting(*setting).and_then(|(_, view)| self.setting_remark(*setting, view));
            bottom = self.add_remark(b, pad, bottom, w, remark);
        }
        bottom
    }

    /// Name on the left, button with the value on the right, `width` wide from `x` on.
    fn list_line(&mut self, b: &mut Buffer, x: i32, y: i32, width: i32, setting: MouseSetting) {
        let Some((id, view)) = self.list_setting(setting) else { return };
        let enabled = view.confirmed.is_some() && view.pending.is_none();
        let state = self.setting_state(setting, view);
        let height = self.px(LINE);
        let (text, button_w) = self.list_button(b, setting);
        let sign = Sign::Glyph(if setting == MouseSetting::AutoSleep { '\u{E708}' } else { '\u{EA8F}' });
        self.setting_name(b, x, y, height, width - button_w - self.px(14.0), &sign, &setting_title(setting), state.as_deref());
        let r = rect(x + width - button_w, y + (height - self.px(33.0)) / 2, button_w, self.px(33.0));
        let open = self.choice.as_ref().is_some_and(|choice| choice.chosen == choices::Chosen::Setting(setting));
        self.list_box(b, r, id, &text, open, enabled);
    }

    /// "Diagnostics": a bar that opens a report of what was read, with a button that copies it.
    fn diagnostics_section(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, profile: MouseProfile) -> i32 {
        let t = self.theme;
        let s = self.s;
        let width = w - 2 * pad;
        if width <= 0 {
            return y;
        }
        let line = DT_VCENTER | DT_SINGLELINE;
        let bar = rect(pad, y, width, self.px(38.0));
        let fill = if self.hover == Some(ID_DIAGNOSTICS) { t.button_hover } else { t.button };
        b.rrect(pad as f32, y as f32, width as f32, 38.0 * s, 10.0 * s, fill, 1.0);
        let icons = self.fonts.get(self.px(15.0), 400, Face::Icons);
        let strong = self.fonts.get(self.px(13.0), 600, Face::Text);
        b.text("\u{E9D9}", icons, t.accent, RECT { left: pad + self.px(13.0), right: pad + self.px(29.0), ..bar }, DT_CENTER | line);
        b.text(&tr("Diagnostics"), strong, t.text, RECT { left: pad + self.px(38.0), right: bar.right - self.px(34.0), ..bar }, DT_LEFT | DT_END_ELLIPSIS | line);
        let arrows = self.fonts.get(self.px(11.0), 400, Face::Icons);
        let arrow = if self.diagnostics_expanded { "\u{E70E}" } else { "\u{E70D}" };
        b.text(arrow, arrows, t.dim, RECT { left: bar.right - self.px(30.0), right: bar.right - self.px(12.0), ..bar }, DT_CENTER | line);
        self.hits.add(bar, ID_DIAGNOSTICS);
        if !self.diagnostics_expanded {
            return bar.bottom;
        }

        // Two columns: what it is, and what the mouse answered.
        let body = self.fonts.get(self.px(13.0), 400, Face::Text);
        let mut top = bar.bottom + self.px(12.0);
        let left = pad + self.px(10.0);
        let label_w = self.px(151.0).max((width - self.px(20.0)) * 3 / 10).min(width / 2);
        let value_x = left + label_w + self.px(14.0);
        let value_w = (pad + width - self.px(10.0) - value_x).max(1);
        let least = self.px(18.0);
        let read = format!("{} · ", tr("Read"));
        for row in self.diagnostic_rows(profile) {
            let height = b.wrapped_height(&row.label, body, label_w).max(b.wrapped_height(&row.value, strong, value_w)).max(least);
            b.text(&row.label, body, t.dim, rect(left, top, label_w, height), DT_LEFT | DT_WORDBREAK);
            let c = if row.error { t.red } else { t.text };
            // "Read" steps back behind the value, as long as both stay on one line.
            match row.value.strip_prefix(&read).filter(|value| b.measure(&read, body).cx + b.measure(value, strong).cx <= value_w) {
                Some(value) => {
                    let read_w = b.text_at(&read, body, t.dim, value_x, top);
                    b.text(value, strong, c, rect(value_x + read_w, top, value_w - read_w, height), DT_LEFT | DT_SINGLELINE);
                }
                None => b.text(&row.value, strong, c, rect(value_x, top, value_w, height), DT_LEFT | DT_WORDBREAK),
            }
            top += height + self.px(7.0);
        }

        let small = self.fonts.get(self.px(12.0), 600, Face::Text);
        let label = tr("Copy diagnostics");
        let button = rect(pad, top + self.px(7.0), (b.measure(&label, small).cx + self.px(50.0)).min(width), self.px(33.0));
        let fill = if self.hover == Some(ID_COPY_DIAGNOSTICS) { t.button_hover } else { t.button };
        b.rrect(pad as f32, button.top as f32, (button.right - button.left) as f32, 33.0 * s, 9.0 * s, fill, 1.0);
        b.text("\u{E8C8}", icons, t.text, RECT { left: pad + self.px(12.0), right: pad + self.px(28.0), ..button }, DT_CENTER | line);
        b.text(&label, small, t.text, RECT { left: pad + self.px(36.0), right: button.right - self.px(8.0), ..button }, DT_LEFT | DT_END_ELLIPSIS | line);
        self.hits.add(button, ID_COPY_DIAGNOSTICS);
        if let Some(ok) = self.diagnostics_copied {
            let (text, c) = if ok { (tr("Diagnostics copied."), t.accent) } else { (tr("Could not copy diagnostics."), t.red) };
            let f = self.fonts.get(self.px(12.0), 400, Face::Text);
            let x = button.right + self.px(10.0);
            b.text(&text, f, c, RECT { left: x, right: (pad + width).max(x), ..button }, DT_LEFT | DT_END_ELLIPSIS | line);
        }
        button.bottom
    }

    /// The stages side by side, the active one marked; below them its slider, its value with "−"
    /// and "+", and the button that removes it.
    fn dpi_section(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, options: DpiOptions) -> i32 {
        let t = self.theme;
        let s = self.s;
        let width = w - 2 * pad;
        let right = w - pad;
        let line = DT_VCENTER | DT_SINGLELINE;
        let small = self.fonts.get(self.px(12.0), 600, Face::Text);
        let failed = self.dpi_write_error.as_ref() == Some(&self.status.key);
        let pending = self.pending_dpi_write_for_device().map(|pending| pending.before.clone());
        let saving = pending.is_some();
        // While a change is on its way the stages stay as the mouse last confirmed them.
        let dpi = pending.or_else(|| self.status.live_mouse_dpi().cloned());
        let mode = dpi.as_ref().map(DpiMode::from_dpi);
        let single = options.switchable && mode == Some(DpiMode::Single);
        let editable = self.editable_dpi().is_some();
        let count = dpi.as_ref().map_or(0, |dpi| dpi.stages.len());

        // Title; on the right "One level" / "Multiple levels" and "Add stage".
        let head = self.px(30.0);
        let mut x = right;
        if dpi.is_some() && ((options.resizable && !single) || self.dpi_needs_second_stage) {
            let limit = self.stage_limit();
            if count >= limit {
                let label = trf("{count} of {max} stages", &[("count", &count.to_string()), ("max", &limit.to_string())]);
                let f = self.fonts.get(self.px(12.0), 400, Face::Text);
                let label_w = b.measure(&label, f).cx + 2;
                x -= label_w;
                b.text(&label, f, t.dim, rect(x, y, label_w, head), DT_LEFT | line);
            } else {
                let label = tr("Add stage");
                let label_w = b.measure(&label, small).cx + 2;
                let r = rect(x - label_w - self.px(38.0), y, label_w + self.px(38.0), head);
                let c = if editable { t.accent } else { t.faint };
                if editable && self.hover == Some(ID_DPI_ADD) {
                    b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, head as f32, 9.0 * s, t.button, 1.0);
                }
                let plus = self.fonts.get(self.px(11.0), 400, Face::Icons);
                b.text("\u{E710}", plus, c, rect(r.left + self.px(9.0), y, self.px(15.0), head), DT_CENTER | line);
                b.text(&label, small, c, rect(r.left + self.px(29.0), y, label_w, head), DT_LEFT | line);
                if editable {
                    self.hits.add(r, ID_DPI_ADD);
                }
                x = r.left;
            }
            x -= self.px(10.0);
        }
        if options.switchable && mode.is_some() {
            let (label, id) = if single { (tr("Multiple levels"), ID_DPI_MULTIPLE) } else { (tr("One level"), ID_DPI_SINGLE) };
            let button_w = b.measure(&label, small).cx + self.px(24.0);
            let r = rect(x - button_w, y, button_w, head);
            let fill = if editable && self.hover == Some(id) { t.button_hover } else { t.button };
            b.rrect(r.left as f32, y as f32, button_w as f32, head as f32, 9.0 * s, fill, 1.0);
            b.text(&label, small, if editable { t.text } else { t.faint }, r, DT_CENTER | line);
            if editable {
                self.hits.add(r, id);
            }
            x = r.left - self.px(10.0);
        }
        let heading = self.fonts.get(self.px(19.0), 600, Face::Text);
        let title = tr("DPI stages");
        let help = if self.s9() { self.px(26.0) } else { 0 };
        let title_w = (b.measure(&title, heading).cx + 2).min((x - pad - help).max(0));
        if help > 0 { self.help_mark(b, pad + title_w, y, head, ID_HELP_DPI); }
        b.text(&title, heading, t.text, rect(pad, y, title_w, head), DT_LEFT | DT_END_ELLIPSIS | line);
        if saving {
            let f = self.fonts.get(self.px(12.0), 400, Face::Text);
            let from = pad + title_w + help + self.px(12.0);
            b.text(&tr("Saving DPI…"), f, t.dim, rect(from, y, (x - from).max(0), head), DT_LEFT | DT_END_ELLIPSIS | line);
        }
        let mut y = y + self.px(43.0);

        let Some(dpi) = dpi else {
            let (text, c) = if failed {
                (tr("The mouse did not confirm the DPI change."), t.red)
            } else if !self.status.connected {
                (tr("Disconnected"), t.dim)
            } else if self.status.asleep {
                (tr("Asleep"), t.dim)
            } else {
                (tr("DPI data unavailable."), t.red)
            };
            return self.remark(b, pad, y, w, &text, c) + self.px(4.0);
        };

        // The stages share the width.
        let gap = self.px(8.0);
        let stage_h = self.px(42.0);
        let value_f = self.fonts.get(self.px(14.0), 600, Face::Text);
        let check = self.fonts.get(self.px(13.0), 400, Face::Icons);
        for (i, &(token, value)) in dpi.stages.iter().enumerate() {
            let at = |i: usize| pad + i as i32 * (width + gap) / count as i32;
            let r = RECT { left: at(i), top: y, right: at(i + 1) - gap, bottom: y + stage_h };
            let active = i == dpi.active;
            let id = ID_DPI_STAGE + u32::from(token);
            let hover = editable && !active && self.hover == Some(id);
            let (x, stage_w) = (r.left as f32, (r.right - r.left) as f32);
            if active {
                if t.glow > 0.0 {
                    b.shadow(x, y as f32, stage_w, stage_h as f32, 9.0 * s, 11.0 * t.glow * s, t.accent, 0.2);
                }
                b.rrect(x, y as f32, stage_w, stage_h as f32, 9.0 * s, t.accent, 1.0);
            } else {
                b.card(x, y as f32, stage_w, stage_h as f32, 9.0 * s, t.button, if hover { t.dim } else { t.button });
            }
            let text = self.displayed_dpi(token, value).to_string();
            let c = if active { t.on_accent } else if editable { t.text } else { t.dim };
            if active {
                let (icon_w, text_w) = (self.px(15.0), b.measure(&text, value_f).cx + 2);
                let start = r.left + (r.right - r.left - icon_w - self.px(7.0) - text_w) / 2;
                b.text("\u{E73E}", check, c, RECT { left: start, right: start + icon_w, ..r }, DT_CENTER | line);
                b.text(&text, value_f, c, RECT { left: start + icon_w + self.px(7.0), ..r }, DT_LEFT | line);
            } else {
                b.text(&text, value_f, c, r, DT_CENTER | line);
                if editable {
                    self.hits.add(r, id);
                }
            }
        }
        y += stage_h + self.px(12.0);

        // The active stage: slider, value, bin.
        let Some(&(token, confirmed)) = dpi.stages.get(dpi.active) else { return y };
        let value = self.displayed_dpi(token, confirmed);
        let can_remove = options.resizable && !single;
        let row_h = self.px(44.0);
        let mut x = right;
        if can_remove {
            let id = ID_DPI_REMOVE + u32::from(token);
            let r = rect(right - self.px(30.0), y + (row_h - self.px(34.0)) / 2, self.px(30.0), self.px(34.0));
            let enabled = editable && count > 1;
            let hover = enabled && self.hover == Some(id);
            if hover {
                b.rrect(r.left as f32, r.top as f32, 30.0 * s, 34.0 * s, 9.0 * s, gui::mix(t.panel, t.red, 0.1), 1.0);
            }
            let bin = self.fonts.get(self.px(15.0), 400, Face::Icons);
            let c = if hover { t.red } else if enabled { t.dim } else { gui::mix(t.panel, t.dim, 0.42) };
            b.text(&crate::ui::glyph::DELETE.to_string(), bin, c, r, DT_CENTER | line);
            if enabled {
                self.hits.add(r, id);
            }
            x = r.left - self.px(13.0);
        }
        let field = rect(x - self.px(108.0), y + (row_h - self.px(37.0)) / 2, self.px(108.0), self.px(37.0));
        let editing = self.dpi_editor.is_some_and(|(_, edited)| edited == token);
        let value_id = ID_DPI_VALUE + u32::from(token);
        let outline = if editing { t.accent } else if editable && self.hover == Some(value_id) { t.dim } else { t.stroke };
        b.card(field.left as f32, field.top as f32, 108.0 * s, 37.0 * s, 9.0 * s, t.deep, outline);
        let middle = RECT { left: field.left + self.px(28.0), right: field.right - self.px(28.0), ..field };
        if !editing {
            b.text(&value.to_string(), value_f, t.text, middle, DT_CENTER | line);
        }
        if editable {
            self.hits.add(middle, value_id);
            let signs = self.fonts.get(self.px(11.0), 400, Face::Icons);
            let (min, max) = (options.limits.min, options.limits.max);
            for (id, sign, r, free) in [
                (ID_DPI_LESS, "\u{E738}", RECT { right: middle.left, ..field }, value > min),
                (ID_DPI_MORE, "\u{E710}", RECT { left: middle.right, ..field }, value < max),
            ] {
                let c = if !free { gui::mix(t.deep, t.dim, 0.42) } else if self.hover == Some(id) { t.text } else { t.dim };
                b.text(sign, signs, c, r, DT_CENTER | line);
                if free {
                    self.hits.add(r, id);
                }
            }
        }
        let (from, to) = (pad, field.left - self.px(13.0));
        let reach = self.px(8.0);
        let area = RECT { left: from - reach, top: y, right: to + reach, bottom: y + self.px(28.0) };
        let track = DpiTrack::new(area, reach, options);
        if track.left < track.right {
            let id = ID_DPI_SLIDER + u32::from(token);
            let held = editable && (self.hover == Some(id) || matches!(&self.dpi_slider, DpiSliderInteraction::Dragging(drag) if drag.token == token));
            controls::slider(b, &t, s, (from, to), y as f32 + 14.0 * s, track.x_at(value) as f32, held, editable);
            let f = self.fonts.get(self.px(11.0), 400, Face::Text);
            let ends = rect(from, y + self.px(28.0), to - from, self.px(16.0));
            let decimal = crate::i18n::decimal_separator();
            b.text(&grouped(options.limits.min, decimal), f, t.dim, ends, DT_LEFT | line);
            b.text(&format!("{} {}", grouped(options.limits.max, decimal), tr("DPI")), f, t.dim, ends, DT_RIGHT | line);
            if editable {
                self.hits.add(area, id);
            }
        }
        y += self.px(58.0);

        if self.dpi_input_invalid {
            let DpiLimits { min, max, step } = options.limits;
            let values = [("min", min.to_string()), ("max", max.to_string()), ("step", step.to_string())];
            let text = trf("Enter a DPI value from {min} to {max} in steps of {step}.", &values.each_ref().map(|(k, v)| (*k, v.as_str())));
            return self.remark(b, pad, y, w, &text, t.red);
        }
        if failed {
            return self.remark(b, pad, y, w, &tr("The mouse did not confirm the DPI change."), t.red);
        }
        y
    }

    /// What is going on with a setting, for the small letters under its name; None when it is
    /// settled or went wrong.
    pub(super) fn setting_state(&self, setting: MouseSetting, view: &MouseSettingView) -> Option<String> {
        if !self.status.connected {
            return Some(tr("Disconnected"));
        }
        if self.status.asleep {
            return Some(tr("Asleep"));
        }
        let (_, written) = view.pending?;
        Some(match (setting, written) {
            (_, None) => tr("Loading..."),
            (MouseSetting::PollingRate, _) => tr("Saving polling rate…"),
            (MouseSetting::LiftOff | MouseSetting::LiftOffPair, _) => tr("Saving lift-off height…"),
            (MouseSetting::HostControl, _) => tr("Switching…"),
            (MouseSetting::AutoSleep, _) => tr("Saving auto sleep timeout…"),
            (MouseSetting::LowBatteryThreshold, _) => tr("Saving low battery threshold…"),
        })
    }

    /// What went wrong with a setting, or what has to be known about it; true: an error.
    pub(super) fn setting_remark(&self, setting: MouseSetting, view: &MouseSettingView) -> Option<(String, bool)> {
        if self.setting_state(setting, view).is_some() {
            return None;
        }
        if setting == MouseSetting::LiftOff {
            if let Some(failure) = view.lift_off_write_failure {
                return Some((lift_off_write_error(failure), true));
            }
            if view.refresh_failed {
                return Some((tr("Could not read the lift-off height."), true));
            }
        }
        if view.failed {
            let text = match (setting, view.available) {
                (MouseSetting::PollingRate, true) => tr("The mouse did not confirm the polling rate."),
                (MouseSetting::PollingRate, false) => tr("Could not read the polling rate."),
                (MouseSetting::LiftOff | MouseSetting::LiftOffPair, true) => tr("The mouse did not confirm the lift-off height."),
                (MouseSetting::LiftOff | MouseSetting::LiftOffPair, false) => tr("Could not read the lift-off height."),
                (MouseSetting::HostControl, true) => tr("The mouse did not confirm the switch."),
                (MouseSetting::HostControl, false) => tr("Could not read who controls the mouse."),
                (MouseSetting::AutoSleep, true) => tr("The mouse did not confirm the auto sleep timeout."),
                (MouseSetting::AutoSleep, false) => tr("Could not read the auto sleep timeout."),
                (MouseSetting::LowBatteryThreshold, true) => tr("The mouse did not confirm the low battery threshold."),
                (MouseSetting::LowBatteryThreshold, false) => tr("Could not read the low battery threshold."),
            };
            return Some((text, true));
        }
        let text = match (setting, view.confirmed) {
            (MouseSetting::LiftOff, None) if view.available => tr("Active mode unknown. Choose a level to use one height."),
            (MouseSetting::LiftOffPair, _) if view.available && self.confirmed_lift_off_mode != Some(LiftOffMode::Separate) => {
                tr("Choose a height to apply separate thresholds.")
            }
            (MouseSetting::HostControl, Some(crate::drivers::mouse::CONTROL_MOUSE)) => {
                tr("DPI and polling rate come from the profile saved in the mouse: they can only be viewed here.")
            }
            (MouseSetting::HostControl, Some(crate::drivers::mouse::CONTROL_APP)) => {
                tr("BatteryHub sets DPI and polling rate; the profile saved in the mouse is paused.")
            }
            _ => return None,
        };
        Some((text, false))
    }

    pub(super) fn add_remark(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, remark: Option<(String, bool)>) -> i32 {
        match remark {
            Some((text, error)) => self.remark(b, pad, y, w, &text, if error { self.theme.red } else { self.theme.dim }),
            None => y,
        }
    }

    /// A line for a setting that is picked from a few values: polling rate, or who is in control.
    fn setting_line(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, setting: MouseSetting, options: &[u16]) -> i32 {
        let (sign, name, first_id, view) = match setting {
            MouseSetting::PollingRate => (Sign::Glyph('\u{E704}'), tr("Polling rate"), ID_POLLING_RATE, &self.polling_rate),
            MouseSetting::HostControl => (Sign::Glyph('\u{E8D7}'), tr("Settings control"), ID_HOST_CONTROL, &self.host_control),
            _ => return y,
        };
        let (state, remark) = (self.setting_state(setting, view), self.setting_remark(setting, view));
        let chosen = options.iter().position(|value| view.confirmed == Some(*value));
        let enabled = view.available && view.pending.is_none();
        let labels: Vec<String> = options.iter().map(|value| mouse_setting_label(setting, *value)).collect();
        let height = self.px(LINE);
        let name_end = self.setting_name(b, pad, y, height, w - 2 * pad, &sign, &name, state.as_deref());
        let name_end = if self.s9() && setting == MouseSetting::PollingRate { self.help_mark(b, name_end, y, height, ID_HELP_RATE) } else { name_end };
        let beside = w - pad - name_end - self.px(18.0);
        let bottom = self.segments(b, (pad, w - pad), (y, height), beside, first_id, &labels, chosen, enabled, 0.0);
        self.add_remark(b, pad, bottom, w, remark)
    }

    /// Lift-off distance: one of the mouse's levels or, with "Asymmetric Cut-off", a slider each
    /// for lifting off and landing.
    fn lift_off_section(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, profile: MouseProfile) -> i32 {
        let [single, separate] = profile.lift_off_modes();
        let editor = match (single, separate) {
            (true, true) => self.lift_off_editor,
            (true, false) => LiftOffMode::Single,
            (false, true) => LiftOffMode::Separate,
            (false, false) => return y,
        };
        let t = self.theme;
        let height = self.px(LINE);
        let state = match editor {
            LiftOffMode::Single => self.setting_state(MouseSetting::LiftOff, &self.lift_off),
            LiftOffMode::Separate => self.setting_state(MouseSetting::LiftOffPair, &self.lift_off_pair),
        };
        let name_end = self.setting_name(b, pad, y, height, w - 2 * pad, &Sign::Outline(&LIFT_ICON), &tr("Lift-off distance"), state.as_deref());
        let name_end = if self.s9() { self.help_mark(b, name_end, y, height, ID_HELP_LOD) } else { name_end };
        let mut beside = w - pad - name_end - self.px(18.0);
        let labels: Vec<String> = profile.lift_off_levels.iter().map(|level| mouse_setting_label(MouseSetting::LiftOff, *level)).collect();
        if single && separate {
            // The switch stands in the middle between the name and the levels.
            let on = editor == LiftOffMode::Separate;
            let f = self.fonts.get(self.px(12.0), 400, Face::Text);
            let label = tr("Asymmetric Cut-off");
            let label_w = b.measure(&label, f).cx + 2;
            let (switch_w, switch_h) = (self.px(31.0), self.px(18.0));
            let control = switch_w + self.px(8.0) + label_w + self.px(26.0);
            let seg_f = self.fonts.get(self.px(12.0), 600, Face::Text);
            let seg_w = labels.iter().map(|label| b.measure(label, seg_f).cx + self.px(18.0)).max().unwrap_or(0).max(self.px(66.0));
            let levels = labels.len() as i32 * (seg_w + self.px(2.0)) + self.px(4.0);
            let free = (w - pad - levels - name_end - control).max(self.px(28.0));
            let x = name_end + free / 2;
            let hover = self.hover == Some(ID_LIFT_SEPARATE_MODE);
            controls::switch(b, &t, x as f32, (y + (height - switch_h) / 2) as f32, switch_w as f32, switch_h as f32, on, hover);
            self.knob(motion::Knob::CutOff, rect(x, y + (height - switch_h) / 2, switch_w, switch_h), on, hover);
            let text_x = x + switch_w + self.px(8.0);
            let c = if on { t.accent } else if hover { t.text } else { t.dim };
            b.text(&label, f, c, rect(text_x, y, label_w, height), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            self.hits.add(rect(x, y + self.px(11.0), text_x + label_w - x, height - 2 * self.px(11.0)), ID_LIFT_SEPARATE_MODE);
            let end = self.help_mark(b, text_x + label_w + self.px(2.0), y, height, ID_HELP_CUTOFF);
            beside = w - pad - end - self.px(8.0);
        }
        let mut bottom = y + height;
        if single {
            let view = &self.lift_off;
            let chosen = profile.lift_off_levels.iter().position(|level| view.confirmed == Some(*level));
            let enabled = editor == LiftOffMode::Single && view.available && view.pending.is_none();
            bottom = self.segments(b, (pad, w - pad), (y, height), beside, ID_LIFT_OFF, &labels, chosen, enabled, 66.0);
        }
        if editor == LiftOffMode::Separate {
            return self.lift_off_pair_section(b, pad, bottom, w, profile.lift_off_pairs);
        }
        let remark = self.setting_remark(MouseSetting::LiftOff, &self.lift_off);
        self.add_remark(b, pad, bottom, w, remark)
    }

    /// The two sliders of "Asymmetric Cut-off".
    pub(super) fn lift_off_pair_section(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, options: &[u16]) -> i32 {
        let t = self.theme;
        let s = self.s;
        let mut top = y + self.px(4.0);
        if let Some(pair) = self.lift_off_pair.confirmed {
            let drag = match &self.lift_off_slider {
                LiftOffSliderInteraction::Dragging(drag) if drag.before == pair => Some((drag.id, drag.preview, drag.choices.len())),
                _ => None,
            };
            let preview = drag.map_or(pair, |(_, preview, _)| preview);
            let enabled = self.lift_off_pair.pending.is_none() && !self.lift_off.pending.is_some_and(|(_, set)| set.is_some());
            let f = self.fonts.get(self.px(12.0), 400, Face::Text);
            let strong = self.fonts.get(self.px(12.0), 600, Face::Text);
            let height = self.px(28.0);
            let width = w - 2 * pad;
            let name_w = (width / 4).max(self.px(128.0)).min(width / 2);
            for (id, name, icon) in [(ID_LIFT_HEIGHT, tr("Lift-off distance"), &LIFT_ICON), (ID_LANDING_HEIGHT, tr("Landing distance"), &LANDING_ICON)] {
                let value = lift_off_axis_value(preview, id);
                let size = self.px(15.0);
                draw_outline(b, icon, pad as f32, (top + (height - size) / 2) as f32, size as f32, 1.75, t.dim);
                b.text(&name, f, t.dim, rect(pad + self.px(24.0), top, name_w - self.px(24.0), height), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                let badge = rect(w - pad - self.px(40.0), top, self.px(40.0), height);
                b.rrect(badge.left as f32, top as f32, 40.0 * s, height as f32, 8.0 * s, t.deep, 1.0);
                b.text(&value.to_string(), strong, t.accent, badge, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                let (from, to) = (pad + name_w + self.px(15.0), badge.left - self.px(15.0));
                let (min, max) = lift_off_axis_bounds(options, id).unwrap_or((value, value));
                let span = i32::from(max - min).max(1);
                let x_at = |value: u8| from + ((to - from) * i32::from(value.clamp(min, max) - min) + span / 2) / span;
                let own_drag = drag.filter(|(dragged, ..)| *dragged == id);
                let choices = own_drag.map_or_else(|| lift_off_choices(options, preview, id).len(), |(_, _, choices)| choices);
                let clickable = enabled && choices > 1 && to > from;
                if to > from {
                    for step in 0..=span {
                        b.fill(from + (to - from) * step / span, top + height - self.px(4.0), 1, self.px(3.0).max(1), gui::mix(t.panel, t.dim, 0.55));
                    }
                    let held = own_drag.is_some() || (clickable && self.hover == Some(id));
                    controls::slider(b, &t, s, (from, to), top as f32 + height as f32 / 2.0 - 2.0 * s, x_at(value) as f32, held, clickable);
                }
                if clickable {
                    self.hits.add(RECT { left: from - self.px(8.0), top, right: to + self.px(8.0), bottom: top + height }, id);
                }
                top += height + self.px(10.0);
            }
            top += self.px(6.0);
        }
        let remark = self.setting_remark(MouseSetting::LiftOffPair, &self.lift_off_pair);
        self.add_remark(b, pad, top, w, remark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 1024;
    const H: i32 = 840;

    fn viper(stages: Vec<(u8, u16)>, active: usize) -> DeviceStatus {
        DeviceStatus {
            key: "razer:00a6".into(), name: "Razer Viper V2 Pro".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), percent: 30,
            dpi: Some(DpiState { active, stages }), ..Default::default()
        }
    }

    fn stages() -> Vec<(u8, u16)> {
        vec![(1, 400), (2, 800), (3, 1600), (4, 3200)]
    }

    /// The whole window with five devices, the mouse's settings read.
    fn panel(status: DeviceStatus) -> Dash {
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::onyx(), 1.0, MOUSE_TAB as usize);
        d.devices = (0..5).map(|i| (if i == 0 { status.clone() } else { DeviceStatus { key: format!("other {i}"), ..Default::default() } }, String::new())).collect();
        d.sync_device_settings(false);
        for (setting, value) in [(MouseSetting::PollingRate, 1000), (MouseSetting::LiftOff, 2), (MouseSetting::AutoSleep, 120), (MouseSetting::LowBatteryThreshold, 20)] {
            let view = match setting {
                MouseSetting::PollingRate => &mut d.polling_rate,
                MouseSetting::LiftOff => &mut d.lift_off,
                MouseSetting::AutoSleep => &mut d.auto_sleep,
                _ => &mut d.low_battery_threshold,
            };
            if let Some((ticket, None)) = view.pending {
                assert!(view.finish(setting, ticket, MouseSettingReading::Confirmed(value)));
            }
        }
        d
    }

    fn paint(d: &mut Dash) -> Buffer {
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
        b
    }

    #[test]
    fn the_settings_stand_where_the_design_has_them() {
        let mut d = panel(viper(stages(), 1));
        paint(&mut d);
        let near = |r: RECT, [x, y, w, h]: [f32; 4]| {
            for (got, want) in [(r.left, x), (r.top, y), (r.right - r.left, w), (r.bottom - r.top, h)] {
                assert!((got as f32 - want).abs() <= 2.5, "{r:?} is not {:?}", [x, y, w, h]);
            }
        };
        // spec/metrics.json, "mouse": the first of four stages.
        near(d.hits.rect_of(ID_DPI_STAGE + 1).unwrap(), [277.3, 299.6, 166.5, 41.9]);
        // The polling rates end at the panel's margin, in the line that begins at 411.
        let last = d.hits.rect_of(ID_POLLING_RATE + 1).unwrap();
        assert!(last.top > 411 && last.bottom < 411 + 54 && last.right < 968, "{last:?}");
        // Lift-off comes below polling, both below the stages.
        assert!(d.hits.rect_of(ID_LIFT_OFF).unwrap().top > last.bottom);
        assert!(last.top > d.hits.rect_of(ID_DPI_SLIDER + 2).unwrap().bottom);
    }

    #[test]
    fn only_the_active_stage_has_slider_value_and_bin() {
        for active in 0..4 {
            let mut d = panel(viper(stages(), active));
            paint(&mut d);
            for (i, (token, _)) in stages().into_iter().enumerate() {
                let has = |base: u32| d.hits.rect_of(base + u32::from(token)).is_some();
                assert_eq!(has(ID_DPI_STAGE), i != active, "the active stage is not chosen again");
                assert_eq!([has(ID_DPI_SLIDER), has(ID_DPI_VALUE), has(ID_DPI_REMOVE)], [i == active; 3]);
            }
            assert!(d.pending_dpi_write.is_none(), "drawing sends nothing");
        }
    }

    #[test]
    fn one_level_and_back_keep_the_active_stage_and_its_change() {
        let mut status = viper(stages(), 1);
        let mut d = panel(status.clone());
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_some() && d.hits.rect_of(ID_DPI_MULTIPLE).is_none());
        // One level: the mouse keeps 800 and reports a single stage.
        let (ticket, ..) = d.begin_dpi_write(DpiDashboardChange::Mode(DpiMode::Single), None).unwrap();
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_none(), "nothing can be pressed while it is being saved");
        status.dpi = Some(DpiState { active: 0, stages: vec![(1, 800)] });
        d.update_statuses(&encode_live_status(&status, ""));
        assert!(d.finish_dpi_write(ticket, true));
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_MULTIPLE).is_some() && d.hits.rect_of(ID_DPI_SINGLE).is_none());
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none() && d.hits.rect_of(ID_DPI_REMOVE + 1).is_none());
        assert!(d.hits.rect_of(ID_DPI_SLIDER + 1).is_some() && d.hits.rect_of(ID_DPI_VALUE + 1).is_some());
        // Changed while there is one level, then back: the stages return with the new value in place.
        let (change, shown) = d.nudged_dpi(true).unwrap();
        assert_eq!((change, shown), (DpiDashboardChange::SetValue { token: 1, value: 850 }, (1, 850)));
        status.dpi = Some(DpiState { active: 1, stages: vec![(1, 400), (2, 850), (3, 1600), (4, 3200)] });
        d.update_statuses(&encode_live_status(&status, ""));
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_some());
        assert!(d.hits.rect_of(ID_DPI_SLIDER + 2).is_some(), "the second stage is still the active one");
    }

    #[test]
    fn stages_are_added_up_to_the_limit_and_the_last_one_stays() {
        let mut d = panel(viper(stages(), 1));
        assert_eq!(d.added_stage(), Some(DpiDashboardChange::Add(4800)));
        d.status.dpi.as_mut().unwrap().stages.push((5, 4800));
        assert_eq!(d.added_stage(), None, "five are all it keeps");
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none());
        // One stage of several levels cannot be removed.
        let mut logitech = viper(vec![(1, 800)], 0);
        logitech.hw = Some((0x046D, 0xC547));
        logitech.mouse = Some(crate::device::MouseCaps {
            family: "logitech-hidpp".into(), model: "PRO X".into(), dpi: Some((100, 3200, 50)), dpi_writable: true, dpi_stages_max: 3, ..Default::default()
        });
        let mut d = panel(logitech);
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some() && d.hits.rect_of(ID_DPI_REMOVE + 1).is_none());
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_none(), "this mouse has no such mode");
        // Values beyond its range are not offered, nor more stages than it has room for.
        assert_eq!(d.added_stage(), Some(DpiDashboardChange::Add(2400)));
        d.status.dpi.as_mut().unwrap().stages.extend([(2, 1600), (3, 3200)]);
        assert_eq!(d.added_stage(), None);
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none());
    }

    #[test]
    fn minus_and_plus_stay_on_the_grid_and_within_the_limits() {
        let limits = |min, max, step| DpiLimits { min, max, step };
        let viper = limits(100, 30_000, 50);
        assert_eq!([nudged(viper, 800, true), nudged(viper, 800, false)], [850, 750]);
        assert_eq!([nudged(viper, 825, true), nudged(viper, 825, false)], [850, 800], "first back onto the grid");
        assert_eq!([nudged(viper, 30_000, true), nudged(viper, 100, false)], [30_000, 100]);
        // A step of 1 would take forever; a coarser one than 50 is kept.
        assert_eq!([nudged(limits(100, 20_000, 1), 800, true), nudged(limits(100, 20_000, 1), 800, false)], [850, 750]);
        assert_eq!([nudged(limits(200, 8200, 200), 800, true), nudged(limits(200, 8200, 200), 800, false)], [1000, 600]);
        for l in [viper, limits(100, 20_000, 1), limits(200, 8200, 200), limits(50, 42_000, 50), limits(128, 12_800, 64)] {
            for value in [l.min, l.min + l.step, l.max / 2 / l.step * l.step + l.min % l.step, l.max] {
                for up in [true, false] {
                    assert!(l.accepts(nudged(l, value, up)), "{value} {up} {l:?}");
                }
            }
        }
        let mut d = panel(super::tests::viper(vec![(1, 100), (2, 30_000)], 0));
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_LESS).is_none() && d.hits.rect_of(ID_DPI_MORE).is_some());
        assert_eq!(d.nudged_dpi(false), None);
        d.status.dpi.as_mut().unwrap().active = 1;
        paint(&mut d);
        assert!(d.hits.rect_of(ID_DPI_LESS).is_some() && d.hits.rect_of(ID_DPI_MORE).is_none());
    }

    #[test]
    fn everyday_values_have_most_of_a_wide_slider() {
        let mut logitech = viper(vec![(1, 800)], 0);
        logitech.hw = Some((0x046D, 0xC547));
        for (max, stretched) in [(25_600, true), (6_400, false)] {
            logitech.mouse = Some(crate::device::MouseCaps { family: "logitech-hidpp".into(), dpi: Some((100, max, 50)), dpi_writable: true, dpi_stages_max: 5, ..Default::default() });
            let options = mouse_profile(&logitech, true).dpi.unwrap();
            let track = DpiTrack { left: 0, right: 500, options };
            let part = |value| f64::from(track.x_at(value)) / 500.0;
            assert_eq!(part(3200) > 0.6, stretched, "{max}");
            assert_eq!((track.x_at(100), track.x_at(max)), (0, 500));
            // Every point still gives a value the mouse takes, and never a smaller one further right.
            let values: Vec<u16> = (0..=500).map(|x| track.value_at(x)).collect();
            assert!(values.iter().all(|value| options.limits.accepts(*value)) && values.windows(2).all(|v| v[0] <= v[1]));
        }
    }

    #[test]
    fn sleep_and_threshold_share_a_line_and_open_the_common_list() {
        let mut d = panel(viper(stages(), 1));
        paint(&mut d);
        let (sleep, low) = (d.hits.rect_of(ID_AUTO_SLEEP).unwrap(), d.hits.rect_of(ID_LOW_BATTERY_THRESHOLD).unwrap());
        assert_eq!(sleep.top, low.top);
        assert!(sleep.right < low.left && (low.right - 967).abs() <= 2);
        assert!(sleep.top > d.hits.rect_of(ID_LIFT_OFF).unwrap().bottom);
        assert!(d.hits.rect_of(ID_DIAGNOSTICS).unwrap().top > low.bottom, "diagnostics come last");

        let panel_before = d.panel;
        d.open_setting_list(MouseSetting::AutoSleep);
        paint(&mut d);
        assert_eq!(d.panel, panel_before, "a list never makes the panel longer");
        assert!(d.choice.as_ref().is_some_and(|choice| choice.chosen == choices::Chosen::Setting(MouseSetting::AutoSleep) && choice.marked == 1));
        let rows: Vec<RECT> = (0..15).filter_map(|i| d.hits.rect_of(ID_CHOICE + i)).collect();
        assert!((6..=7).contains(&rows.len()), "{}", rows.len());
        assert!(d.auto_sleep.pending.is_none(), "looking at the list asks for nothing");
        // Taking a row asks the mouse; the shown value changes when the mouse has confirmed it.
        d.settings_click(ID_CHOICE + 4);
        assert!(d.choice.is_none());
        let (ticket, Some(300)) = d.auto_sleep.pending.unwrap() else { panic!("expected a write") };
        assert_eq!(d.auto_sleep.confirmed, Some(120));
        paint(&mut d);
        assert!(d.hits.rect_of(ID_AUTO_SLEEP).is_none(), "not while it is being saved");
        assert!(d.auto_sleep.finish(MouseSetting::AutoSleep, ticket, MouseSettingReading::Confirmed(300)));
        paint(&mut d);
        assert!(d.hits.rect_of(ID_AUTO_SLEEP).is_some());
        // The value it already has asks for nothing.
        d.open_setting_list(MouseSetting::AutoSleep);
        d.settings_click(ID_CHOICE + 4);
        assert!(d.auto_sleep.pending.is_none() && d.choice.is_none());
    }

    #[test]
    fn a_list_of_settings_goes_with_its_mouse() {
        let mut d = panel(viper(stages(), 1));
        paint(&mut d);
        d.open_setting_list(MouseSetting::LowBatteryThreshold);
        paint(&mut d);
        assert!(d.choice.is_some());
        // The same mouse again leaves it open, the mouse on its cable does not.
        let same = d.status.clone();
        d.replace_status(same.clone(), String::new());
        assert!(d.choice.is_some());
        d.replace_status(DeviceStatus { hw: Some((0x1532, 0x00A5)), ..same }, String::new());
        assert!(d.choice.is_none());
        d.choose_setting(MouseSetting::LowBatteryThreshold, 3);
        assert!(d.low_battery_threshold.pending.is_none(), "nothing is sent to a connection without that setting");
    }

    #[test]
    fn diagnostics_open_below_everything_and_only_the_panel_scrolls() {
        let mut d = panel(viper(stages(), 1));
        paint(&mut d);
        let bar = d.hits.rect_of(ID_DIAGNOSTICS).unwrap();
        // spec/metrics.json, "mouse": the bar takes the whole width.
        assert!((bar.left - 277).abs() <= 2 && (bar.right - 967).abs() <= 2 && (bar.bottom - bar.top - 38).abs() <= 1, "{bar:?}");
        assert!(d.hits.rect_of(ID_COPY_DIAGNOSTICS).is_none(), "closed at first");
        let fixed = |d: &Dash| [ID_CLOSE, ID_DEVICE, ID_TAB, ID_SETTINGS].map(|id| d.hits.rect_of(id).unwrap());
        let before = fixed(&d);
        d.toggle_diagnostics();
        paint(&mut d);
        assert!(d.panel.bottom < H);
        assert_eq!(fixed(&d), before);
        let at = POINT { x: (d.panel.left + d.panel.right) / 2, y: (d.panel.top + d.panel.bottom) / 2 };
        d.wheel(at, -120 * 40);
        paint(&mut d);
        let copy = d.hits.rect_of(ID_COPY_DIAGNOSTICS).expect("the wheel reaches the button");
        assert!(copy.bottom <= d.panel.bottom && d.panel_scroll == d.panel_scroll_max);
        for copied in [Some(true), Some(false), None] {
            d.diagnostics_copied = copied;
            paint(&mut d);
            assert_eq!(d.hits.rect_of(ID_COPY_DIAGNOSTICS), Some(copy), "the answer stands beside the button and moves nothing");
        }
        d.toggle_diagnostics();
        paint(&mut d);
        assert!(d.hits.rect_of(ID_COPY_DIAGNOSTICS).is_none() && d.panel_scroll == 0);
    }

    #[test]
    fn diagnostics_of_a_sleeping_mouse_report_no_failure() {
        let unread = tr("Could not read");
        for (asleep, connected, said) in [(true, true, tr("Asleep")), (false, false, tr("Disconnected"))] {
            let d = panel(DeviceStatus { asleep, connected, ..viper(stages(), 1) });
            let rows = d.diagnostic_rows(d.mouse_profile());
            assert!(rows.iter().all(|row| row.value != unread && !row.error), "{said}");
            assert!(rows.iter().filter(|row| row.value == said).count() >= 3);
            assert!(d.diagnostic_summary().contains(&format!("DPI: {said}")));
        }
        // Awake and silent it is a failure.
        let d = panel(DeviceStatus { dpi: None, ..viper(stages(), 1) });
        assert!(d.diagnostic_rows(d.mouse_profile()).iter().any(|row| row.error && row.value == unread));
    }

    #[test]
    fn list_settings_never_cut_their_names() {
        for s in [0.85_f32, 1.0, 1.5] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let f = fonts.get(px(13.0), 600, Face::Text);
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                for name in ["Auto sleep", "Low battery threshold"] {
                    let needs = b.measure(&t[name], f).cx + px(40.0) + px(120.0);
                    assert!(needs <= px(690.0), "{code} at {s}: {name}");
                }
            }
        }
    }

    #[test]
    fn large_limits_are_grouped_without_looking_like_decimals() {
        assert_eq!([grouped(100, '.'), grouped(25_600, '.'), grouped(1_005, '.')], ["100", "25,600", "1,005"]);
        assert_eq!([grouped(100, ','), grouped(25_600, ',')], ["100", "25\u{A0}600"]);
    }

    #[test]
    fn a_refused_change_says_so_and_shows_the_old_value() {
        let mut d = panel(viper(stages(), 1));
        paint(&mut d);
        let quiet = d.fitted_height;
        let (change, shown) = d.nudged_dpi(true).unwrap();
        let (ticket, ..) = d.begin_dpi_write(change, Some(shown)).unwrap();
        assert_eq!(d.displayed_dpi(2, 800), 850);
        assert_eq!(d.nudged_dpi(true), None, "one change at a time");
        assert!(d.finish_dpi_write(ticket, false));
        assert_eq!(d.displayed_dpi(2, 800), 800);
        assert!(d.dpi_write_error.is_some());
        paint(&mut d);
        assert!(d.fitted_height > quiet, "the remark has a line of its own");
        assert!(d.hits.rect_of(ID_DPI_MORE).is_some(), "and it can be tried again");
    }

    #[test]
    fn a_mouse_without_settings_or_asleep_offers_nothing_to_press() {
        let mut asleep = viper(stages(), 1);
        asleep.asleep = true;
        let mut d = panel(asleep);
        paint(&mut d);
        let controls = [ID_DPI_STAGE + 1, ID_DPI_SLIDER + 2, ID_DPI_VALUE + 2, ID_DPI_REMOVE + 2, ID_DPI_ADD, ID_DPI_SINGLE, ID_DPI_LESS, ID_DPI_MORE];
        assert!(controls.iter().all(|id| d.hits.rect_of(*id).is_none()));
        assert!((0..3).all(|i| d.hits.rect_of(ID_POLLING_RATE + i).is_none() && d.hits.rect_of(ID_LIFT_OFF + i).is_none()));
        let plain = DeviceStatus { key: "other".into(), kind: DeviceKind::Mouse, hw: Some((0x1234, 1)), ..Default::default() };
        let mut d = panel(plain);
        paint(&mut d);
        assert!(controls.iter().all(|id| d.hits.rect_of(*id).is_none()));
        assert!(d.hits.rect_of(ID_DIAGNOSTICS).is_some());
    }

    #[test]
    fn the_panel_is_as_high_as_its_settings() {
        let mut few = viper(stages(), 1);
        few.hw = Some((0x1532, 0x00A5)); // on its cable: DPI only
        let mut short = panel(few);
        paint(&mut short);
        let mut full = panel(viper(stages(), 1));
        paint(&mut full);
        let height = |d: &Dash| d.panel.bottom - d.panel.top;
        assert!(height(&short) >= 397 && height(&short) < height(&full), "{} {}", height(&short), height(&full));
        assert!(full.panel.bottom < H && full.panel.top == short.panel.top);
        // Painting again changes nothing.
        let before = full.panel;
        paint(&mut full);
        assert_eq!(full.panel, before);
    }

    #[test]
    fn names_switch_and_levels_fit_in_one_line_in_every_language() {
        for s in [0.85_f32, 1.0, 1.5] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (name, label, seg) = (fonts.get(px(13.0), 600, Face::Text), fonts.get(px(12.0), 400, Face::Text), fonts.get(px(12.0), 600, Face::Text));
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let mut width = |key: &str, font| b.measure(&t[key], font).cx;
                let levels = ["Low", "Medium", "High"].iter().map(|key| (width(key, seg) + px(18.0)).max(px(66.0))).max().unwrap();
                let line = px(26.0) + width("Lift-off distance", name) + px(31.0 + 8.0 + 28.0 + 8.0 + 14.0) + width("Asymmetric Cut-off", label) + 3 * levels + px(10.0);
                assert!(line <= px(690.0), "{code} at {s}: the lift-off line needs {line} of {}", px(690.0));
                let head = width("DPI stages", fonts.get(px(19.0), 600, Face::Text)) + width("Multiple levels", seg).max(width("One level", seg)) + width("Add stage", seg) + px(24.0 + 38.0 + 30.0);
                assert!(head <= px(690.0), "{code} at {s}: the title line needs {head}");
            }
        }
    }
}
