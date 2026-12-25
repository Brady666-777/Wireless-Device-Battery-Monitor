//! Makes one stored DPI level the active one on the first non-Razer mouse: mouse_select_level <token>
fn main() {
    use batteryhub::drivers::mouse;
    let token: u8 = std::env::args().nth(1).unwrap().parse().unwrap();
    for d in batteryhub::poll_all_devices().iter().filter(|d| mouse::handled_here(d)) {
        let Some(hw) = d.hw else { continue };
        println!("{} before: {:?}", d.name, d.dpi);
        println!("after: {:?}", mouse::select_dpi_stage(&d.key, hw, token));
    }
}
