//! What the add-on offers BatteryHub besides what it says: its manifest and the volume command.
/// What BatteryHub shows of this add-on in its settings and menus (see src/addons/widget.rs).
///
/// # Safety
/// `buf` has room for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_manifest(buf: *mut u8, cap: usize) -> usize {
    const TEXT: &str = r#"{
 "name":"Music","description":"What is playing, with the player's buttons","icon":"E8D6",
 "offers":{"settings":true,"shortcuts":true,"scroll":true,"show":true,"position":true,"lock":true,"hover":false,"click":true,"network":true},
 "actions":[{"command":"play","name":"Play or pause"},{"command":"next","name":"Next track"},{"command":"previous","name":"Previous track"}],
 "settings":[
  {"kind":"choose","key":"MusicApp","glyph":"E8D6","name":"Show music from","auto":"Automatic"},
  {"kind":"toggle","key":"MusicHideIdle","glyph":"ED1A","name":"Hide the widget when nothing plays","default":0},
  {"kind":"cycle","key":"MusicFps","glyph":"E916","name":"Animation frames per second","values":[15,30,60,120],"suffix":" FPS","default":60},
  {"kind":"toggle","key":"MusicButtonAnimation","glyph":"E768","name":"Animate the buttons","default":1},
  {"kind":"toggle","key":"MusicLyrics","glyph":"E8F1","name":"Show song lyrics","default":0},
  {"kind":"cycle","key":"MusicLyricsApart","glyph":"E8A9","name":"Lyrics","values":[0,1],"names":["In the music widget","Separate widget"],"default":0},
  {"kind":"toggle","key":"MusicLyricsHide","glyph":"ED1A","name":"Hide the lyrics when a song has none","default":0},
  {"kind":"toggle","key":"MusicCovers","glyph":"E91B","name":"Sharper covers in full screen","default":0},
  {"kind":"wheel","key":"MusicScroll","glyph":"E767","name":"Volume: hold the key and scroll over the music","default":1},
  {"kind":"toggle","key":"MusicMute","glyph":"E74F","name":"Mute: hold the key and click the wheel over the music","default":0}],
 "note":"The music widget shows what plays in the player you choose. Lyrics and sharper covers are fetched only if you switch them on.",
 "asks":[{"key":"MusicLyrics","name":"Song lyrics","about":"Show the words of the song that plays, line by line. They come from lrclib.net, which is sent the song's title, artist and length. Nothing else is sent."},{"key":"MusicCovers","name":"Sharper covers in full screen","about":"Look for a larger picture when the player gives a small one. It comes from Apple's iTunes search, which is sent the song's title and artist. Nothing else is sent."}],
 "widgets":[{"key":"music","name":"Music","glyph":"E8D6","draw":true},{"key":"lyrics","name":"Lyrics","glyph":"E8F1","draw":true,"setting":"MusicLyricsApart"}],
 "wheel":{"command":"volume","key":"MusicScroll","default":1,"click":"mute","click_key":"MusicMute"}}"#;
    let n = TEXT.len().min(cap);
    unsafe { std::ptr::copy_nonoverlapping(TEXT.as_ptr(), buf, n) };
    n
}
