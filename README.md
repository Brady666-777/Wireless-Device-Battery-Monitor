<p align="center"><img src="res/batteryhub.png" width="112" alt="BatteryHub icon"></p>

<h1 align="center">BatteryHub v3.0</h1>

<p align="center">
<b>An ultra-lightweight Rust implementation of BatteryHub for Windows.</b><br>
Battery levels of your wireless mouse, headset, keyboard and controller, right on the taskbar,<br>
in <b>about 1.5 MB of RAM</b> without add-ons.
</p>

<h3 align="center">🌐 <a href="https://ferloom.lol/batteryhub/">Website: ferloom.lol/batteryhub</a></h3>

<p align="center">
<a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/ferloom/Wireless-Device-Battery-Monitor?label=download&logo=windows" alt="Latest release"></a>
<a href="../../releases"><img src="https://img.shields.io/github/downloads/ferloom/Wireless-Device-Battery-Monitor/total?label=downloads&logo=github" alt="Total downloads"></a>
<a href="../../actions/workflows/ci.yml"><img src="../../actions/workflows/ci.yml/badge.svg" alt="CI"></a>
<img src="https://img.shields.io/badge/written%20in-Rust-dea584?logo=rust" alt="Written in Rust">
<img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="GPL-3.0">
<a href="https://discord.gg/aVp2E7a9tb"><img src="https://img.shields.io/badge/chat-Discord-5865F2?logo=discord&logoColor=white" alt="Discord"></a>
<a href="https://ferloom.lol/donate"><img src="https://img.shields.io/badge/support-donate-191C1F" alt="Support BatteryHub"></a>
</p>

<h3 align="center">Authors</h3>

<table align="center">
<tr>
<td align="center" width="190"><a href="https://github.com/ferloom"><img src="https://github.com/ferloom.png?size=96" width="64" height="64" alt="ferloom"><br><b>ferloom</b></a><br><sub>Main creator and developer</sub></td>
<td align="center" width="190"><a href="https://github.com/s1xrr"><img src="https://github.com/s1xrr.png?size=96" width="64" height="64" alt="s1xrr"><br><b>s1xrr</b></a><br><sub>UI creator, helps develop device support</sub></td>
<td align="center" width="190"><a href="https://github.com/ner0nch"><img src="https://github.com/ner0nch.png?size=96" width="64" height="64" alt="ner0nch"><br><b>ner0nch</b></a><br><sub>UI creator, helps develop device support</sub></td>
<td align="center" width="190"><b>Claude</b><br><sub>AI developer (Anthropic)</sub></td>
</tr>
</table>

<p align="center">...and <a href="#contributors">everyone who helped</a> with code, devices and tests.</p>

<p align="center">
<img src="res/screenshot-dashboard.png" width="760" alt="The dashboard: four devices with their levels and charts, the chosen mouse at 30%, 30 h left, and its last 24 hours"><br><br>
<img src="res/screenshot-taskbar.png" width="308" alt="BatteryHub on the Windows 11 taskbar: graphics card 11%, network speed, RAM 78%, headset 49%, mouse 48%"><br><br>
<img src="res/screenshot-cards.png" width="760" alt="Hover cards of headphones with noise control, a keyboard's charge and earbuds with their case: level, time left, the last 12 hours and a forecast">
</p>

<details>
<summary><b>More pictures: the Music add-on, settings</b></summary>
<p align="center">
<img src="res/screenshot-music.png" width="720" alt="The looks of the music widget off the taskbar, with the lyrics of the song"><br><br>
<img src="res/screenshot-addons.png" width="720" alt="The Music add-on's settings"><br><br>
<img src="res/screenshot-settings.png" width="720" alt="Settings: the version and build, updates, links and battery reading">
</p>
</details>

<p align="center"><b>Questions, ideas or help: join the <a href="https://discord.gg/aVp2E7a9tb">BatteryHub Discord</a>.</b></p>

