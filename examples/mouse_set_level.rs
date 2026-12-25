//! Sets one stored DPI level of the first non-Razer mouse with settings: mouse_set_level <token> <dpi>
fn main() {
    use batteryhub::drivers::{mouse, razer::DpiDashboardChange};
    let a: Vec<String> = std::env::args().collect();
    let (token, value): (u8, u16) = (a[1].parse().unwrap(), a[2].parse().unwrap());
    for d in batteryhub::poll_all_devices().iter().filter(|d| mouse::handled_here(d)) {
        let (Some(hw), Some(dpi)) = (d.hw, d.dpi.as_ref()) else { continue };
        println!("{} before: {:?}", d.name, dpi.stages);
        println!("after: {:?}", mouse::change_dpi(&d.key, hw, dpi.stages.len(), DpiDashboardChange::SetValue { token, value }));
    }
}
