//! The icons of the components: a processor with its pins, a graphics card with its fan, a memory
//! stick with its chips, a thermometer and the network's arrows.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Cpu,
    Gpu,
    Memory,
    Network,
    Thermometer,
}

/// Whether the point (0..1, 0..1) is ink in the icon.
fn ink(kind: Icon, x: f32, y: f32, line: f32) -> bool {
    let inside = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x < x1 && y >= y0 && y < y1;
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32| inside(x0, y0, x1, y1) && !inside(x0 + line, y0 + line, x1 - line, y1 - line);
    if kind == Icon::Thermometer {
        // A thermometer: a tube with its mercury, a filled bulb and two scale marks. Every
        // temperature wears it, so it is not taken for the load of the same part.
        let d = ((x - 0.4).powi(2) + (y - 0.77).powi(2)).sqrt();
        return d < 0.21
            || frame(0.25, 0.04, 0.55, 0.62)
            || inside(0.4 - line / 2.0, 0.34, 0.4 + line / 2.0, 0.62)
            || inside(0.66, 0.14, 0.9, 0.14 + line)
            || inside(0.66, 0.3, 0.82, 0.3 + line)
            || inside(0.66, 0.46, 0.9, 0.46 + line);
    }
    match kind {
        Icon::Network => {
            // Two arrows, one down and one up.
            let head = |cx: f32, tip: f32, up: bool| {
                let from = if up { y - tip } else { tip - y };
                (0.0..0.3).contains(&from) && (x - cx).abs() < from * 0.75
            };
            inside(0.28 - line / 2.0, 0.08, 0.28 + line / 2.0, 0.7) || head(0.28, 0.94, false) || inside(0.72 - line / 2.0, 0.3, 0.72 + line / 2.0, 0.92) || head(0.72, 0.06, true)
        }
        Icon::Cpu => {
            let pin = [0.32, 0.5, 0.68].iter().any(|&p: &f32| {
                let on = |v: f32| (v - p).abs() < line / 2.0;
                (on(x) && (inside(0.0, 0.04, 1.0, 0.2) || inside(0.0, 0.8, 1.0, 0.96))) || (on(y) && (inside(0.04, 0.0, 0.2, 1.0) || inside(0.8, 0.0, 0.96, 1.0)))
            });
            pin || frame(0.18, 0.18, 0.82, 0.82) || inside(0.38, 0.38, 0.62, 0.62)
        }
        Icon::Gpu => {
            let d = ((x - 0.6).powi(2) + (y - 0.48).powi(2)).sqrt();
            inside(0.02, 0.16, 0.02 + line, 0.9) || frame(0.02, 0.24, 0.98, 0.74) || (d < 0.18 && d > 0.18 - line) || inside(0.2, 0.74, 0.54, 0.86)
        }
        _ => {
            let chip = [0.16f32, 0.42, 0.68].iter().any(|&a| inside(a, 0.38, a + 0.16, 0.58));
            let teeth = inside(0.1, 0.73, 0.44, 0.85) || inside(0.56, 0.73, 0.9, 0.85);
            frame(0.02, 0.26, 0.98, 0.74) || chip || teeth
        }
    }
}

/// The drawn icon of a sensor, `n` x `n` coverage values.
pub fn icon(kind: Icon, n: i32) -> Vec<u8> {
    const SUB: i32 = 4;
    let line = (1.25 / n as f32).max(0.075);
    let mut out = Vec::with_capacity((n * n) as usize);
    for py in 0..n {
        for px in 0..n {
            let mut hit = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let at = |p: i32, s: i32| (p as f32 + (s as f32 + 0.5) / SUB as f32) / n as f32;
                    hit += ink(kind, at(px, sx), at(py, sy), line) as i32;
                }
            }
            out.push((hit * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}

/// One arrow (down or up) in the style of the network icon: a thin shaft with a triangular head,
/// `n` x `n` coverage values.
pub fn arrow(up: bool, n: i32) -> Vec<u8> {
    const SUB: i32 = 4;
    let line = (1.25 / n as f32).max(0.075);
    let painted = |x: f32, y: f32| {
        let inside = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x < x1 && y >= y0 && y < y1;
        let shaft = if up { inside(0.5 - line / 2.0, 0.3, 0.5 + line / 2.0, 0.92) } else { inside(0.5 - line / 2.0, 0.08, 0.5 + line / 2.0, 0.7) };
        let head = if up { (0.06..0.36).contains(&y) && (x - 0.5).abs() < (y - 0.06) * 0.75 } else { (0.64..0.94).contains(&y) && (x - 0.5).abs() < (0.94 - y) * 0.75 };
        shaft || head
    };
    let mut out = Vec::with_capacity((n * n) as usize);
    for py in 0..n {
        for px in 0..n {
            let mut hit = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let at = |p: i32, s: i32| (p as f32 + (s as f32 + 0.5) / SUB as f32) / n as f32;
                    hit += painted(at(px, sx), at(py, sy)) as i32;
                }
            }
            out.push((hit * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_speed_arrow_has_its_head_on_its_own_end() {
        let (down, up) = (arrow(false, 24), arrow(true, 24));
        let row = |a: &[u8], y: usize| (0..24).filter(|&x| a[y * 24 + x] > 0).count();
        assert!(row(&down, 16) > row(&down, 4));
        assert!(row(&up, 8) > row(&up, 20));
    }

    #[test]
    fn every_component_has_its_own_icon() {
        let icons = [Icon::Cpu, Icon::Gpu, Icon::Memory, Icon::Thermometer].map(|k| icon(k, 16));
        for (n, i) in icons.iter().enumerate() {
            assert_eq!(i.len(), 256);
            let inked = i.iter().filter(|&&a| a > 100).count();
            assert!((30..200).contains(&inked), "{inked}");
            assert!(icons[..n].iter().all(|other| other != i));
        }
    }
}
