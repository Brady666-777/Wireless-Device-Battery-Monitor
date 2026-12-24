use super::*;
pub(super) struct View<'a> {
    pub b: &'a mut Buffer,
    pub t: Theme,
    pub s: f32,
    pub fonts: &'a mut Fonts,
    pub hits: &'a mut Hits,
    pub hover: Option<u32>,
}

impl View<'_> {
    fn text(&mut self, r: RECT, label: &str, size: f32, c: COLORREF, center: bool) {
        let f = self.fonts.get((size * self.s).round() as i32, if size >= 13. { 600 } else { 400 }, Face::Text);
        self.b.text(label, f, c, r, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | if center { DT_CENTER } else { DT_LEFT });
    }
    fn card(&mut self, r: RECT, active: bool) {
        self.b.card(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
            12. * self.s,
            if active { gui::mix(self.t.card, self.t.accent, 0.12) } else { self.t.card },
            if active { self.t.accent } else { self.t.stroke },
        );
    }
    fn button(&mut self, r: RECT, id: u32, label: &str, on: bool, enabled: bool) {
        gui::button(self.b, self.fonts, &self.t, self.s, r, label, on, if self.hover == Some(id) { 1. } else { 0. }, enabled);
        if enabled {
            self.hits.add(r, id);
        }
    }
    fn step(&mut self, x: i32, y: i32, value: &str, enabled: bool) {
        let s = self.s;
        let p = |v: f32| (s * v).round() as i32;
        self.button(rect(x, y, p(32.), p(32.)), LESS, "−", false, enabled);
        self.text(rect(x + p(32.), y, p(76.), p(32.)), value, 14., self.t.text, true);
        self.button(rect(x + p(108.), y, p(32.), p(32.)), MORE, "+", false, enabled);
    }
    pub fn mouse(&mut self, r: RECT, m: &mouse::Mouse) {
        let s = self.s;
        let p = |v: f32| (s * v).round() as i32;
        let t = self.t;
        if !m.registered {
            self.text(rect(r.left, r.top, r.right - r.left, p(46.)), &tr("Mouse input unavailable"), 14., t.dim, true);
            return;
        }
        let a = &m.stats;
        let x = r.left;
        let w = r.right - x;
        let mut y = r.top;
        let gap = p(10.);
        let now = Instant::now();
        let compact = r.bottom - r.top < p(460.);
        let header = if compact { 45. } else { 58. };
        let row_h = if compact { 16. } else { 19. };
        let card_h = p(header + 4. * row_h + 7.);
        let ms = tr("ms");
        let time_label = |v: Option<u128>| v.map_or_else(|| "—".into(), |v| format!("{v} {ms}"));
        let names = [tr("Left button"), tr("Right button"), tr("Middle button"), tr("Back"), tr("Forward")];
        let labels = [tr("Hold time"), tr("Gap"), tr("Fast"), tr("Chatter?")];
        for (i, key) in a.buttons.iter().enumerate() {
            let at = |i: usize| x + (w + gap) * i as i32 / 5;
            let l = at(i);
            let width = at(i + 1) - gap - l;
            let start = key.held();
            let on = start.is_some();
            self.card(rect(l, y, width, card_h), on);
            self.text(rect(l, y + p(3.), width, p(21.)), &names[i], 13., if on { t.accent } else { t.dim }, true);
            self.text(rect(l, y + p(22.), width, p(header - 22.)), &key.count.to_string(), if compact { 18. } else { 22. }, t.text, true);
            let held = start.map(|t| now.saturating_duration_since(t)).or(key.duration);
            let values = [
                time_label(held.map(|d| d.as_millis())),
                key.gap.map_or_else(|| "—".into(), timing::milliseconds),
                key.quick.fast.label(),
                key.quick.suspect.label(),
            ];
            for (j, value) in values.iter().enumerate() {
                let color = match j {
                    1 => key.gap.map(|d| {
                        if d <= timing::SUSPECT {
                            t.red
                        } else if d <= timing::FAST {
                            t.orange
                        } else {
                            timing::normal_ink(t.dark)
                        }
                    }),
                    2 if key.quick.fast.count > 0 => Some(t.orange),
                    3 if key.quick.suspect.count > 0 => Some(t.red),
                    _ => None,
                };
                let warn = j >= 2 && color.is_some();
                let ink = if warn { color.unwrap_or(t.dim) } else { t.dim };
                let top = y + p(header + j as f32 * row_h);
                let font = self.fonts.get(p(if width < p(130.) { 11. } else { 12. }), if warn { 600 } else { 400 }, Face::Text);
                let inset = p(if width < p(130.) { 5. } else { 9. });
                let vw = (self.b.measure(value, font).cx + p(2.)).min(width - 2 * inset);
                let right = l + width - inset;
                let flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
                self.b.text(&labels[j], font, ink, rect(l + inset, top, (width - 2 * inset - vw - p(3.)).max(0), p(row_h)), flags | DT_LEFT);
                self.b.text(value, font, color.unwrap_or(t.text), rect(right - vw, top, vw, p(row_h)), flags | DT_RIGHT);
            }
        }
        y += card_h;
        let hint = timing::hint();
        let font = self.fonts.get(p(12.), 400, Face::Text);
        let hint_h = if self.b.measure(&hint, font).cx > w { p(39.) } else { p(31.) };
        self.b.text(&hint, font, t.dim, rect(x, y + p(5.), w, hint_h - p(5.)), DT_LEFT | DT_WORDBREAK);
        y += hint_h;
        self.card(rect(x, y, w, p(44.)), false);
        self.text(rect(x + p(15.), y, w / 4, p(44.)), &tr("Scroll wheel"), 13., t.text, false);
        let steps = |v: u64| if v.is_multiple_of(120) { (v / 120).to_string() } else { format!("{:.2}", v as f64 / 120.) };
        self.text(rect(x + w / 4, y, w / 3, p(44.)), &format!("↑  {}       ↓  {}", steps(a.up), steps(a.down)), 15., t.accent, true);
        self.text(rect(x + 7 * w / 12, y, 5 * w / 12 - p(10.), p(44.)), &format!("{}   {}", tr("Direction changes"), a.reversals), 13., t.dim, true);
        y += p(44.) + gap;
        // Custom themes use the accent (often white) for t.green.
        let success = timing::normal_ink(t.dark);
        let verdict = a.wheel_verdict();
        let (heading, explain, color) = match verdict {
            mouse::WheelVerdict::Waiting => (tr("Check the wheel"), tr("Scroll at least 10 steps in one direction."), t.dim),
            mouse::WheelVerdict::Clean => (tr("Wheel looks good"), tr("All recent steps went in one direction. No reverse steps detected."), success),
            mouse::WheelVerdict::Mixed => (tr("Direction changed"), tr("If you changed direction on purpose, keep scrolling in one direction."), t.dim),
            mouse::WheelVerdict::Backstep => {
                (tr("Possible reverse step"), tr("Clear and repeat in one direction. An isolated reverse step can be accidental."), t.orange)
            }
        };
        let status_h = p(66.);
        self.b.rrect(x as f32, y as f32, w as f32, status_h as f32, 12. * s, gui::mix(t.card, color, 0.10), 1.);
        let icon = self.fonts.get(p(17.), 400, Face::Icons);
        self.b.text(
            match verdict {
                mouse::WheelVerdict::Clean => "\u{E73E}",
                mouse::WheelVerdict::Backstep => "\u{E7BA}",
                _ => "\u{E946}",
            },
            icon,
            color,
            rect(x + p(10.), y + p(8.), p(27.), p(23.)),
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        let left = x + p(43.);
        self.text(rect(left, y + p(7.), w - p(53.), p(23.)), &heading, 14., color, false);
        let font = self.fonts.get(p(13.), 400, Face::Text);
        self.b.text(&explain, font, t.text, rect(left, y + p(31.), w - p(56.), p(34.)), DT_LEFT | DT_WORDBREAK);
        y += status_h + gap;
        let half = (w - gap) / 2;
        let right = x + half + gap;
        let height = (r.bottom - y).clamp(p(168.), p(330.));
        let pad = p(14.);
        let rate = &a.rate;
        let bw = p(85.).min(half / 3);
        for (pos, name, id, running) in [(x, tr("Movement rate"), START, rate.running), (right, tr("Sensor path"), PATH_TOGGLE, a.tracing)] {
            self.card(rect(pos, y, half, height), false);
            self.text(rect(pos + pad, y + p(8.), half - 2 * pad - bw - p(5.), p(30.)), &name, 13., t.text, false);
            self.button(rect(pos + half - pad - bw, y + p(8.), bw, p(30.)), id, &if running { tr("Stop") } else { tr("Start") }, !running, true);
        }
        let number = if rate.hz == 0 { "—".to_string() } else { rate.hz.to_string() };
        let big = self.fonts.get(p(if height >= p(215.) { 46. } else { 32. }), 700, Face::Text);
        let unit = self.fonts.get(p(19.), 600, Face::Text);
        let hz = tr("Hz");
        let nw = self.b.measure(&number, big).cx + p(3.);
        let uw = self.b.measure(&hz, unit).cx + p(3.);
        let base = x + (half - nw - uw - p(5.)) / 2;
        let row = if height >= p(215.) { p(55.) } else { p(39.) };
        let ty = y + p(43.);
        self.b.text(&number, big, t.text, rect(base, ty, nw, row), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.b.text(&hz, unit, t.dim, rect(base + nw + p(5.), ty + row - p(28.), uw, p(26.)), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let status = if rate.running {
            tr("Measuring — keep moving…")
        } else if rate.estimate.is_some() {
            tr("Best stable result")
        } else if !rate.graph.is_empty() {
            tr("No stable reading. Try again.")
        } else {
            tr("Press Start and move the mouse.")
        };
        self.text(rect(x + pad, ty + row, half - 2 * pad, p(23.)), &status, 13., t.hot, true);
        if let Some(n) = rate.estimate {
            let estimate = trf("Looks like a {rate} Hz mouse.", &[("rate", &n.to_string())]);
            self.text(rect(x + p(4.), ty + row + p(24.), half - p(8.), p(22.)), &estimate, 14., success, true);
        }
        let chart_y = ty + row + p(54.);
        let chart = rect(x + pad, chart_y, half - 2 * pad, (y + height - p(38.) - chart_y).max(0));
        if chart.bottom - chart.top >= p(20.) {
            let max = rate.graph.iter().copied().max().unwrap_or(1).max(125) as f32;
            for i in 0..=2 {
                self.b.fill(chart.left, chart.top + (chart.bottom - chart.top) * i / 2, chart.right - chart.left, 1, t.stroke);
            }
            let points: Vec<_> = rate
                .graph
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    (
                        chart.right as f32 - (rate.graph.len() - 1 - i) as f32 / 59. * (chart.right - chart.left) as f32,
                        chart.bottom as f32 - (*v as f32 / max) * (chart.bottom - chart.top) as f32,
                    )
                })
                .collect();
            if points.len() > 1 {
                self.b.polyline(&points, 1.8 * s, t.accent, 1.);
            }
        }
        if height >= p(195.)
            && let Some((avg, sd)) = rate.timing
        {
            let info = format!("{}  {:.2} {}    σ  {:.2} {}", tr("Interval"), avg, tr("ms"), sd, tr("ms"));
            self.text(rect(x + pad, y + height - p(33.), half - 2 * pad, p(26.)), &info, 12., t.dim, true);
        }
        if !a.tracing && a.path.is_empty() {
            self.text(rect(right + pad, y + p(44.), half - 2 * pad, height - p(44.)), &tr("Press Start and move the mouse."), 13., t.dim, true);
            return;
        }
        let plot = rect(right + pad, y + p(46.), half - 2 * pad, height - p(83.));
        self.b.fill((plot.left + plot.right) / 2, plot.top, 1, plot.bottom - plot.top, t.stroke);
        self.b.fill(plot.left, (plot.top + plot.bottom) / 2, plot.right - plot.left, 1, t.stroke);
        if !a.path.is_empty() {
            let (mut x0, mut y0) = a.pos;
            let (mut x1, mut y1) = a.pos;
            for &(u, v) in &a.path {
                x0 = x0.min(u);
                x1 = x1.max(u);
                y0 = y0.min(v);
                y1 = y1.max(v);
            }
            let scale = ((plot.right - plot.left) as f32 / (x1 - x0).max(10) as f32).min((plot.bottom - plot.top) as f32 / (y1 - y0).max(10) as f32);
            let pos = |(u, v): (i64, i64)| {
                (
                    ((plot.left + plot.right) as f32 + (2 * u - x0 - x1) as f32 * scale) / 2.,
                    ((plot.top + plot.bottom) as f32 + (2 * v - y0 - y1) as f32 * scale) / 2.,
                )
            };
            let mut last = None;
            let mut pts = Vec::new();
            for point in a.path.iter().copied().map(pos) {
                if last.is_none_or(|(u, v): (f32, f32)| (point.0 - u).abs() + (point.1 - v).abs() >= s) {
                    pts.push(point);
                    last = Some(point);
                }
            }
            if pts.len() > 1 {
                self.b.polyline(&pts, 1.35 * s, t.accent, 0.9);
            }
            let (u, v) = pos(a.pos);
            self.b.circle(u, v, 3.5 * s, t.hot, 1.);
        }
        self.text(rect(right + pad, y + height - p(33.), half - 2 * pad, p(26.)), &format!("X  {}     Y  {}", a.pos.0, a.pos.1), 12., t.dim, false);
    }

    pub fn pad(&mut self, r: RECT, controller: &pad::Pad) {
        let s = self.s;
        let p = |v: f32| (s * v).round() as i32;
        let t = self.t;
        let x = r.left;
        let w = r.right - x;
        let mut y = r.top;
        let Some(g) = controller.reading.as_ref() else {
            self.card(rect(x, y, w, p(116.)), false);
            self.text(rect(x, y + p(20.), w, p(32.)), &tr("No XInput gamepad selected"), 16., t.text, true);
            self.text(rect(x, y + p(57.), w, p(30.)), &tr("Connect a controller in XInput mode or select a connected slot."), 13., t.dim, true);
            return;
        };
        let buttons = [
            ("↑", 1),
            ("↓", 2),
            ("←", 4),
            ("→", 8),
            ("A", 0x1000),
            ("B", 0x2000),
            ("X", 0x4000),
            ("Y", 0x8000),
            ("LB", 256),
            ("RB", 512),
            ("LS", 64),
            ("RS", 128),
            ("Back", 32),
            ("Start", 16),
        ];
        for (i, (name, bit)) in buttons.iter().enumerate() {
            let col = |j| x + (w + p(5.)) * j / 14;
            let l = col(i as i32);
            let cw = col(i as i32 + 1) - l - p(5.);
            let down = g.buttons & bit != 0;
            let c = if down {
                t.accent
            } else if g.seen & bit != 0 {
                gui::mix(t.card, t.accent, 0.2)
            } else {
                t.button
            };
            self.b.rrect(l as f32, y as f32, cw as f32, 38. * s, 8. * s, c, 1.);
            self.text(rect(l, y, cw, p(38.)), name, 13., if down { t.on_accent } else { t.text }, true);
        }
        y += p(54.);
        let half = (w - p(12.)) / 2;
        for (i, v) in g.triggers.iter().enumerate() {
            let l = x + (half + p(12.)) * i as i32;
            self.text(rect(l, y, p(33.), p(25.)), if i == 0 { "LT" } else { "RT" }, 13., t.text, false);
            let width = half - p(93.);
            for (width, c) in [(width, t.stroke), (width * i32::from(*v) / 255, t.accent)] {
                if width > 0 {
                    self.b.rrect((l + p(32.)) as f32, (y + p(9.)) as f32, width as f32, 7. * s, 3. * s, c, 1.);
                }
            }
            self.text(rect(l + half - p(55.), y, p(55.), p(25.)), &format!("{:.0}%", f32::from(*v) * 100. / 255.), 13., t.text, true);
        }
        y += p(40.);
        let height = (r.bottom - y - p(168.)).clamp(p(200.), p(345.));
        for (i, stick) in g.sticks.iter().enumerate() {
            let left = x + (half + p(12.)) * i as i32;
            self.card(rect(left, y, half, height), false);
            let names = [tr("Left stick"), tr("Right stick")];
            self.text(rect(left, y + p(7.), half, p(25.)), &names[i], 14., t.text, true);
            let cx = (left + half / 2) as f32;
            let cy = (y + height / 2 - p(16.)) as f32;
            let radius = (height - p(106.)).min(half - p(48.)) as f32 / 2.;
            let zone = controller.zone as f32 / 100.;
            self.b.circle(cx, cy, radius, t.deep, 1.);
            self.b.ring(cx - radius, cy - radius, 2. * radius, 2. * radius, radius, 1.5 * s, t.stroke);
            if zone > 0. {
                self.b.circle(cx, cy, radius * zone, t.dim, 0.28);
            }
            self.b.line(cx - radius, cy, cx + radius, cy, s, t.stroke, 1.);
            self.b.line(cx, cy - radius, cx, cy + radius, s, t.stroke, 1.);
            for (idx, v) in stick.edge.iter().enumerate() {
                if *v == 0. {
                    continue;
                }
                let angle = idx as f32 * std::f32::consts::TAU / pad::SECTORS as f32;
                self.b.circle(cx + radius * v * angle.cos(), cy - radius * v * angle.sin(), 2. * s, t.accent, 0.85);
            }
            let (u, v) = (cx + radius * stick.x, cy - radius * stick.y);
            self.b.line(cx, cy, u, v, 2. * s, t.accent, 1.);
            self.b.circle(u, v, 5. * s, if stick.radius() > zone { t.accent } else { t.dim }, 1.);
            let offset = stick.radius() * 100.;
            self.text(rect(left, y + height - p(64.), half, p(19.)), &format!("X {:+.2}   Y {:+.2}   ·   {:.1}%", stick.x, stick.y, offset), 13., t.text, true);
            let drift = if g.measuring.is_some() { tr("Measuring…") } else { g.drift.map_or("—".into(), |d| format!("{:.2}%", d[i] * 100.)) };
            self.text(rect(left, y + height - p(44.), half, p(18.)), &format!("{}  {drift}", tr("Peak drift")), 12., t.dim, true);
            let summary = stick
                .error()
                .map_or_else(|| format!("{}  {}/{}", tr("Circle"), stick.coverage(), pad::SECTORS), |err| format!("{}  {err:.1}%", tr("Radial error")));
            self.text(rect(left, y + height - p(25.), half, p(18.)), &summary, 12., t.dim, true);
        }
        y += height + p(12.);
        self.text(rect(x, y, w - p(465.), p(32.)), &tr("Test dead zone"), 13., t.text, false);
        self.step(r.right - p(457.), y, &format!("{}%", controller.zone), true);
        self.button(rect(r.right - p(300.), y, p(147.), p(32.)), START, &tr("Drift · 2 s"), false, g.measuring.is_none());
        self.button(rect(r.right - p(143.), y, p(143.), p(32.)), VIBRATE, &tr("Vibration"), false, !controller.pulsing());
        let info = if controller.failure {
            tr("Vibration unavailable")
        } else if g.measuring.is_some() {
            tr("Release both sticks and wait…")
        } else {
            tr("Release both sticks before measuring drift. Rotate fully along the rim to fill 48 sectors. The dead zone only affects this display.")
        };
        let f = self.fonts.get(p(13.), 400, Face::Text);
        self.b.text(&info, f, if controller.failure { t.red } else { t.dim }, rect(x, y + p(48.), w, p(82.)), DT_LEFT | DT_WORDBREAK);
    }
}
