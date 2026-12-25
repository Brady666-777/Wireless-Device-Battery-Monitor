//! The players' names and icons for the list to choose from, as Windows shows them itself. A
//! picture is kept in the add-on's folder: a player that is closed has its icon too.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapEncoder, BitmapPixelFormat};
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};
use windows::core::{HSTRING, Interface, Result};

/// What is known of a player: its name in Windows, and its picture's path in the add-on's folder.
#[derive(Clone, Default)]
pub struct Face {
    pub name: Option<String>,
    pub icon: Option<String>,
}

#[derive(Default)]
pub struct Faces(HashMap<String, (bool, Face)>);

impl Faces {
    /// The face of the player `id`. `exe`: where its program is, while it runs. Each is looked for
    /// once, and again when its program turns up.
    pub fn of(&mut self, folder: &Path, id: &str, exe: Option<PathBuf>) -> Face {
        if let Some((ran, face)) = self.0.get(id)
            && (*ran || face.icon.is_some() || exe.is_none())
        {
            return face.clone();
        }
        let file = format!("icons/{}.png", file_name(id));
        let app = (!id.starts_with("exe:")).then(|| item(&format!("shell:AppsFolder\\{id}")).ok()).flatten();
        let name = app.as_ref().and_then(|a| unsafe {
            let text = a.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
            let name = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast()));
            name.filter(|n| !n.is_empty())
        });
        let mut there = folder.join(&file).is_file();
        if !there {
            let of_exe = || exe.as_ref().and_then(|p| item(&p.to_string_lossy()).ok());
            let png = app.as_ref().and_then(|a| picture(a).ok()).or_else(|| picture(&of_exe()?).ok());
            there = png.is_some_and(|png| std::fs::create_dir_all(folder.join("icons")).and_then(|_| std::fs::write(folder.join(&file), png)).is_ok());
        }
        let face = Face { name, icon: there.then_some(file) };
        self.0.insert(id.to_owned(), (exe.is_some(), face.clone()));
        face
    }
}

/// `id` as a file's name: letters and numbers stay.
fn file_name(id: &str) -> String {
    id.strip_prefix("exe:").unwrap_or(id).chars().take(80).map(|c| if c.is_alphanumeric() { c } else { '_' }).collect()
}

fn item(name: &str) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(name), None) }
}

/// The item's icon as a PNG.
fn picture(item: &IShellItem) -> Result<Vec<u8>> {
    let (mut px, mut w, mut h) = pixels(item, 96)?;
    // A program with small icons only: Windows puts a frame around it, but not at its own size.
    if framed(&px, w) {
        (px, w, h) = pixels(item, 32)?;
    }
    round(&mut px, w, h);
    let stream = InMemoryRandomAccessStream::new()?;
    let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId()?, &stream)?.join()?;
    encoder.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied, w as u32, h as u32, 96.0, 96.0, px.as_flattened())?;
    encoder.FlushAsync()?.join()?;
    stream.Seek(0)?;
    let reader = DataReader::CreateDataReader(&stream)?;
    let mut png = vec![0; reader.LoadAsync(stream.Size()? as u32)?.join()? as usize];
    reader.ReadBytes(&mut png)?;
    Ok(png)
}

fn pixels(item: &IShellItem, side: i32) -> Result<(Vec<[u8; 4]>, i32, i32)> {
    unsafe {
        let bitmap = item.cast::<IShellItemImageFactory>()?.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)?;
        let mut b = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _));
        let (w, h) = (b.bmWidth.clamp(0, 512), b.bmHeight.clamp(0, 512));
        let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        let mut px = vec![[0u8; 4]; (w * h) as usize];
        let dc = GetDC(None);
        let got = GetDIBits(dc, bitmap, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bitmap.into());
        if got == 0 || w == 0 {
            return Err(windows::core::Error::empty());
        }
        Ok((px, w, h))
    }
}

fn framed(px: &[[u8; 4]], w: i32) -> bool {
    px.first().is_some_and(|p| p[3] > 0) && px.get((4 * w + 4) as usize).is_some_and(|p| p[3] == 0)
}

/// An icon that fills its square to the corners gets round ones; one with a shape of its own stays.
fn round(px: &mut [[u8; 4]], w: i32, h: i32) {
    let (dx, dy) = (w / 32, h / 32);
    if [(dx, dy), (w - 1 - dx, dy), (dx, h - 1 - dy), (w - 1 - dx, h - 1 - dy)].iter().any(|c| px[(c.1 * w + c.0) as usize][3] < 200) {
        return;
    }
    let r = w.min(h) as f32 * 0.23;
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (ox, oy) = ((r - cx).max(cx - (w as f32 - r)).max(0.0), (r - cy).max(cy - (h as f32 - r)).max(0.0));
            let keep = (r - ox.hypot(oy) + 0.5).clamp(0.0, 1.0);
            for v in &mut px[(y * w + x) as usize] {
                *v = (*v as f32 * keep) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_square_gets_round_corners() {
        let mut full = vec![[255u8; 4]; 64 * 64];
        round(&mut full, 64, 64);
        assert_eq!((full[0][3], full[32 * 64 + 32][3], full[32][3]), (0, 255, 255));
        let mut shaped = vec![[255u8; 4]; 64 * 64];
        shaped[2 * 64 + 2] = [0; 4];
        let before = shaped.clone();
        round(&mut shaped, 64, 64);
        assert!(shaped == before);
    }

    #[test]
    fn a_program_has_a_picture_and_its_file_a_plain_name() {
        assert_eq!(file_name("Spotify_x!Spo/..\\t"), "Spotify_x_Spo____t");
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let png = picture(&item("C:\\Windows\\explorer.exe").unwrap()).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let mut px = vec![[0u8; 4]; 32 * 32];
        px[0] = [9; 4];
        assert!(framed(&px, 32) && !framed(&vec![[9; 4]; 32 * 32], 32) && !framed(&[], 0));
    }
}