> [!CAUTION]
> ## BatteryHub is FREE. Never pay for it.
> **BatteryHub is free and will always stay free. Nobody should ever pay for it.**
>
> **If you paid someone for BatteryHub, you were scammed: ask them for a refund**, and report the seller where you bought it.
>
> Why this notice is here: the team found people **selling BatteryHub for money**. The owners never sold it and never would. That is also why the program says it is free after a new installation, and in its *Help* menu.
>
> The only official place to get it is this GitHub page: **[download the latest release](../../releases/latest)**. A [tip](https://ferloom.lol/donate) is always voluntary, never required.

> [!IMPORTANT]
> **This is a recode of krisgfx9/Wireless-Device-Battery-Monitor** (the C++ BatteryHub by krisgfx9), not a fork and not the original.
> It rewrites the original in Rust. The idea, the look of the taskbar strip and the device protocols all come from the original project, and the credit for them goes to its authors.
>
> **The original is back on GitHub:** [krisgfx9/Wireless-Device-Battery-Monitor](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor). The krisgfx9 account, suspended on 22 November 2026, has been restored. The original author also has the [original C++ BatteryHub's Discord](https://discord.gg/NcjNt4yE3q).
>
> This recode is still **not the original**, but it **is supported and will stay supported**: it keeps being developed and updated, with new devices added from [device requests](../../issues).

---

## Contents

[Download](#download) · [Support the project](#support-the-project) · [Problem with a new version?](#problem-with-a-new-version-downgrade-and-report-it) · [Features](#features) · [Using it](#using-it) · [Your own language](#translations-create-your-own-language) · [Setup](#setup-install--update--uninstall) · [Resource usage vs. the original](#resource-usage-vs-the-original) · [Taskbar compatibility](#taskbar-compatibility) · [Supported devices](#supported-devices) · [Testing](#testing) · [Building](#building-from-source) · [Code signing policy](#code-signing-policy) · [Privacy](#privacy) · [Contributors](#contributors) · [License](#license)

## Download

Get **`BatteryHub-Taskbar-Setup-v3.0.exe`** (or the ARM64 one, see below) from the [**latest release**](../../releases/latest), run it and click **Install**.

- No administrator rights needed (per-user install).
- **Which file?** Normal PCs (Intel / AMD, x64): `BatteryHub-Taskbar-Setup-v3.0.exe`. Windows on ARM (Snapdragon and the like; *Settings → System → About → System type* says "ARM-based"): `BatteryHub-Setup-v3.0-arm64.exe`. Updates and *Install another version...* fetch the file of the same kind. The ARM64 build is made from the same source but has **not been tested on ARM hardware yet**; the CPU temperature there is the hottest thermal zone Windows reports (the whole chip's, not a core's), without a driver, and only where the PC has such zones.
- Already installed? Use *Check for updates...* in the right-click menu, or run the new setup and click **Update**.
- It does not interfere with the original C++ BatteryHub if you have that installed too.
- **Signed:** the program, the setup and the official add-ons are code-signed (see the [code signing policy](#code-signing-policy)). The certificate is new, so SmartScreen may still ask at first: *More info* → *Run anyway*.

## Support the project

BatteryHub is free and stays free. It is made by one person in their spare time, and every new device, fix and update takes hours of reading protocols and testing.

If BatteryHub is useful to you, a small tip helps a lot: it **lets me spend more time on it, so new devices and updates come faster**, and it supports me directly. Any amount is appreciated, thank you!

<p align="center">
<a href="https://ferloom.lol/donate"><img src="https://img.shields.io/badge/Donate-Support%20BatteryHub-191C1F?style=for-the-badge" alt="Support BatteryHub" height="40"></a><br>
<sub>Opens <a href="https://ferloom.lol/donate">ferloom.lol/donate</a></sub>
</p>

Not able to tip? Reporting a device, testing a new version or sharing BatteryHub helps just as much.

## Problem with a new version? Downgrade and report it

If something breaks after an update, you can always go back to an older version:

- **From v1.6 on:** right-click BatteryHub → *Install another version...* (or *Other versions...* in the setup window) lists every release from GitHub; pick one and click **Go back to ...**. It is downloaded and checked against its SHA-256 checksum like an update.
- **By hand:** open [**Releases**](../../releases), download the setup of an earlier version (e.g. `BatteryHub-Taskbar-Setup-v1.5.exe`) and run it. It finds the newer version you have installed and offers to reinstall with its own (older) version.

Your warning levels, device names, options and battery history are kept either way.

*Check for updates* never offers an older version, so the downgrade stays in place until you update again. Versions before v1.1 do not have *Check for updates*; to come back later, run the newer setup.

**Please also report the problem** in [**Issues**](../../issues/new) so it can be fixed in the next version. It helps to include:

- the version that has the problem and the one that works (both are shown at the top of the setup window);
- Windows version and taskbar (Windows 11, Windows 10, ExplorerPatcher: normal or small taskbar);
- your devices (e.g. "Logitech PRO 2 LIGHTSPEED on its receiver", "AirPods over Bluetooth");
- what happened and what you expected, ideally with a screenshot of the taskbar.

## Features

- **On the taskbar, next to the clock:** one icon and percentage per device (`🎧 27%  🖱 96%`), in the original's look (Segoe Fluent Icons, Segoe UI Variable, ClearType), following light / dark mode and DPI; optionally a small **connection icon** on the corner of the ring, or right after the percentage in the other styles (Wi-Fi with a bolt for LIGHTSPEED, Wi-Fi for Wi-Fi / 2.4 GHz, the Bluetooth logo for BT, plus USB / HID icons); it fades in when switched on. You can also use **your own ICO / PNG icon** per device.
- **Input method status** (off by default: right-click → *Widget* → *Show input method status*): tracks the foreground app's input method with low latency (80 ms polling plus immediate refresh on foreground window change), showing Windows-style labels such as `中拼` / `英拼` for Microsoft Pinyin, `中五` / `英五` for Microsoft Wubi, `中` / `英` for other Chinese IMEs, and `ENG` / `FRA` / `DEU` for non-IME keyboard layouts.
- **Hover a device** for a card with its name, level, **estimated time left** (or time to full while charging), connection and a chart of the **last 12 hours with now in the middle and a forecast of the next 12** (dashed; charging in blue), fading in and cross-fading between devices like the taskbar's window previews; the widget lights up like the taskbar's own buttons. *Card on click* (#439) is a separate option: it pins the card with a left click whatever the hover setting is, and the hover highlight goes off while the card is pinned or the mouse leaves.
- **Two connections of one device** (e.g. Bluetooth and 2.4 GHz of the same keyboard) can be joined from the device menu: one reading wins, and both connections share one history and statistics (#644). They can be separated again at any time, which brings back their settings and their history from before the join; joining two different kinds of device asks with a warning first. When two live connections show the same name, the app offers that join once per pair; the offer can be turned off in any device's right-click menu.
- **Move the mouse onto the card** and it stays open: along the chart it shows the time to the minute with the level then and its change over the hour before (the mouse wheel steps one minute), measured in the past and forecast ahead. The estimate is made from what has been measured so far, from a 2% drop over half an hour on, and gets more exact over time; once there is an hour of data with a 5% drop, the average of all measured stretches on battery is used, in which a stretch counts half as much for every week it lies back, so the figure follows how the device is used now. Readings that disagree have rules too: a sudden jump of the level (over 10% at once on a device that moves in small steps) is not counted as use, with three stretches or more one that drains over three times faster or slower than usual is left out, and when the rest still differs a lot the dashboard gives the time left with its range.
- **Earbuds** (AirPods, SteelSeries GameBuds): their own icon, with the bud that does not report (in its case, or off) greyed out; the taskbar shows both levels, or, from the device menu (*Earbuds battery layout*), left and right apart, with bars, in two lines (ring style: two rings) or only the lower percentage; the card shows each bud's level next to the name (`L 80%  R 75%`) and a chart per bud (left over right), and so does the dashboard. AirPods are re-read every 10 s, so a bud taken out of the case shows within seconds.
- **Evening charging reminder** (off by default: *Settings* → *System* → *Evening charging reminder*): from the hour you choose (16:00–23:00) until 4 in the morning it tells you once which device is at or below your level (20–70%) and not charging. *Not while playing* and *Not while watching a video* (both **on**) hold it back until the game or the video is over, and it waits until you are at the computer; a voice call does not hold it back.
- **Each device as its own widget**: the mouse, the headset and every other device get a widget of their own, to drag anywhere on its own. A widget you put somewhere by hand makes way for the taskbar's icons and comes back when they leave.
- **Move several at once** (*Settings* → *Taskbar* → *Move several at once*): tick the widgets, then pick where they go (right, next to the icons, left, before the icons) or *Where I click*, which makes them follow the mouse side by side until you click. *Reset widget positions* in the same menu puts every widget back next to the clock.
- **Device dashboard** (right-click a device → *Dashboard...*): a bar of all devices at the top to switch between them, level and state, a 24 h / 3-day / 7-day / 30-day chart with charging marked, the charge and discharge sessions, and statistics (typical battery life, time left, charge and discharge rates per hour). Where there is too little data it says so instead of guessing.
- **30-day battery history:** one point per change (at least every 10 minutes), kept 30 days, in `%LOCALAPPDATA%\BatteryHub\Taskbar\History.bin`. Times when BatteryHub was not running stay empty: nothing is filled in. Times are stored in UTC and shown in the time zone Windows is set to, so moving to another country or a daylight-saving switch does not shift the history.
- **Rename a device** (shown everywhere in BatteryHub only; the device itself is not changed).
- **Battery alerts** let you choose a Windows notification threshold per device (5% by default) independently of the icon colour, or turn the notification off. XInput controllers can also use a configurable vibration alert with a test button.
- **Charging at a glance:** green ⚡ while charging, blue ⚡ at 100%, red percentage at or below the device's warning level (earbuds: each bud on its own).
- **Colour by level** (optional, *Settings* → *Widget* → *Colour by level*): the percentage and the ring's arc turn green, yellow or red with the level: red at or below the device's warning level, yellow up to twice it, green above (with the default 15%: 0–15 / 16–30 / 31–100%). The icon keeps its own colour and on power the bolt stays green / blue; earbuds: each bud on its own.
- **Per-device warning level:** 50 / 40 / 30 / 20 / 15 / 10 / 5%.
- **Reacts at once** when a receiver, cable or Bluetooth device connects or disconnects, and within ~10 s when a headset on a 2.4 GHz dongle is switched on or off.
- **Refresh interval** of 1 / 5 / 10 / 30 minutes or 1 hour.
- **More monitors:** show the widget on all monitors, the main one only, or only one other monitor; on every taskbar it sits right next to that taskbar's clock and appears at the same moment.
- **Notification-area icons instead** (optional): one icon per device that Windows itself places, so it can be dragged between other tray icons and never overlaps other taskbar widgets.
- **Add-ons** (*Add-ons* in BatteryHub's window), each switched on, updated and removed on its own:
  - **Components:** CPU, GPU, RAM, temperatures and network speed, each a widget of its own with a card of the last five minutes. GPU load is the busiest engine of any graphics card, as Windows counts it for Task Manager; network speed counts active hardware adapters, without counting a VPN's virtual adapter twice.
  - **Music:** what is playing, with the player's buttons, in four looks off the taskbar or on the whole screen, and the song's lyrics if you switch them on.
  - **Microphone:** a click mutes and unmutes it.
  - **Your own:** an add-on is a small program in any language that tells BatteryHub what to show. The guide is [docs/ADDONS.md](docs/ADDONS.md). Unofficial add-ons are not checked by BatteryHub: use only those you trust.
- **Widgets anywhere:** drag a widget off the taskbar onto the desktop, join several into one, lock them, show them on every monitor or hide them in full screen. Drag one back to the taskbar to return it.
- **Mouse settings** in the device's window, for mice whose protocol is known: DPI stages, polling rate, lift-off distance, auto sleep and the low battery threshold. Only what the mouse offers on its current connection is shown, and a value counts as changed once the mouse confirms it. Most models were not tried on hardware here.
- **Keyboard settings:** key mapping and lighting on a PMO Wave 75 (over USB with its VIA firmware) and the MCHOSE G75 PRO V2.
- **Sony headphones:** noise cancelling, ambient sound or off, from the device's window.
- **Tests** for a mouse, a keyboard and a gamepad: buttons, scrolling, chatter, polling rate, stick drift. Input is read only while the window is in front.
- **28 colour themes**, 14 dark and 14 light, for the cards and windows.
- **Next to other taskbar widgets:** when another program places its own widget in the taskbar (network or CPU meters...), BatteryHub sits left of it instead of on top of it. The same goes for the taskbar's own items next to the clock, such as the Windows widgets (weather) button when the taskbar icons are aligned left; it never moves past the task buttons.
- **CPU and GPU temperatures** (in the *Components* add-on, off by default). The processor's temperature is not something Windows offers. Switching it on asks once for administrator rights: the add-on then installs the [PawnIO](https://pawnio.eu) driver with winget (unless you have it), in a window that shows the progress; if winget fails, it offers to open pawnio.eu so you can install the driver yourself, and a small helper in Program Files that only reads the temperature and runs only while the temperature is shown (AMD Zen and Intel; on ARM there is no driver to install: Windows' own thermal zones are read; *Remove the CPU temperature driver...* in the widget's menu or uninstalling BatteryHub removes both, PawnIO only if BatteryHub installed it). The graphics card's is read from Windows' graphics kernel, as Task Manager shows it, while the adapter is powered on and doing work.
- **Keep a device on the taskbar when it disconnects** (device menu, off by default): it stays, dimmed, with its last level.
- **Not enough room:** the widget first switches to the narrower ring style; only when that does not fit either does it hide, and with no room on any taskbar the levels become notification-area icons.
- **Different widgets per monitor:** with *Mirror other widgets* off, each monitor's widget has its own place, order, style, background, connection icons, CPU / GPU / RAM and shown devices.
- **Position and background:** move the widget further from the clock or up / down (presets, or in 10 px steps), and an optional plate behind it for transparent taskbars.
- **Start with Windows** and **automatic update check** switched on or off right from the menu.
- **Check for updates** from the menu, with a SHA-256-verified download.
- **23 languages** (English, বাংলা, Polski, Deutsch, Français, Español, Português (Brasil), Română, Italiano, Nederlands, Čeština, Magyar, Svenska, Русский, Українська, Türkçe, 日本語, 한국어, 简体中文, 繁體中文, Tiếng Việt, Bahasa Indonesia, ไทย), following the Windows display language or chosen in the menu, and **your own**: *Language → Create your own language...* writes a file with every text to translate (see [Your own language](#translations-create-your-own-language)).
- **Hide a device from the taskbar** (per device, from its menu): BatteryHub keeps monitoring it for battery alerts and history and lists it in the menu.
- **Your order:** drag a device along the widget to another place (the others slide aside), or use *Move left / Move right* in its menu; every device keeps its place, and a device seen for the first time starts on the far left.
- **Gone devices are forgotten:** a device not connected for 7 days loses its history, place, name and settings, so a device plugged in once does not stay around.
- **Reset measurements** of a device (its menu, or the dashboard): after a warning, its history and statistics are deleted and measuring starts again.
- **Delete device** (dashboard, disconnected devices): after a warning, BatteryHub forgets the device altogether: its history, statistics and settings. If it connects again, it shows up as new.
- **Not enough room on the taskbar?** When the widget would cover task buttons, it hides on that taskbar (each monitor on its own); when no taskbar has room, the levels move to notification-area icons, said in a notification the first time only, and the widget comes back as soon as there is room.
- **Windows 11 style menu:** the right-click menu is drawn like Windows 11's own context menus, dark or light like the taskbar.
- **Request support for a device** from the menu: pick a device that is not shown; the request is copied with what is needed to add it, and the device-requests forum on [Discord](https://discord.gg/ST5YWwcCxb) opens: make a new post for the device and paste it there.
- **Mouse DPI** on the hover card (Razer, Logitech), shown when the mouse is awake; *Settings → System → Mouse DPI on the hover card* turns it off, and mice are then not asked for it; *Show DPI on the hover card* in a mouse's own menu hides it for that mouse only. Razer: the on-board stages as chips, the one in use highlighted; a left click switches to a stage, a right click → *Modify DPI* edits its value (100–20000, stored on the mouse); tried on a Viper Ultimate by its author. Logitech (HID++ `2201` / `2202`, as [Solaar](https://github.com/pwr-Solaar/Solaar) uses them): the DPI in use next to 400 / 800 / 1600 / 3200, as far as the mouse supports them; a click sets one, *Modify DPI* takes any value (the nearest supported one is used). New and not tried on a Logitech mouse here; a mouse running its on-board profile may refuse the change.
- **Small:** about 1.5 MB of RAM (Task Manager "Memory") and 1.3 s of CPU time per minute without add-ons ([measured](#resource-usage-vs-the-original)).
- **One copy only:** starting BatteryHub again while it runs does nothing.
- **Left or right taskbar** (Windows 11): the widget becomes a column above the notification area, and the hover card opens beside the taskbar.
- **Safe fallback** to notification-area icons on an unknown Explorer layout.

## Using it

| On the strip | Meaning |
|---|---|
| **Red** percentage | At or below the device's warning level (default 15%) |
| **Yellow** / **green** percentage | With *Settings* ▸ *Widget* ▸ *Colour by level* on: up to twice the warning level / above it (the ring's arc too) |
| **Green ⚡** | Plugged in and charging |
| **Blue ⚡** | Plugged in and charged to 100% |
| Dimmed | Asleep (receiver still plugged in), showing the last known value |

Left click does nothing (on purpose: the strip stays out of the way). **Right click** opens the menu:

| Menu item | What it does |
|---|---|
| *Device name (level, state; earbuds: L: / R:)* ▸ | *Dashboard...* and *Settings*, the device's page under *My devices*: *Battery history*, *Statistics* (the dashboard on that tab), *Rename device...*, *Red warning at or below* 50 / 40 / 30 / 20 / **15** / 10 / 5%, *Battery alerts...* (notifications on at 5% by default, vibration off by default), *Red icon at the warning level* (off by default; earbuds: each bud on its own), *Icon colour* (the taskbar's, the brand's, e.g. Razer green or Logitech blue, six ready-made colours or your own), *Custom icon...* and *Use the built-in icon*, *Card background...* (a picture of your own behind this device's hover card, covered by the card colour at 30 / 45 / **60** / 75 % so the text stays readable; *Use the plain card background* brings the plain card back; *Card colour over the picture* sets the strength) (the reset entry is always listed and clickable once your icon is set; it is also a button in the dashboard; an ICO / PNG / BMP / GIF / JPEG file is scaled to the strip, card and dashboard, or to the centre of the ring; the built-in icon is used again if the file cannot be read), *Join with another connection* ▸ (two connections of one physical device become one; their readings, history, settings and the 7-day chart are combined under the chosen connection; a connection that is off right now can be chosen too, e.g. a receiver while the device is on Bluetooth, #818; *Separate the connections again* undoes it, but deletes their battery history; #644), and *Show on the taskbar* (**on** by default; turned off, the device leaves the strip, its tooltip and the hover card but stays in this menu, still read, with its history and battery alerts), *On hover* ▸ (*Card with details*, the default; *Only the name and level (tooltip)*, the short tooltip of the first versions, e.g. "Mouse: 80% (charging)"; or *Nothing* (only the highlight); plus *Battery chart on the card* and *Time left on the card*, both **on** by default), *Card on click* (separate from *On hover*: pin the card with a left click, #439; no hover highlight while it is pinned), *Battery only (no history, statistics or forecast)* (off by default; turning it on asks first, deletes the device's history and statistics, and from then on nothing is recorded or worked out for it, only its level is shown), *Glowing icon* (off by default: a soft glow around its icon, in the icon's colour), *Move left* / *Move right* (its place on the strip; dragging it there works too) and *Reset measurements...* (asks first, then deletes the device's history and statistics) |
| *Refresh devices* | Full rescan; devices that are gone disappear |
| *Refresh battery levels* | Reads the levels again |
| *Settings* ▸ *Taskbar* ▸ *Show the icon when no device is connected* | **On** by default: with no device the strip shows a grey battery, so there is always something to right-click. Turned off, the strip stays empty then and BatteryHub's own icon appears in the notification area instead (right-click it for this menu) |
| *Settings* ▸ *Widget* ▸ *Icons above percentages (narrower)* | **Off** by default. Each device's icon above its level, so the strip takes about half the width (when the taskbar is tall enough; by [DyAvr](https://github.com/DyAvr), #456) |
| *Settings* ▸ *Taskbar* ▸ *Show as notification-area icons (Windows arranges them)* | **Off** by default. Instead of the strip, one notification-area icon per device with its level drawn in it. Windows places these icons like any other: drag them to reorder or in and out of the hidden icons. New icons start hidden behind ^ (Windows 11 does that for every app): drag them onto the taskbar or turn them on in *Settings → Personalization → Taskbar → Other system tray icons* once; Windows remembers it per device |
| *Settings* ▸ *Taskbar* ▸ *Background behind taskbar text (for translucent taskbars)* | **Off** by default. A rounded plate in the taskbar's colour behind the widget, so it stays readable on a transparent taskbar (TranslucentTB, Windhawk Taskbar Styler...) |
| *Settings* ▸ *Widget* ▸ *Ring style* | **Off** by default. Each device as its icon inside a ring filled clockwise to its level: green on power, red when low (with *Colour by level*: the colour of the level), otherwise in the icon's colour; the level is spread over the arc left after the top gap opens (87% fills 87% of the visible ring, never the whole thing), and the top arc opens with rounded ends and a green bolt moves into the gap, with unplugging playing the same one-second animation backwards; a custom icon sits in the middle of the ring |
| *Settings* ▸ *Widget* ▸ *Show battery bar* | **Off** by default. A small bar of the level under the percentage, or in its place; with the ring style, beside the ring (by [huantuoshen-prog](https://github.com/huantuoshen-prog), #1012) |
| *Settings* ▸ *Widget* ▸ *Show battery percentage* | The level in figures: **on** by default, and **off** by default beside a ring (each style has its own choice). A level that is not known keeps its `?` |
| *Settings* ▸ *Widget* ▸ *Percentage text size* ▸ | 12 to 16 px (**13**), and *Bold percentage text* |
| *Settings* ▸ *Widget* ▸ *Captions for devices of the same kind* | **On** by default. With two or more devices of one kind on the strip, each icon gets up to 3 letters from the device's name in its corner (`MX`, `V2`; renaming the device changes them), or a number when the names don't tell them apart. Not in the ring style or on a vertical taskbar (asked for in #1026) |
| *Settings* ▸ *Widget* ▸ *Show connection icons* | **Off** by default. A single small icon on the lower right corner of the ring, where it takes no room, or right after the percentage in the other styles: Wi-Fi with a bolt for LIGHTSPEED, Wi-Fi for Wi-Fi / 2.4 GHz, the Bluetooth logo for BT, USB or HID glyphs for cable / HID. It fades in on enable and, on the ring, fades out on disable |
| *Settings* ▸ *Widget* ▸ *Charging animation* | **Off** by default. A green light passes over every charging device |
| *Settings* ▸ *Widget* ▸ *Colour by level (green, yellow, red)* | **Off** by default. The percentage and the ring's arc in the colour of the level: red at or below the device's warning level, yellow up to twice it, green above (default warning 15%: 0–15 / 16–30 / 31–100%). The icon keeps its colour, the bolt and the ring on power stay green / blue, each bud of earbuds on its own; CPU / GPU / RAM are not coloured. With *Mirror other widgets* off, each monitor's widget has its own setting |
| *Settings* ▸ *Taskbar* ▸ *Widget position* ▸ | **Right** (default, next to the clock), **Next to the icons** (right after the last task button, also when they are centred), **Before the icons** (right before the first task button; centred taskbar icons only) or **Left**: right after the last taskbar icon when they are aligned left, or at the taskbar's left end (after the widgets / weather button, never on top of it) when they are centred; it follows as icons come and go. Horizontal taskbars only; *Position on the taskbar* applies to the right side |
| *Settings* ▸ *Taskbar* ▸ *Position on the taskbar* ▸ | **Next to the notification area** or 20 to 200 px to the left of it (in 20 px steps), e.g. to make room for another taskbar widget (iCUE, network meters...). *Move 10 px left / right* at the bottom moves it in 10 px steps to any place (shown as *Custom*). **Change position** lets the widget follow the mouse anywhere along the taskbar; a click puts it down (right-click: back where it was). Also applies on other monitors (unless *Mirror other widgets* is off) |
| *Settings* ▸ *Taskbar* ▸ *Height on the taskbar* ▸ | 5 / 10 / 15 px up, **Centred**, or 5 / 10 / 15 px down; *Move 10 px up / down* at the bottom moves it in 10 px steps (up to 40 px, shown as *Custom*). Also applies on other monitors |
| *Settings* ▸ *Taskbar* ▸ *Show widget on* ▸ | Only with more than one monitor: *All monitors* / **Main monitor only** / *Display 2 (left) only*... The monitor is remembered by its identity, not its number; while it is unplugged the widget is on the main taskbar. Other monitors need *Show my taskbar on all displays* in Windows (taskbars of other programs, e.g. DisplayFusion, are not supported) |
| *Settings* ▸ *Taskbar* ▸ *Mirror other widgets* | **On** by default (with more than one monitor): every taskbar's widget has the same place, height and device order. Off: each taskbar's widget is on its own; right-click it on its monitor to change its place and height there, and drag its devices into an order of their own. Either way each widget is drawn for its own monitor's scaling and resolution |
| *Settings* ▸ *Taskbar* ▸ *Lock device positions* | **Off** by default. The devices can't be dragged on the strip or moved with *Move left / right* |
| *Add-ons* ▸ *Components* | Each sensor on or off, *Temperature unit* (**°C** or °F), *Turn red from* 60 to 90 °C or never (**80 °C**), and *Hover card shows the programs using the most* |
| *Settings* ▸ *System* ▸ *Disconnect idle Bluetooth controllers* ▸ | Drops the Bluetooth link of a gamepad with no button, stick or trigger input for 10, 15, 30 or 60 minutes (off by default); the pairing stays |
| *Settings* ▸ *System* ▸ *Refresh battery every* ▸ | **1 minute** / 5 / 10 / 30 minutes / 1 hour |
| *Settings* ▸ *System* ▸ *Refresh when a device connects or disconnects* | **On** by default; see below |
| *Settings* ▸ *System* ▸ *Pause battery reads while a game is full screen* | **Off** by default. When on, no reads while a full-screen or borderless full-screen program has the focus (they make some games stutter), one read as soon as it no longer does; low-battery alerts wait until then; *Refresh* in the menu still reads at once (#1036) |
| *Settings* ▸ *System* ▸ *Notify when fully charged* | One notification when a device seen charging becomes full (off by default) |
| *Settings* ▸ *System* ▸ *Low-battery sound* ▸ | **Off** by default. Plays a sound once when a device drops to 20% and once at 10% (again only after it has risen above 25% / 15%); not while charging, not for CPU / GPU / RAM. Windows' own *low battery* sound, or an imported `.wav`; *Test sound* and *Reset to Windows default*. By [huantuoshen-prog](https://github.com/huantuoshen-prog), #1013 |
| *Settings* ▸ *System* ▸ *Language* ▸ | **Windows language (...)** (the default, with the language it resolves to in brackets: the Windows *display* language, or English when BatteryHub has no translation for it), or one of the languages listed. The region and format setting (date, number format) does not count: with an English Windows and Polish formats, BatteryHub is in English until you pick *Polski*. *Create your own language...* and *Open the languages folder*: see [Your own language](#translations-create-your-own-language) |
| *Settings* ▸ *System* ▸ *Automatically start with Windows* | Adds or removes BatteryHub's autostart entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\BatteryHub Taskbar`) |
| *Settings* ▸ *System* ▸ *Automatically check for updates* | **Off** by default. When on, BatteryHub checks GitHub once, about 2 s after it starts (not while it runs; if the network is not up yet it tries again every 15 s, up to 8 times); if there is a new version you get the same question as with *Check for updates...* |
| *Settings* ▸ *System* ▸ *Install updates silently* | **Off** by default; needs the automatic check. When the check finds a new version, BatteryHub downloads it, verifies its SHA-256 checksum and installs it in the background: no question, no setup window, no "Update finished" message. Settings and autostart are kept. |
| *Help* ▸ *Check for updates...* | "No new updates", or "A new update is available: v1.1 → v1.x - update now?". *Yes* downloads the setup, checks it against the release's SHA-256 checksum and starts it; it updates and restarts BatteryHub, keeping your settings and autostart |
| *Help* ▸ *Install another version...* | Opens the setup's list of all releases on GitHub, to go back to an older one (or install a newer one) |
| *Help* ▸ *Request support for a device...* | Lists every device BatteryHub can see (HID, USB and Bluetooth; vendor-specific and audio devices first). Pick yours, check the name and type, add notes, and *Send* copies exactly what the window shows (name, type, your name (optional, the request is public), notes, vendor / product id, HID and USB interface summary, Windows build) and opens the device-requests forum on [BatteryHub's Discord](https://discord.gg/ST5YWwcCxb), where you make a new post for the device (its name as the title) and paste it; nothing is sent from the app. *Copy full report* copies the same plus the list of all devices. Also available as `batteryhub-taskbar.exe --report` |
| *Help* ▸ | Also *Go to the GitHub page*, *Join the Discord server*, *BatteryHub is free and will stay free* (opens the page for a voluntary tip), and the latest five releases: each opens its release notes on GitHub |
| *Exit* | Closes BatteryHub |

The hover card and the menu follow the taskbar theme (dark or light); the *Request support* window follows the Windows app theme.

**When a device comes or goes** (with *Refresh when a device connects or disconnects* on):

| Event | Shown after |
|---|---|
| USB receiver / cable plugged in or removed | ~1–3 s (Windows device notifications; every read also checks whether the set of HID devices changed) |
| Bluetooth device (AirPods, headphones, controllers) connects or disconnects | a few seconds (connections are checked every 3 s); AirPods only while connected to this PC |
| Headset on a 2.4 GHz dongle switched on or off | ~10 s (headset dongles are checked every 10 s) |
| Mouse / keyboard asleep, receiver still plugged in | stays, dimmed, with its last level |
| PC wakes up | a few seconds |

## Translations: create your own language

BatteryHub comes in 23 languages (the files are in [`lang/`](lang)). If yours is missing, or a translation is wrong, you can write your own in a few minutes, with no programming:

1. Right-click BatteryHub → *Settings* → *System* → *Language* → **Create your own language...**. A file `my-language.txt` is written to `%LOCALAPPDATA%\BatteryHub\Languages` and opens in Notepad. It lists every text of BatteryHub, one per line:

   ```
   @code = custom
   @name = My language
   @decimal = .

   Battery history = Battery history
   Charging = Charging
   {name}: battery at {level}% = {name}: battery at {level}%
   ```

2. Set **`@code`** to the language's code (e.g. `eo`, `ro`, `pt-PT`), **`@name`** to its own name (e.g. `Română`), as it should appear in the menu, and **`@decimal`** to its decimal separator: `.` (3.9 %/h) or `,` (3,9 %/h).
3. Translate the text **after** each `=`; leave the English text before it as it is. Keep `{placeholders}` such as `{name}` or `{level}` and `\n` (a line break) unchanged. A line left empty, or removed, shows the English text.
4. Save the file (UTF-8, Notepad's default), go to *Settings* → *System* → *Language* and pick your language. To see a change, pick it again.

**Fixing a built-in translation:** give the file the code of that language (e.g. `@code = pl`) and keep only the lines you want to change; they replace the built-in ones, everything else stays.

*Open the languages folder* in the same menu shows the folder with your files. They stay there across updates.

### Share your language

A finished or improved language can become part of BatteryHub for everyone:

- **As an issue (no Git needed):** open a [**new issue**](../../issues/new) titled e.g. *Language: Română*, attach your `.txt` file (drag it into the text box) and write which language it is, so it can be added in a next version.
- **As a pull request:** add the file to [`lang/`](lang) as `<code>.txt` (e.g. `lang/ro.txt`) and add it to the list of built-in languages in [`src/i18n.rs`](src/i18n.rs). `cargo test` checks that the file contains every text and keeps all placeholders.

## Setup: Install / Update / Uninstall

Since v1.6 the setup is a Windows 11 style window. It first checks what is on this PC (the installed version and where, whether it is running, the original C++ BatteryHub, which it never touches) and offers the one action that fits:

| Button | When | What it does |
|---|---|---|
| **Install** | not installed | Installs, with a Start menu shortcut, and the choices *Desktop shortcut*, *Start automatically when I sign in to Windows* and *Start BatteryHub when setup is done* |
| **Update to ...** | an older version is installed | Replaces the program and keeps your settings, history and autostart; restarts it if it was running |
| **Reinstall** | the same version is installed | Writes the program again (repairs a damaged install) |
| **Go back to ...** | a newer version is installed | Installs this setup's older version, keeping your settings |
| **Other versions...** | always | Lists every release on GitHub; the chosen one is downloaded, checked against its SHA-256 checksum and installed |
| **Uninstall...** | installed | Closes BatteryHub, removes its own per-user autostart entry, the shortcuts, files and the Settings → Apps entry. Your settings and battery history **stay** unless you tick *Also remove my settings and battery history* |

The new program file is written next to the old one, read back and checked (SHA-256) before it replaces it, so a failed write never leaves a broken install. Only BatteryHub processes started from the install folder are closed. *Show details* shows the log, also saved to `%TEMP%\BatteryHub-Setup.log`.

BatteryHub also appears in **Settings → Apps → Installed apps** (name, version, publisher, size), where *Uninstall* opens the same window.

Command line for scripts: `/install`, `/update`, `/uninstall`, `/S` (silent), `/autostart=yes|no`, `/desktop=yes|no`, `/nolaunch`, `/nonotify` (no "Update finished" message afterwards), `/purge` (uninstall: also remove settings and history), `/versions` (open the version list).

| Where the files go | |
|---|---|
| Program | `%LOCALAPPDATA%\Programs\BatteryHub\Taskbar\batteryhub-taskbar.exe`, plus `BatteryHub-Setup.exe` (a copy of the setup that *Uninstall* in Settings runs; a running program cannot delete itself, so uninstalling moves it to `%TEMP%\BatteryHub-Setup-uninstalled.exe`) |
| Settings → Apps entry | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\BatteryHub Taskbar` |
| Shortcuts | Desktop and `Start Menu\Programs\BatteryHub\BatteryHub Taskbar.lnk` |
| Settings | `HKCU\Software\BatteryHub\Taskbar`: `Thresholds` (per device), `RefreshMinutes`, `RefreshOnDeviceChange`, `SameNameJoinPrompt` (DWORD, 0 = no same-name offer, default on), `TaskbarOffset` (DWORD, gap from the clock in pixels), `TaskbarOffsetY` (DWORD, up / down shift in pixels, + = down), `WidgetMonitor` (`all`, `main` or a monitor id), `WidgetBackground`, `AutoCheckUpdates`, `SilentUpdates`, `NotificationIcons`, `ConnectionIcons` (DWORD), `History` (binary, last 24 hours of levels); per device also `IconFile` (path of a custom icon) and the `Merged` subkey (joined connections); `SameNameAsked` remembers pairs whose one-time join offer was already shown, each under its own subkey |
| Autostart | `HKCU\...\Run` → `BatteryHub Taskbar` (if you chose it) |

The original C++ BatteryHub uses different names (`Program Files\BatteryHub`, `HKCU\Software\WirelessBattery`, autostart `WirelessBattery`) and its files and settings are never touched. Only one of the two runs at a time: when both are started, BatteryHub asks which one to keep.

## Resource usage vs. the original

Both programs running **side by side on the same PC** (Windows 11 build 26300, x64, 12 threads, two monitors), the same devices connected, default refresh (every minute), sampled every 2 s for 2 minutes after 35 s to start, on 23 December 2026. BatteryHub ran twice: with its add-ons off, and with all three on (the processor's load on the taskbar, the music widget off it on both monitors). Method, raw samples and older runs: [bench/RESULTS.md](bench/RESULTS.md).

| | **BatteryHub (Rust) 3.0**, add-ons off | **BatteryHub (Rust) 3.0**, add-ons on | BatteryHub (C++) 1.1.5 |
|---|---:|---:|---:|
| **RAM in Task Manager** ("Memory" column), median | **1.54 MB** | 3.95 MB | 2.79 MB |
| RAM in Task Manager, average / max | **1.43 / 2.69 MB** | 3.61 / 5.39 MB | 2.74 / 3.56 MB |
| Working set incl. shared system DLLs | **5.32 MB** | 10.35 MB | 10.55 MB |
| Private bytes (commit) | **5.4 MB** | 10.1 MB | 6.4 MB |
| CPU time per minute | **1.27 s** | 1.81 s | 1.88 s |
| Of the whole processor | **0.18%** | 0.25% | 0.26% |
| Threads | **17** | 25 | 18 |
| Handles | 426 | 675 | **390** |
| Program file | 6,413 KB | 6,413 KB | **4,201 KB** |

The C++ version showed only the devices' batteries. Version 3.0 is heavier than 2.2 (0.44 MB and 0.44 s a minute on 30 November): it draws and moves the widgets itself on every monitor, and runs add-ons.

Since v2.0, on the same PC (a 12-thread processor):

- v2.2 keeps *Memory* in Task Manager under 1 MB: a small thread looks every 10 ms and hands back to Windows whatever goes over 0.7 MB, from the first moment. The pages come back from Windows' standby list without touching the disk, which costs a little processor time. What the program has committed (4 MB) stays the same. For moments of a few milliseconds a read can still hold up to 2 MB.
- With the PC sensors on (now the Components add-on): the graphics load now comes from Windows' graphics kernel, as in Task Manager, instead of NVIDIA's `nvml.dll`, which took about 20 MB at start. Each graphics card is asked once, and only about the engines in use. Measured with those sensors on, two monitors: 1 of 95 once-a-second looks was over 1 MB, at 1.06 MB (before: 28 MB at start, then 2.4 MB median); at start the busiest second took about 1.5% of the processor instead of 5–7%, later about 1.2 s of CPU time a minute.
- The release list of the *Help* menu and the automatic update check run in short-lived processes of their own, so the network libraries stay out of the widget.
- The taskbar is checked far less after windows open and close: with a window opened and closed every 15 s, CPU time went from 1.06 s to 0.17 s a minute.
- With the PC sensors on a nearly full taskbar, the widget could redraw itself in a loop (the code v2.0 shipped had it): reproduced at 58 s of CPU a minute, 0.55 s after the fix.

What keeps it small: the taskbar is looked at only when it can have changed, and in one call; settings are cached; Bluetooth LE is listened to only while reading; the device list is cached and rescanned only when it changes; only Bluetooth device nodes are enumerated; the Xbox input APIs and WinHTTP are loaded only when needed; the release list and the automatic update check run in processes that end right after; memory over 0.7 MB is handed back at once; Windows' segment heap.

**To be fair:** the original has brand colours and options this version doesn't have. Part of the difference is less code doing less work, not only the language.

## Taskbar compatibility

The strip is a small layered window placed inside the taskbar, left of the notification area, the same technique the original uses. It depends on Explorer's window layout, so BatteryHub checks it every second and falls back safely:

| Situation | What BatteryHub does |
|---|---|
| Windows 11, Windows 10, ExplorerPatcher (also the small Windows 10 taskbar) | Strip next to the clock; on the Windows 10 layout the task buttons are narrowed so they never slide under it |
| Explorer restarts | Recreates exactly one strip on the new taskbar (stray strip windows are removed every second) |
| Taskbar height, DPI or theme changes (e.g. after leaving full screen) | Re-renders the strip |
| Vertical taskbar (left or right, Windows 11) | Strip as a column above the notification area; the hover card opens beside the taskbar |
| Unknown Explorer layout, or the strip cannot be placed for 3 s | **One notification-area icon per device** (level drawn in the icon, a short tooltip and the same menu), back to the strip when possible |

### Place the interactive widget inside the notification area (Windows 11)

On a horizontal primary taskbar, the strip can occupy up to eight adjacent notification-area slots while keeping its usual hover cards and right-click menu. It releases spare slots as the strip gets narrower and adds them back when needed. To try this placement:

1. Turn off **Settings → Taskbar → Show as notification-area icons (Windows arranges them)**.
2. Set the DWORD `WidgetInsideTray` to `1` under `HKEY_CURRENT_USER\Software\BatteryHub\Taskbar`, then restart BatteryHub.
3. In Windows taskbar settings, enable the entries named `BatteryHub widget 1/8` through `8/8` as they appear. Keep the active slots together where you want the widget.

If the slots are hidden, separated, or too narrow for the strip, BatteryHub uses its usual placement. To release the slots and return to that placement, set `WidgetInsideTray` to `0` and restart BatteryHub.

## Supported devices

<a id="unsupported-devices"></a>

**[See the full list on the website: ferloom.lol/batteryhub/devices-list](https://ferloom.lol/batteryhub/devices-list)**

Search it by name, brand or VID:PID. It also lists the devices that can't be supported for now, and why.

Device not shown? Use *Request support for a device...* in the right-click menu (see above). More brands from the original project can be added as one file each in `src/drivers/`; pull requests are welcome (the ROCCAT, FNATIC BOLT and HyperX Cloud Flight drivers came from them). Devices can be excluded with `HKCU\Software\WirelessBattery\IgnoreDevices` (`VID:PID` list, the same setting as the original).

## Testing

- **Unit tests** (`cargo test --lib`) decode recorded device reports without the hardware: SteelSeries Arctis Nova status blocks, DualSense / DualShock 4 input reports, AirPods proximity broadcasts, Google Fast Pair battery fields, Logitech voltage curves and receiver grouping, and the report decoders of every vendor driver (frames taken from the protocol sources). They also cover the 24-hour history, the card's blur, when a device is removed or shown as asleep, warning levels, colours, menu ids, the GitHub release parser, SHA-256 and version comparison.
- The **setup** has its own tests (autostart matching never touches the original app, version handling).
- **CI** ([GitHub Actions](.github/workflows/ci.yml)) runs all tests and builds the program and the setup on every push.
- **Resource usage** is measured with [bench/compare.ps1](bench/compare.ps1) (two programs side by side) and [bench/measure.ps1](bench/measure.ps1).

## Building from source

Requirements: Rust 1.99 or newer (stable, MSVC toolchain; the crates use the 2024 edition) and Visual Studio Build Tools with the Windows SDK (`rc.exe` embeds the icon). The ARM64 setup also needs `rustup target add aarch64-pc-windows-msvc` and the Visual Studio component *MSVC ARM64/ARM64EC build tools*.

```powershell
.\build-release.ps1
```

This builds the official add-ons, the program, which knows the add-ons' checksums, and a setup with that program embedded (`installer/`, `BH_PAYLOAD_DIR`), for x64 and for ARM64 (native `aarch64-pc-windows-msvc`). It writes `release\BatteryHub-Taskbar-Setup-v3.0.exe`, `BatteryHub-Setup-v3.0-arm64.exe` and `SHA256SUMS.txt`, and the add-ons to `addons\dist\v3.0`. With `-Sign <thumbprint>` everything is signed with that certificate from your Windows certificate store. The version comes from the `VERSION` file (up to four parts, e.g. `1.0.1.1`).

| Path | Contents |
|---|---|
| `src/` | Library: HID layer, device drivers, BLE watcher, settings, update check, UI and setup helpers |
| `src/bin/taskbar.rs` | The taskbar program |
| `src/bin/json.rs` | `batteryhub-json`: one-shot JSON output for scripts and other apps |
| `installer/` | The setup (`src/setup.rs`) |
| `addons/` | The official add-ons, each a project of its own; `addons/dist/` holds the built files BatteryHub downloads |
| `docs/ADDONS.md` | How to write an add-on |
| `res/` | Icon (`make_icon.py` draws it), manifest, resource script, README screenshots |
| `bench/` | Resource measurement scripts and results |
| `.github/workflows/ci.yml` | CI: tests and builds on every push |
| `examples/list.rs` | Console diagnostics: `cargo run --example list -- --dump --ble`, `-- --update` |

### Reading battery levels from scripts

Build `batteryhub-json` separately from the setup. With Cargo's default target directory, run it from the repo root:

```powershell
cargo build --release --locked --bin batteryhub-json
.\target\release\batteryhub-json.exe
```

The program prints one JSON array and exits. Each device's `measuredAt` is the battery timestamp in Unix seconds, or `null` when BatteryHub has no timestamp for the reading. For cached data, this can be earlier than the CLI run. Use it alongside `connected` and `asleep` to decide whether to act on a reading.

## Code signing policy

**Version 3.0 is the first signed release;** 2.9 and older, and test builds, are not signed. From 3.0 on:

- **Committer, reviewer and approver:** [@ferloom](https://github.com/ferloom). Pull requests from anyone else are reviewed before they are merged, and every release is approved for signing by hand.
- Only files built from this repository are signed: the program, its setup and the official add-ons.
- Report a problem with a signed file in the [issues](../../issues).

## Privacy

BatteryHub has no telemetry, accounts or ads. Battery levels, history and settings stay on your PC.

It sends nothing about you or your devices, only its own version number. These are all its connections:

- **Release list for the *Help* menu**: read from GitHub when BatteryHub starts, and again when you open the menu, normally at most once an hour.
- **Updates and *Other versions...***: the version list, checksums and setups come from GitHub (`api.github.com`, `github.com` and GitHub's download servers). The update check at startup is off until you turn it on. GitHub sees your IP address, as with any download: [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
- **CPU temperature** (in the Components add-on, off by default): switching it on installs the [PawnIO](https://pawnio.eu) driver with Microsoft's winget, unless you have it.
- **Add-ons**: the official ones are downloaded from GitHub when you install them, and once after an update from 2.9 if you had the PC sensors on. With any installed, BatteryHub looks on GitHub for newer ones when it starts (*Update add-ons when BatteryHub starts*). The Music add-on has two switches that go online, both off until you turn them on. *Show song lyrics* sends the title, artist and length to [lrclib.net](https://lrclib.net). *Sharper covers in full screen* sends the title and artist to Apple's iTunes search, only when the player gives a small cover. An unofficial add-on is a program of its own and may use the internet: its page says so if its author declared it.
- **Links in the menu** (GitHub, Discord, tip page, speed test) open in your browser. A device request is only copied; you post it yourself.

## Contributors

BatteryHub is not made by one person alone. Thank you to everyone who helped!

- **[@Zhaoyi-ya](https://github.com/Zhaoyi-ya)**: OPPO / OnePlus / realme earbuds (#1280).
- **[@josete734](https://github.com/josete734)**: Lenovo Legion Go controllers (#1274).
- **[@Srenko](https://github.com/Srenko)**: IO Graphite 2 Pro Wireless, checked on hardware (#1266).
- **[@lishuoxyz](https://github.com/lishuoxyz)**: WLMOUSE Beast X 4K detection and charging (#1252).
- **[@008wudi](https://github.com/008wudi)**: Rainy 75 V2 push mode (#1246).
- **[@acyzh233](https://github.com/acyzh233)**: MCHOSE K99 (#1243).
- **[@karanshukla](https://github.com/karanshukla)**: YUNZII and Qwertykeys NEO keyboards shown as keyboards on Bluetooth (#1242).
- **[@gleisongdb](https://github.com/gleisongdb)**: Havit Houyi M4 Pro X, checked on hardware (#1230).
- **[@stavrosgiannis](https://github.com/stavrosgiannis)**: why autostart does nothing when set to run as administrator (#1217).
- **[@syumari](https://github.com/syumari)**: the Japanese translation and fixes for reading, start and the setup (#1210).
- **[@hotterinc](https://github.com/hotterinc)**: WEIKAV NUT108 (#1281).
- **[@mmaatteusz](https://github.com/mmaatteusz)**: Redragon K673 PRO (#1282).
- **[@nynja13](https://github.com/nynja13)**: AQIRYS Polaris Wireless and Genesis Zircon 880 Pro (#1290).
- **[@regueiroangel](https://github.com/regueiroangel)**: SteelSeries replies and warnings on quarter-step headsets (#1303), sleeping Razer mice keeping their last level (#1310).
- **[@serge-create](https://github.com/serge-create)**: Attack Shark G3 Pro and its USB cable, checked on hardware (#1320).
- **[@gjhwssg](https://github.com/gjhwssg)**: IQUNIX F97 (#1322).
- **[@wuxingx](https://github.com/wuxingx)**: AUSDOM mice (#1328).
- **[@Lbt777](https://github.com/Lbt777)**: XIBERIA K06S level (#1332).
- **[@SergiuDavid](https://github.com/SergiuDavid)**: QwertyKey QKM1, tested on hardware (#1337).
- **[@Junhao43](https://github.com/Junhao43)**: AULA SC580SE polling (#1351).
- **[@dll-ops](https://github.com/dll-ops)**: ATK 8K receiver `373B:111A`, protocol verified on hardware (#1041).
- **[@MengQingSSSS](https://github.com/MengQingSSSS)**: Rapoo VT3S V2, checked on hardware (#1037), and its false sleep state (#1130), device display options and defaults for new devices (#1145), click cards closing when the taskbar auto-hides.
- **[@yanghuiloong](https://github.com/yanghuiloong)**: CHERRY MX 8.3 on its USB cable, checked on hardware (#1050).
- **[@Rui0828](https://github.com/Rui0828)**: ASUS ROG Strix Go 2.4, checked against Armoury Crate (#1030).
- **[@yoru727](https://github.com/yoru727)**: iKBC W200 / W210, measured on hardware (#1019).
- **[@DCS-Vincent](https://github.com/DCS-Vincent)**: Rapoo V700DIY-75 (#1016).
- **[@huantuoshen-prog](https://github.com/huantuoshen-prog)**: wired ATK A9 Ultimate (#1011), the low-battery sound (#1013), the battery bar, percentage switch and text size (#1012), keeping the last level for a chosen time (#1131).
- **[@MatiasOrlandini](https://github.com/MatiasOrlandini)**: Logitech G435 reconnection and the charging estimate (#997).
- **[@enzorossi11](https://github.com/enzorossi11)**: Corsair Virtuoso RGB Wireless (#994).
- **[@varmeto](https://github.com/varmeto)**: the sources for the Edifier HECATE G3M Pro read (#508).
- **[@Galako](https://github.com/Galako)**: sitting left of the weather button (#866) and *Colour by level* (#867).
- **[@TrolekGaming](https://github.com/TrolekGaming)**: Dark Project ALU87A Onionite and Novus SE, GSky protocol (#860).
- **[@stefan1575](https://github.com/stefan1575)**: VXE MAD R (#865).
- **[@MonsterXia](https://github.com/MonsterXia)**: smooth edges on the hover card (#1164), the updater falling back when GitHub's API is rate limited (#1181).
- **[@tanoqirue](https://github.com/tanoqirue)**: DAREU A950GM over 2.4 GHz (#1158).
- **[@Randsome-Arisa](https://github.com/Randsome-Arisa)**: Rapoo MT760 on its receiver (#1196).
- **[@another-le](https://github.com/another-le)**: DELL MS420DS level scaling (#1189).
- **[@Planetes1mal](https://github.com/Planetes1mal)**: EWEADN S9Ultra V2 over USB (#1187), BlackShark V3 headsets shown offline when the link drops (#1202).
- **[@GooDAnDReaDY](https://github.com/GooDAnDReaDY)**: Sony WH-1000XM5 query (#868), network traffic totals and the speed test shortcut (#1119), video memory on the GPU card (#1153), Turtle Beach Stealth Pro II beside Swarm II (#1278, #1283), the hover delay (#1276), no longer keeping the PC awake (#1277), Rapoo VT3S Max (#1289), ROG Strix Morph 96 Wireless (#1285).
- **[@MoDGo3](https://github.com/MoDGo3)**: Mars68 PRO charging on its cable (#887).
- **[@zhixia11](https://github.com/zhixia11)**: Rapoo VT9 PRO charging (#897), the network speed widget (#1099, #1125), the network speed colour following the icon colour (#1184).
- **[@ncbachh](https://github.com/ncbachh)**: widgets that move with an auto-hidden taskbar (the idea of #902).
- **[@yacker05](https://github.com/yacker05)**: Corsair Harpoon RGB Wireless and Slipstream multipoint, tested on hardware (#611).
- **[@Phamzito](https://github.com/Phamzito)**: Rapoo VT3SE driver (#804).
- **[@ChOrd98](https://github.com/ChOrd98)**: Sony Gold and Platinum wireless headsets (#815).
- **[@whytomato](https://github.com/whytomato)**: Sony INZONE H9 II, tested on hardware (#794); in v2.1: eight notification-area slots (#862) and the phone battery from Phone Link (#864).
- **[@kvxshenyjbetxn](https://github.com/kvxshenyjbetxn)**: ATK 8K dongle 373B:1278, tested on hardware (#811).
- **[@a3k7dotmd](https://github.com/a3k7dotmd)**: Razer keyboard icons and the Bluetooth keyboard that vanished next to its receiver (#818, #819).
- **[@ri-v-al](https://github.com/ri-v-al)**: Red Square Airox SE and AJAZZ readings kept during sleep (#915), the measurement's age on the hover card (#919), translated labels (#920).
- **[@LysniakAndrii](https://github.com/LysniakAndrii)**: HATOR Pulsar 3 PRO (#914).
- **[@Demonica22](https://github.com/Demonica22)**: Keychron K10 HE ANSI, tested on hardware (#916).
- **[@byAmios](https://github.com/byAmios)**: HECATE G5 Max fixes (#929).
- **[@gyq180](https://github.com/gyq180)**: Razer DPI stages on the hover card, from their fork.
- **[@riyazalsodie](https://github.com/riyazalsodie)**: the Bangla (বাংলা) translation (#949).
- **[@ri-v-al](https://github.com/ri-v-al)**: CPU and NVIDIA GPU temperatures on the taskbar (#991).
- **[@highemissions](https://github.com/highemissions)**: the 8BitDo Ultimate 3C+ read, checked on the controller (#911).
- **[@igoredm](https://github.com/igoredm)**: `batteryhub-json` (#908).
- **feshuo** (Discord): the recordings behind AJAZZ AJ139P V3 MAX support.
- **[@Szczyglo07](https://github.com/Szczyglo07)**: the Genesis Zircon 660 capture (#425).
- **[@Develer12](https://github.com/Develer12)**: the Xbox Wireless Headset capture (#721).
- **[@1285644220](https://github.com/1285644220)**: found why Rapoo VT3 Max was hidden on battery (#424).
- **[@caster11-arc](https://github.com/caster11-arc)**: the ATK A9 Air+ report with its protocol (#940).
- **[@Jaredtf99](https://github.com/Jaredtf99)**: Bang & Olufsen Beoplay Portal (#1063).
- **[@JiaL12](https://github.com/JiaL12)**: G-Wolves WARG 8K (#1075).
- **[@seanluo-dev](https://github.com/seanluo-dev)**: MCHOSE V9 Turbo (#1055).
- **[@KimberlyWay](https://github.com/KimberlyWay)**: WAIZOWL OGM PRO V2, checked on hardware (#1092).
- **[@phfl0327](https://github.com/phfl0327)**: Delux M800, checked on hardware (#1093).
- **[@3nrgcw](https://github.com/3nrgcw)**: newer MCHOSE receivers left alone while the PC is idle (#1087).
- **[@LanRenLan](https://github.com/LanRenLan)**: taskbar overlap checks (#1076).
- **[@fadeinflames](https://github.com/fadeinflames)**: monitor selection (#944, #961), history, taskbar, alert and installer fixes (#1101), LEOBOG GM5 SE and LAMZU Aurora (#1103), Turtle Beach Stealth Pro II (#1218).
- **[@hrdcoreee](https://github.com/hrdcoreee)**: MADLIONS MAD G (#1122).
- **[@2965972825a-dotcom](https://github.com/2965972825a-dotcom)**: BIGBIG WON / Black Shark controllers (#1109).
- **[@Denofix](https://github.com/Denofix)**: measurement time in batteryhub-json (#1113).
- **[@IvaMeg](https://github.com/IvaMeg)**: hover highlight on a single device (#1108).
- **[@stranded-ER](https://github.com/stranded-ER)**: GameSir Nova Vision receiver (#1142).
- **[@AustinAatrox](https://github.com/AustinAatrox)**: Rapoo VT3 Pro V2 (#1146).
- **[@wsersigma228](https://github.com/wsersigma228)**: Sony WF-1000XM5 levels, Flydigi Direwolf 4 (#1147, #1148).
- **[@golxs](https://github.com/golxs)**: Logitech G522 on its cable, and the fix for its wrong level beside G HUB.
- **[@ferloom](https://github.com/ferloom)**: author and maintainer.
- **Claude (AI, by Anthropic)**: writes much of the code together with ferloom: drivers, the taskbar strip, the dashboard and the setup.
- **Daniel Gutschalk**: ROCCAT Syn Max Air headset driver.
- **[@Simdrom](https://github.com/Simdrom)**: Corsair Scimitar, Arctis Nova Pro Omni, dock battery (#189), Arctis GameBuds X and snappier card switching (#246), nine devices from TaskbarVitals and Joule (#311).
- **[@fevegit](https://github.com/fevegit)**: ASTRO A50 Gen 5, Pulsar XS-1 TenZ (#174).
- **[@BatuDege](https://github.com/BatuDege)**: NZXT Lift Elite (#184).
- **[@NeroHole](https://github.com/NeroHole)**: SinoWealth receivers, Redragon M602-KS (#111).
- **[@Bacurovisk](https://github.com/Bacurovisk)**: Logitech G321 LIGHTSPEED (#107), Portuguese (Brazil) and translatable connection names (#222, #237), decimal separator per language (#255), Logitech devices kept as one on LIGHTSPEED receivers (#602).
- **[@denwir](https://github.com/denwir)**: GameSir G7 Pro 8K, tested on hardware (#238); in v2.1: battery history, G435 and update-download fixes and hardening (#870–#880), MCHOSE G87 V3 and G75 PRO V2, Cyberlynx RX75 Pro (#889, #891–#893); after v2.2: edge-case fixes (#958) and marking disconnected devices in the dashboard (#960).
- **[@elcio96](https://github.com/elcio96)**: Smailwolf RS6, tested on hardware (#233), its checksum below 100 % (#494).
- **[@PromiseTzZ](https://github.com/PromiseTzZ)**: VGN Dragonfly 3 Pro, tested on hardware (#272).
- **[@adskiykrik](https://github.com/adskiykrik)**: HyperX Cloud Stinger 3 Wireless, tested on hardware (#313).
- **[@estebannoemr](https://github.com/estebannoemr)**: HyperX Cloud Flight, tested on hardware (#93).
- **[@Jere2201](https://github.com/Jere2201)**: FNATIC BOLT (#48).
- **[@NanoBitrin](https://github.com/NanoBitrin)**: Logi Bolt pairing registers, so sleeping Bolt devices stay listed (#361, #363).
- **[@DopleZZ](https://github.com/DopleZZ)**: Logitech G435 on the older dongle, read only while its audio is silent; the 0ADF fix (#481).
- **[@stanzeman](https://github.com/stanzeman)**: HyperX Pulsefire Saga Pro, tested on hardware (#553).
- **[@4679](https://github.com/4679)**: Darmoshark M3 PRO, tested on hardware (#511); in v2.2: headphones through BlueCaster, tested on hardware (#932).
- **[@TIGamingTV](https://github.com/TIGamingTV)**: ROG OMNI receiver (#452), Logitech G733 battery curve (#478).
- **[@basziee](https://github.com/basziee)**: JBL Quantum 800, tested on hardware (#443).
- **[@Dyzson](https://github.com/Dyzson)**: Hitscan Hyperlight X driver (#427), the Audeze Maxwell read (#412).
- **[@iMulo](https://github.com/iMulo)**: BEITONG KP70 battery read, measured on hardware (#212).
- **[@AlanRooMJ](https://github.com/AlanRooMJ)**: MEETION mice on `249A:5C2F` (#216).
- **[@karim-kss](https://github.com/karim-kss)**: VGN DragonFly F2 Pro Max, checked on hardware (#524).
- **[@AzukiPann](https://github.com/AzukiPann)**: Sony INZONE H5, tested on hardware (#328).
- **[@artxamer](https://github.com/artxamer)**: the strip with Stardock Start11's taskbar (#512), the menu in *Widget*, *Settings* and *Help* (#520); in v2.1: Corsair, HyperX Cloud III, MCHOSE charging and controller fixes (from #869).
- **[@DyAvr](https://github.com/DyAvr)**: compact layout, icons above percentages (#456); the idea of moving to notification-area icons when the taskbar is full (#455).

**Device requests, dumps and testing.** Every new device comes from someone who asked for it, sent a dump or tested a version. Thank you to all of them:

<details><summary>307 people (click to show)</summary>

[@0vsy4n](https://github.com/0vsy4n) · [@12545521](https://github.com/12545521) · [@33karolek](https://github.com/33karolek) · [@3khz913](https://github.com/3khz913) · [@489677891](https://github.com/489677891) · [@4evayung](https://github.com/4evayung) · [@6y6Jluk-p](https://github.com/6y6Jluk-p) · [@7portside](https://github.com/7portside) · [@aaeronwydoodt](https://github.com/aaeronwydoodt) · [@absana692](https://github.com/absana692) · [@ADapTer150945](https://github.com/ADapTer150945) · [@adskiykrik](https://github.com/adskiykrik) · [@agumusfu](https://github.com/agumusfu) · [@AlanRooMJ](https://github.com/AlanRooMJ) · [@Alaxonator](https://github.com/Alaxonator) · [@Alexey37rus](https://github.com/Alexey37rus) · [@amiantosss](https://github.com/amiantosss) · [@ANKAOS](https://github.com/ANKAOS) · [@antonypegaplantao-commits](https://github.com/antonypegaplantao-commits) · [@Artstup](https://github.com/Artstup) · [@ashlikesnow0](https://github.com/ashlikesnow0) · [@Azidy](https://github.com/Azidy) · [@AzukiPann](https://github.com/AzukiPann) · [@Bacurovisk](https://github.com/Bacurovisk) · [@BiggestGit98](https://github.com/BiggestGit98) · [@Blasuzati](https://github.com/Blasuzati) · [@Botzoi](https://github.com/Botzoi) · [@BUCH696](https://github.com/BUCH696) · [@Chanaphonpa](https://github.com/Chanaphonpa) · [@ChristopherJHS](https://github.com/ChristopherJHS) · [@ciscovti](https://github.com/ciscovti) · [@cockychen104-lab](https://github.com/cockychen104-lab) · [@Coin52](https://github.com/Coin52) · [@cuognguyen123hhkk-a11y](https://github.com/cuognguyen123hhkk-a11y) · [@d3z2](https://github.com/d3z2) · [@D4wiXD](https://github.com/D4wiXD) · [@DAFI2MuCH](https://github.com/DAFI2MuCH) · [@danceingby](https://github.com/danceingby) · [@daniilmotop97-netizen](https://github.com/daniilmotop97-netizen) · [@daniluwka](https://github.com/daniluwka) · [@daostltt-ops](https://github.com/daostltt-ops) · [@darlandk](https://github.com/darlandk) · [@De-Remi](https://github.com/De-Remi) · [@Delamier](https://github.com/Delamier) · [@delnarik0-alt](https://github.com/delnarik0-alt) · [@DelnarS](https://github.com/DelnarS) · [@Der228gt](https://github.com/Der228gt) · [@detyq](https://github.com/detyq) · [@deviloff123456-eng](https://github.com/deviloff123456-eng) · [@Devs1Gabriel](https://github.com/Devs1Gabriel) · [@dicock](https://github.com/dicock) · [@Dimonsky18](https://github.com/Dimonsky18) · [@djdweitz-netizen](https://github.com/djdweitz-netizen) · [@DKG486](https://github.com/DKG486) · [@DNAnoU](https://github.com/DNAnoU) · [@dom1konty-byte](https://github.com/dom1konty-byte) · [@Dorisnov](https://github.com/Dorisnov) · [@Draling2077](https://github.com/Draling2077) · [@drobs3](https://github.com/drobs3) · [@Eindominus](https://github.com/Eindominus) · [@elch4mpi](https://github.com/elch4mpi) · [@elcio96](https://github.com/elcio96) · [@EliteGoogle](https://github.com/EliteGoogle) · [@ensinlel](https://github.com/ensinlel) · [@ereklelabadze](https://github.com/ereklelabadze) · [@erlikkk1](https://github.com/erlikkk1) · [@estebannoemr](https://github.com/estebannoemr) · [@Estylowy](https://github.com/Estylowy) · [@fabianf4](https://github.com/fabianf4) · [@FantyTry](https://github.com/FantyTry) · [@FearSoul111](https://github.com/FearSoul111) · [@Ferrrrrit](https://github.com/Ferrrrrit) · [@FF44DD33](https://github.com/FF44DD33) · [@FiferYHD](https://github.com/FiferYHD) · [@foxdiggory](https://github.com/foxdiggory) · [@FremenCrow](https://github.com/FremenCrow) · [@Gabri1208w](https://github.com/Gabri1208w) · [@gamedez](https://github.com/gamedez) · [@ganz1k1488-debug](https://github.com/ganz1k1488-debug) · [@gegekekPro](https://github.com/gegekekPro) · [@GFMNX](https://github.com/GFMNX) · [@GhostStranger654](https://github.com/GhostStranger654) · [@github6777](https://github.com/github6777) · [@glebkurlevic-bot](https://github.com/glebkurlevic-bot) · [@glitchevyal-ui](https://github.com/glitchevyal-ui) · [@Gotodark](https://github.com/Gotodark) · [@gregstaruck-ops](https://github.com/gregstaruck-ops) · [@gresely12](https://github.com/gresely12) · [@GrustnyD](https://github.com/GrustnyD) · [@guangusq](https://github.com/guangusq) · [@guilhermerdownload-arch](https://github.com/guilhermerdownload-arch) · [@gurbichh](https://github.com/gurbichh) · [@Hale3201](https://github.com/Hale3201) · [@Handrei-2](https://github.com/Handrei-2) · [@hannibal16x98-debug](https://github.com/hannibal16x98-debug) · [@harikn2003](https://github.com/harikn2003) · [@heiseeen](https://github.com/heiseeen) · [@hgiang0808](https://github.com/hgiang0808) · [@Hgs0528](https://github.com/Hgs0528) · [@hiei133](https://github.com/hiei133) · [@Hirdik](https://github.com/Hirdik) · [@htomoya16](https://github.com/htomoya16) · [@huangtu502](https://github.com/huangtu502) · [@huypk10](https://github.com/huypk10) · [@hypnosise](https://github.com/hypnosise) · [@iaopier](https://github.com/iaopier) · [@iluvlean2604](https://github.com/iluvlean2604) · [@ilyateplykov](https://github.com/ilyateplykov) · [@im13347426-netizen](https://github.com/im13347426-netizen) · [@iMulo](https://github.com/iMulo) · [@Izznolu](https://github.com/Izznolu) · [@jakubmarek203-art](https://github.com/jakubmarek203-art) · [@janhuuu](https://github.com/janhuuu) · [@JanOdwazny](https://github.com/JanOdwazny) · [@jinmao88](https://github.com/jinmao88) · [@JM4110](https://github.com/JM4110) · [@joacoavilautn](https://github.com/joacoavilautn) · [@jonascpj22](https://github.com/jonascpj22) · [@JonathanDuvalV](https://github.com/JonathanDuvalV) · [@jotaeverton122-png](https://github.com/jotaeverton122-png) · [@judy2223](https://github.com/judy2223) · [@judypvx](https://github.com/judypvx) · [@judyrain7-tech](https://github.com/judyrain7-tech) · [@jujupack](https://github.com/jujupack) · [@kafder100](https://github.com/kafder100) · [@kamikaze221](https://github.com/kamikaze221) · [@kanar101](https://github.com/kanar101) · [@KaP1X0](https://github.com/KaP1X0) · [@karanshukla](https://github.com/karanshukla) · [@karsky2006-star](https://github.com/karsky2006-star) · [@KazamyXD](https://github.com/KazamyXD) · [@Kazerami](https://github.com/Kazerami) · [@keeg431](https://github.com/keeg431) · [@Khaybi](https://github.com/Khaybi) · [@killer202](https://github.com/killer202) · [@kirick0789-debug](https://github.com/kirick0789-debug) · [@kkz06038183-ui](https://github.com/kkz06038183-ui) · [@klimenok01-hash](https://github.com/klimenok01-hash) · [@komkrich2lo-cmd](https://github.com/komkrich2lo-cmd) · [@Konnowo](https://github.com/Konnowo) · [@kontofaceity-tech](https://github.com/kontofaceity-tech) · [@kostya02102000-afk](https://github.com/kostya02102000-afk) · [@KR-Yeon78](https://github.com/KR-Yeon78) · [@krysti777](https://github.com/krysti777) · [@labtan138](https://github.com/labtan138) · [@Ledinhvanh2405](https://github.com/Ledinhvanh2405) · [@Lee060217](https://github.com/Lee060217) · [@leminh17410-netizen](https://github.com/leminh17410-netizen) · [@leng6666](https://github.com/leng6666) · [@lilsedze-prog](https://github.com/lilsedze-prog) · [@Litestreet92](https://github.com/Litestreet92) · [@ljatoba](https://github.com/ljatoba) · [@Lourran2](https://github.com/Lourran2) · [@love-boys](https://github.com/love-boys) · [@lucas-nobrega](https://github.com/lucas-nobrega) · [@lucaslessi002-beep](https://github.com/lucaslessi002-beep) · [@luizbuscarini654-hub](https://github.com/luizbuscarini654-hub) · [@Luxitino](https://github.com/Luxitino) · [@M4theus-M4rtins](https://github.com/M4theus-M4rtins) · [@maciekpat2-netizen](https://github.com/maciekpat2-netizen) · [@Majkel-79](https://github.com/Majkel-79) · [@makson4321utub-rgb](https://github.com/makson4321utub-rgb) · [@Mamakanec625](https://github.com/Mamakanec625) · [@mariaeduardaalmeidabarbosa2-boop](https://github.com/mariaeduardaalmeidabarbosa2-boop) · [@marzzep](https://github.com/marzzep) · [@masciuch](https://github.com/masciuch) · [@MaslenaDude](https://github.com/MaslenaDude) · [@massanov90-svg](https://github.com/massanov90-svg) · [@mateo081324](https://github.com/mateo081324) · [@MatheusWastchukk](https://github.com/MatheusWastchukk) · [@Matig28](https://github.com/Matig28) · [@matteo4229](https://github.com/matteo4229) · [@Max-Vely](https://github.com/Max-Vely) · [@Merki118](https://github.com/Merki118) · [@Miko986123](https://github.com/Miko986123) · [@Milo0524](https://github.com/Milo0524) · [@MnL59](https://github.com/MnL59) · [@momoshiaoi](https://github.com/momoshiaoi) · [@MRieznik](https://github.com/MRieznik) · [@MthSat](https://github.com/MthSat) · [@muradmammedzada58](https://github.com/muradmammedzada58) · [@myhungry](https://github.com/myhungry) · [@n0vv10r](https://github.com/n0vv10r) · [@nadnite](https://github.com/nadnite) · [@NanoBitrin](https://github.com/NanoBitrin) · [@Nathanix51](https://github.com/Nathanix51) · [@ndang3110](https://github.com/ndang3110) · [@Neonlx](https://github.com/Neonlx) · [@nextsanek2-pixel](https://github.com/nextsanek2-pixel) · [@ninja28289898](https://github.com/ninja28289898) · [@nktogg](https://github.com/nktogg) · [@nomd346](https://github.com/nomd346) · [@None85](https://github.com/None85) · [@normanlim](https://github.com/normanlim) · [@NTZ-umfii](https://github.com/NTZ-umfii) · [@NucNover](https://github.com/NucNover) · [@Oddysson](https://github.com/Oddysson) · [@onodaHiroo](https://github.com/onodaHiroo) · [@orangegiaogiao](https://github.com/orangegiaogiao) · [@oWillario](https://github.com/oWillario) · [@p1nk1sjr](https://github.com/p1nk1sjr) · [@pablomarinmorales](https://github.com/pablomarinmorales) · [@Pantera10537](https://github.com/Pantera10537) · [@patreggo](https://github.com/patreggo) · [@PeacedoseDev](https://github.com/PeacedoseDev) · [@PhucDHTB](https://github.com/PhucDHTB) · [@phucnghia9a-ux](https://github.com/phucnghia9a-ux) · [@Player3960nh](https://github.com/Player3960nh) · [@Polyak132](https://github.com/Polyak132) · [@PromiseTzZ](https://github.com/PromiseTzZ) · [@prozethazine](https://github.com/prozethazine) · [@Pust1k](https://github.com/Pust1k) · [@quangminh119](https://github.com/quangminh119) · [@qw1xx12](https://github.com/qw1xx12) · [@r96unimagu](https://github.com/r96unimagu) · [@Rafaration](https://github.com/Rafaration) · [@Rafixele](https://github.com/Rafixele) · [@ravlikpavlik073-dot](https://github.com/ravlikpavlik073-dot) · [@reaktorx7-arch](https://github.com/reaktorx7-arch) · [@reallyearly](https://github.com/reallyearly) · [@RedJohnJS8](https://github.com/RedJohnJS8) · [@reinvvv](https://github.com/reinvvv) · [@ReisRx](https://github.com/ReisRx) · [@ReLifeTumNgan](https://github.com/ReLifeTumNgan) · [@richardy3333333333333](https://github.com/richardy3333333333333) · [@Ristols](https://github.com/Ristols) · [@River551231](https://github.com/River551231) · [@RostikProgrammer](https://github.com/RostikProgrammer) · [@rusiktuzik2003-design](https://github.com/rusiktuzik2003-design) · [@RustamxD](https://github.com/RustamxD) · [@s18672207603-web](https://github.com/s18672207603-web) · [@s359423](https://github.com/s359423) · [@Sadyuuu](https://github.com/Sadyuuu) · [@SakurajimaMx](https://github.com/SakurajimaMx) · [@Sakuya-San-Git](https://github.com/Sakuya-San-Git) · [@sashatkachenko20160805-hash](https://github.com/sashatkachenko20160805-hash) · [@sbs82](https://github.com/sbs82) · [@Schilipake](https://github.com/Schilipake) · [@ScullKing](https://github.com/ScullKing) · [@sebconn](https://github.com/sebconn) · [@sfeldmen](https://github.com/sfeldmen) · [@sgjcfg2009](https://github.com/sgjcfg2009) · [@shaaker-sudo](https://github.com/shaaker-sudo) · [@shtomo](https://github.com/shtomo) · [@sidu7](https://github.com/sidu7) · [@Siluminu](https://github.com/Siluminu) · [@Sk1vvy](https://github.com/Sk1vvy) · [@slugZ777](https://github.com/slugZ777) · [@Sm1l3y33](https://github.com/Sm1l3y33) · [@softuan411-cloud](https://github.com/softuan411-cloud) · [@soifdeflouss](https://github.com/soifdeflouss) · [@SpicyEnigma](https://github.com/SpicyEnigma) · [@srkuxng-tech](https://github.com/srkuxng-tech) · [@ssebxss](https://github.com/ssebxss) · [@Sugar-Leaf](https://github.com/Sugar-Leaf) · [@Supphanat-P](https://github.com/Supphanat-P) · [@syeshirsho](https://github.com/syeshirsho) · [@tam263-iu](https://github.com/tam263-iu) · [@tanakorn12-coder](https://github.com/tanakorn12-coder) · [@taykashtan-source](https://github.com/taykashtan-source) · [@teiichisora1-ops](https://github.com/teiichisora1-ops) · [@tekichaxxxx](https://github.com/tekichaxxxx) · [@thereds8](https://github.com/thereds8) · [@thesanlee](https://github.com/thesanlee) · [@TheZapic](https://github.com/TheZapic) · [@thomjofre25](https://github.com/thomjofre25) · [@TiaGod1994](https://github.com/TiaGod1994) · [@timinside](https://github.com/timinside) · [@tkacch](https://github.com/tkacch) · [@tomaski](https://github.com/tomaski) · [@truxxyt-code](https://github.com/truxxyt-code) · [@ttwintypink](https://github.com/ttwintypink) · [@twextel](https://github.com/twextel) · [@tyybest-coder](https://github.com/tyybest-coder) · [@vadimciuntu2013-oss](https://github.com/vadimciuntu2013-oss) · [@vanuha88kz-tech](https://github.com/vanuha88kz-tech) · [@VELMORRA](https://github.com/VELMORRA) · [@VenancioSantos](https://github.com/VenancioSantos) · [@VlaDik098765](https://github.com/VlaDik098765) · [@vohoainam112112-source](https://github.com/vohoainam112112-source) · [@volodya13180](https://github.com/volodya13180) · [@volunteer280-sys](https://github.com/volunteer280-sys) · [@vsewvs-beep](https://github.com/vsewvs-beep) · [@vukkashin](https://github.com/vukkashin) · [@vuongego-netizen](https://github.com/vuongego-netizen) · [@vvuhoainam94-afk](https://github.com/vvuhoainam94-afk) · [@wanerzin](https://github.com/wanerzin) · [@weunN](https://github.com/weunN) · [@WholeHorse](https://github.com/WholeHorse) · [@wranch03-creator](https://github.com/wranch03-creator) · [@WuDunyaka](https://github.com/WuDunyaka) · [@yanwend11](https://github.com/yanwend11) · [@Yaoffline](https://github.com/Yaoffline) · [@yazeed8-0](https://github.com/yazeed8-0) · [@Yichirro](https://github.com/Yichirro) · [@yomsue](https://github.com/yomsue) · [@YossarianBGD](https://github.com/YossarianBGD) · [@youSayHello1](https://github.com/youSayHello1) · [@yurakolesnikov1810-maker](https://github.com/yurakolesnikov1810-maker) · [@Z0dya](https://github.com/Z0dya) · [@zdu7740-cmd](https://github.com/zdu7740-cmd) · [@ZhangProj](https://github.com/ZhangProj) · [@ZHEEZL](https://github.com/ZHEEZL) · [@ZhengHu92](https://github.com/ZhengHu92) · [@zikuhi](https://github.com/zikuhi) · [@Zim1th](https://github.com/Zim1th) · [@ztoooooo](https://github.com/ztoooooo)

</details>

Want to be on this list? [Request a device](../../issues), test a new version, send a pull request or [a translation](#share-your-language).

## License

GPL-3.0-or-later, the same as the original project. See [LICENSE](LICENSE). The PawnIO modules in [addons/components/pawnio](addons/components/pawnio) are namazso's, LGPL-2.1-or-later.
