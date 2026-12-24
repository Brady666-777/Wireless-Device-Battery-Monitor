//! Reserve contiguous Explorer buttons for the original interactive strip. Never place it across
//! someone else's button, an overflow popup, or an incomplete reservation.
use super::*;
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};

const COUNT: usize = 8;
const FIRST_ID: u32 = 0xBC00_0010;

#[derive(Default)]
pub(super) struct Reservation {
    added: [bool; COUNT],
    layout: Option<(isize, i32, i32)>,
    failed_since: Option<Instant>,
    blocked: bool,
}

impl Reservation {
    fn data(owner: HWND, slot: usize) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: owner, uID: FIRST_ID + slot as u32, ..Default::default() }
    }

    pub fn clear(&mut self, owner: HWND) {
        self.release_from(owner, 0);
        self.layout = None;
        self.failed_since = None;
        self.blocked = false;
    }

    fn release_from(&mut self, owner: HWND, keep: usize) {
        for (slot, added) in self.added.iter_mut().enumerate().skip(keep) {
            if *added && unsafe { Shell_NotifyIconW(NIM_DELETE, &Self::data(owner, slot)) }.as_bool() {
                *added = false;
            }
        }
    }

    fn rect(owner: HWND, taskbar: HWND, slot: usize) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: owner, uID: FIRST_ID + slot as u32, ..Default::default() };
        unsafe { Shell_NotifyIconGetRect(&id) }.ok().map(|r| flipped(taskbar, r))
    }

    pub fn left(&mut self, owner: HWND, taskbar: HWND, tray: RECT, width: i32) -> Option<i32> {
        // The strip renderer uses a one-pixel canvas when there are no visible items.
        if width <= 1 {
            self.clear(owner);
            return None;
        }
        // Start with Explorer's usual 32-DIP button, then use the actual button on this taskbar.
        let estimate = ((unsafe { GetDpiForWindow(taskbar) } as i32 * 32 + 48) / 96).max(1);
        let layout = (taskbar.0 as isize, width, estimate);
        if self.layout != Some(layout) {
            self.layout = Some(layout);
            self.failed_since = None;
            self.blocked = false;
        }
        if self.blocked {
            self.release_from(owner, 0);
            return None;
        }
        let left = (|| unsafe {
            let button = Self::rect(owner, taskbar, 0)
                .filter(|r| r.left >= tray.left - 1 && r.right <= tray.right && r.top >= tray.top && r.bottom <= tray.bottom && r.right > r.left)
                .map_or(estimate, |r| r.right - r.left);
            let Some(count) = needed_slots(width, button) else {
                self.blocked = true;
                return None;
            };
            self.release_from(owner, count);
            if self.added[..count].contains(&false) {
                // Monochrome AND=1, XOR=0 leaves the taskbar background untouched.
                let icon = CreateIcon(None, 16, 16, 1, 1, [0xff; 32].as_ptr(), [0; 32].as_ptr()).ok()?;
                for (slot, added) in self.added.iter_mut().enumerate().take(count) {
                    if *added { continue; }
                    let mut d = Self::data(owner, slot);
                    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
                    d.uCallbackMessage = WM_TRAY;
                    d.hIcon = icon;
                    ui::fill_wide(&mut d.szTip, &format!("BatteryHub widget {}/{}", slot + 1, COUNT));
                    *added = Shell_NotifyIconW(NIM_ADD, &d).as_bool();
                }
                let _ = DestroyIcon(icon);
            }
            let mut storage = [RECT::default(); COUNT];
            let slots = &mut storage[..count];
            for (i, r) in slots.iter_mut().enumerate() {
                *r = Self::rect(owner, taskbar, i)?;
            }
            slots.sort_by_key(|r| r.left);
            let first = slots[0];
            let end = slots[count - 1].right;
            if first.left < tray.left - 1 || end > tray.right || first.top < tray.top || first.bottom > tray.bottom || end - first.left < width
                || slots.iter().any(|r| r.right <= r.left || r.top != first.top || r.bottom != first.bottom)
                || slots.windows(2).any(|pair| (pair[1].left - pair[0].right).abs() > 1) {
                return None;
            }
            let mut p = POINT { x: first.left + (end - first.left - width) / 2, y: first.top };
            to_bar(taskbar, &mut p);
            Some(p.x)
        })();
        if left.is_some() {
            self.failed_since = None;
        } else if self.blocked || self.failed_since.get_or_insert_with(Instant::now).elapsed().as_secs() >= 2 {
            self.blocked = true;
            self.release_from(owner, 0);
        }
        left
    }
}

fn needed_slots(width: i32, button: i32) -> Option<usize> {
    let count = (width as usize).div_ceil(button as usize);
    (count <= COUNT).then_some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_only_the_buttons_the_strip_needs() {
        assert_eq!(needed_slots(74, 40), Some(2));
        assert_eq!(needed_slots(80, 40), Some(2));
        assert_eq!(needed_slots(81, 40), Some(3));
        assert_eq!(needed_slots(147, 40), Some(4));
        assert_eq!(needed_slots(39, 40), Some(1));
        assert_eq!(needed_slots(180, 40), Some(5));
        assert_eq!(needed_slots(206, 40), Some(6));
        assert_eq!(needed_slots(320, 40), Some(8));
        assert_eq!(needed_slots(321, 40), None);
        assert_eq!(needed_slots(80, 32), Some(3));
    }
}
