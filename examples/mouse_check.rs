//! Console check of the Mouse tab's driver path for every mouse with settings, without the UI:
//! the same calls the tray makes when a button in the Mouse tab is pressed.
//!   mouse_check            read only: caps, DPI levels, polling rate
//!   mouse_check --write    also: polling rate -> another rate -> back, add a DPI level -> remove it
fn main() {
    use batteryhub::drivers::mouse;
    use batteryhub::drivers::razer::DpiDashboardChange;
    let write = std::env::args().any(|a| a == "--write");
    let devices = batteryhub::poll_all_devices();
    let mice: Vec<_> = devices.iter().filter(|d| d.mouse.is_some() || d.dpi.is_some()).collect();
    println!("-- {} devices, {} with mouse settings", devices.len(), mice.len());
    for d in mice {
        let Some(hw) = d.hw else { continue };
        println!("\n== {} [{}] {:04X}:{:04X} via {}", d.name, d.key, hw.0, hw.1, d.via);
        println!("   caps: {:?}", d.mouse);
        println!("   dpi:  {:?}", d.dpi);
        let profile = mouse::mouse_profile(d, false);
        println!("   tab:  dpi {:?} rates {:?} lift {:?} sleep {:?} low {:?} switch {:?}", profile.dpi, profile.polling_rates, profile.lift_off_levels, profile.auto_sleep_timeouts, profile.low_battery_thresholds, profile.host_control);
        if !mouse::handled_here(d) {
            println!("   (Razer path: not exercised here)");
            continue;
        }
        let rate = mouse::polling_rate(&d.key, hw, None);
        println!("   read polling rate: {rate:?}");
        if !write {
            continue;
        }
        if let Some(cur) = rate {
            if let Some(&other) = profile.polling_rates.iter().find(|&&r| r != cur) {
                let t = std::time::Instant::now();
                println!("   set polling {other}: {:?} ({:?})", mouse::polling_rate(&d.key, hw, Some(other)), t.elapsed());
                println!("   set polling {cur} back: {:?}", mouse::polling_rate(&d.key, hw, Some(cur)));
            }
        }
        if let Some(dpi) = d.dpi.as_ref().filter(|_| profile.dpi.is_some_and(|o| o.resizable)) {
            let count = dpi.stages.len();
            let value = dpi.stages.iter().map(|s| s.1).max().unwrap_or(800).saturating_add(800).min(d.mouse.as_ref().and_then(|c| c.dpi).map_or(3200, |r| r.1));
            let t = std::time::Instant::now();
            let added = mouse::change_dpi(&d.key, hw, count, DpiDashboardChange::Add(value));
            println!("   add level {value}: {added:?} ({:?})", t.elapsed());
            if let Some(added) = added {
                let token = added.stages.last().map(|s| s.0).unwrap_or(0);
                println!("   remove level {token}: {:?}", mouse::change_dpi(&d.key, hw, added.stages.len(), DpiDashboardChange::Remove(token)));
            }
        }
    }
}
