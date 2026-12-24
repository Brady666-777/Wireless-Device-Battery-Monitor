//! Manual cable comparison for one HS5 receiver. Only the normal battery query is sent.
#![windows_subsystem = "windows"]

use batteryhub::drivers::atk_n9v2::{self as driver, SHARED_RECEIVER};
use batteryhub::hid::{self, HidColl, HidDev};
use std::fmt::Write;
use std::time::Duration;
use windows::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL, MessageBoxW};
use windows::core::{HSTRING, w};

type Frame = [u8; 64];
type Pair = [Frame; 2];

fn receiver(colls: &[HidColl], product: impl Fn(&HidColl) -> String) -> Result<&HidColl, &'static str> {
    let mut matching = colls.iter().filter(|c| (c.vid, c.pid) == SHARED_RECEIVER && driver::battery_channel(c) && driver::hs5_product(&product(c)));
    let c = matching.next().ok_or("Приёмник HS5 не найден. Проверьте подключение донгла 2,4 ГГц.")?;
    if matching.next().is_some() {
        return Err("Найдено несколько приёмников HS5. Оставьте один.");
    }
    Ok(c)
}

fn read(dev: &HidDev) -> Result<Frame, String> {
    // Keep unexpected battery headers for diagnosis instead of interpreting them as a level.
    let frame: Frame = dev
        .ask(driver::READ_BATTERY, driver::REPLY_MS, |r| if r.starts_with(&[0x55, 0x65]) || r.starts_with(&[0x55, 0x0A]) { r.try_into().ok() } else { None })
        .ok_or("Нет 64-байтного ответа. Проверьте, остались ли наушники включены и подключены к донглу.")?;
    match driver::parse_hs5(&frame) {
        Some(driver::Reply::Battery(..)) => Ok(frame),
        Some(driver::Reply::Off) => Err("Донгл сообщил об отключении наушников (55 0A).".into()),
        None => Err(format!("Неизвестный ответ {:02X?}. Заряд не определён.", &frame[..6])),
    }
}

fn capture(path: &mut Option<String>) -> Result<Pair, String> {
    let colls = hid::enum_hid();
    let c = receiver(&colls, hid::product_string)?;
    if path.get_or_insert_with(|| c.path.clone()) != &c.path {
        return Err("Приёмник изменился. Оставьте исходный донгл подключённым.".into());
    }
    let dev = HidDev::open(c).ok_or("Не удалось открыть приёмник.")?;
    let first = read(&dev)?;
    std::thread::sleep(Duration::from_millis(500));
    Ok([first, read(&dev)?])
}

fn compare(samples: &[Pair; 3]) -> String {
    let mut out = String::from("HS5 · 10D6:B011 · FF90:0001 · 55 65 01 · 6 × 64 байта\n");
    for (label, pair) in ["Без кабеля", "С кабелем", "Снова без кабеля"].into_iter().zip(samples) {
        let _ = writeln!(out, "{label}  {}% / {}%", pair[0][3], pair[1][3]);
    }
    let mut changed = 0;
    let mut candidates = 0;
    for i in 0..64 {
        if i == 3 || samples.iter().flatten().all(|r| r[i] == samples[0][0][i]) {
            continue;
        }
        changed += 1;
        let [[a, b], [c, d], [e, f]] = samples.each_ref().map(|p| [p[0][i], p[1][i]]);
        let follows_cable = a == b && c == d && a != c && a == e && e == f;
        candidates += usize::from(follows_cable);
        if changed <= 16 {
            let mark = if follows_cable { "*" } else { "" };
            let _ = writeln!(out, "0x{i:02X}  {a:02X}/{b:02X} → {c:02X}/{d:02X} → {e:02X}/{f:02X} {mark}");
        }
    }
    if changed > 16 {
        let _ = writeln!(out, "Показаны первые 16 из {changed} изменений.");
    }
    if changed == 0 {
        out.push_str("Кроме поля процента все байты совпали.\n");
    } else {
        let _ = writeln!(out, "Смещения от нуля. * Совпали с подключением кабеля — {candidates}.");
    }
    out.push_str("Статус зарядки не подтверждён.");
    out
}

fn main() {
    let title = w!("BatteryHub · HS5 Charge Check");
    let mut path = None;
    let mut samples = [[[0; 64]; 2]; 3];
    for (i, action) in [
        "Закройте BatteryHub через трей. Включите наушники. Отсоедините от них кабель зарядки.",
        "Подключите кабель зарядки к наушникам. Убедитесь, что зарядка началась.",
        "Снова отсоедините кабель зарядки от наушников.",
    ]
    .iter()
    .enumerate()
    {
        let text = format!("Шаг {} из 3\n\n{action}\n\nОставьте донгл подключённым. Подождите 5 секунд и нажмите ОК для двух чтений заряда.", i + 1);
        if unsafe { MessageBoxW(None, &HSTRING::from(text), title, MB_OKCANCEL) } != IDOK {
            return;
        }
        match capture(&mut path) {
            Ok(pair) => samples[i] = pair,
            Err(error) => {
                let message = format!("Шаг {} из 3\n{error}\nСравнение не завершено. Ctrl+C копирует сообщение.", i + 1);
                unsafe { MessageBoxW(None, &HSTRING::from(message), title, MB_OK) };
                return;
            }
        }
    }
    let message = format!("{}\n\nCtrl+C копирует отчёт.", compare(&samples));
    unsafe { MessageBoxW(None, &HSTRING::from(message), title, MB_OK | MB_ICONINFORMATION) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentage_change_is_not_a_flag() {
        let mut a = [0; 64];
        a[..4].copy_from_slice(&[0x55, 0x65, 1, 0x11]);
        let mut b = a;
        b[3] = 0x25;
        let result = compare(&[[a; 2], [b; 2], [b; 2]]);
        assert!(result.contains("17%") && result.contains("37%") && result.contains("все байты совпали"));
    }

    #[test]
    fn compares_last_byte_and_rejects_jitter_and_non_reversing_changes() {
        let mut s = [[[0; 64]; 2]; 3];
        for r in &mut s[1] {
            r[63] = 1;
            r[20] = 7;
        }
        s[2][0][20] = 7;
        s[1][0][10] = 2;
        let result = compare(&s);
        assert!(result.contains("0x3F  00/00 → 01/01 → 00/00 *"));
        assert!(result.contains("кабеля — 1."));
    }

    #[test]
    fn requires_a_single_matching_receiver() {
        let c = HidColl { vid: 0x10D6, pid: 0xB011, usage_page: 0xFF90, usage_id: 1, input_len: 64, output_len: 64, ..Default::default() };
        assert!(receiver(std::slice::from_ref(&c), |_| "HS5".into()).is_ok());
        assert!(receiver(std::slice::from_ref(&c), |_| "Havit".into()).is_err());
        assert!(receiver(&[c.clone(), c.clone()], |_| "HS5".into()).is_err());
        assert!(receiver(&[HidColl { usage_page: 0xFF82, ..c }], |_| "HS5".into()).is_err());
    }
}
