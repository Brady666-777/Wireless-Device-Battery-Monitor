# BatteryHub v3.0 (Rust)

An ultra-lightweight Rust implementation of BatteryHub for Windows, a recode of [krisgfx9/Wireless-Device-Battery-Monitor](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor). All credit for the original idea, look and device protocols goes to the original project.

## Download

| File | |
|---|---|
| `BatteryHub-Taskbar-Setup-v3.0-x64.exe` | Setup for normal PCs (Intel / AMD, x64) |
| `BatteryHub-Setup-v3.0-arm64.exe` | Setup for Windows on ARM |
| `SHA256SUMS.txt` | Checksum |

Already installed? Use *Check for updates...* in the right-click menu (v1.1 and later), or run the new setup and click **Update**. Your settings and autostart choice are kept.

## New in v3.0

The biggest update so far: a new window for everything, widgets you can put anywhere, add-ons, and settings for your mouse and keyboard.

**Updating from 2.9:** your settings, history and autostart stay. The PC sensors (CPU, GPU, RAM, temperatures, network) are now an add-on. If you had them on, BatteryHub installs it by itself.

### Added

- **Add-ons**, each installed, updated and removed on its own:
  - **Components:** CPU, GPU, RAM, temperatures and network speed on the taskbar.
  - **Music:** what is playing with the player's buttons, in four looks on the desktop or on the whole screen, and the lyrics if you switch them on.
  - **Microphone:** a click mutes and unmutes it.
  - **Write your own** in any language, and add others' from a file or a GitHub link. The guide is [docs/ADDONS.md](docs/ADDONS.md). Unofficial add-ons are not checked by BatteryHub: use only those you trust.
- **Widgets anywhere.** Each device is a widget of its own. Drag it along the taskbar or onto the desktop, join several into one, lock them, show them on every monitor or hide them in full screen.
- **A new BatteryHub window** with all devices, their history and statistics, the settings, a quick tour and 28 colour themes.
- **Mouse settings:** DPI stages, polling rate, lift-off distance, auto sleep and the low battery threshold, as far as your mouse offers them. Most models were not tried on hardware here.
- **Keyboard settings:** key mapping and lighting on the PMO Wave 75 (USB and VIA firmware) and the MCHOSE G75 PRO V2.
- **Noise control for Sony headphones:** noise cancelling, ambient sound or off.
- **Tests** for a mouse, a keyboard and a gamepad.
- **Notifications:** an evening charging reminder that waits for your game or film to end, a notice when a device is fully charged, and low-battery warnings again at 10 % and 5 %.
- **Hover delay** for the card, by [GooDAnDReaDY](https://github.com/GooDAnDReaDY) (#1276).
- **Idle Bluetooth controllers** can be disconnected after 10 to 60 minutes.
- **Try to read unknown devices** (experimental, off by default).
- **Send feedback** from the Help menu, with the log attached if you want.
- **A setup for Windows on ARM.** It has not been tested on ARM hardware yet.
- **Signed:** 3.0 is the first signed release. The certificate is new, so SmartScreen may still ask at first.

### New devices

Many were not tried on hardware here. The full list with ids and notes is in the README.

- **Mice:** Havit Houyi M4 Pro X ([gleisongdb](https://github.com/gleisongdb), #1230), Attack Shark G3 Pro ([serge-create](https://github.com/serge-create), #1320), AUSDOM mice ([wuxingx](https://github.com/wuxingx), #1328), QwertyKey QKM1 ([SergiuDavid](https://github.com/SergiuDavid), #1337), AQIRYS Polaris and Genesis Zircon 880 Pro ([nynja13](https://github.com/nynja13), #1290), Rapoo VT3S Max ([GooDAnDReaDY](https://github.com/GooDAnDReaDY), #1289), SCYROX V12M Ultra, Thunderobot ML903, Philips Evnia SPK9418, Ninjutso Sora V2 8K, Glorious Series One PRO and Model I 2 Wireless, and more.
- **Keyboards:** WEIKAV NUT108 ([hotterinc](https://github.com/hotterinc), #1281), Redragon K673 PRO ([mmaatteusz](https://github.com/mmaatteusz), #1282), IQUNIX F97 ([gjhwssg](https://github.com/gjhwssg), #1322), MCHOSE K99 ([acyzh233](https://github.com/acyzh233), #1243), ROG Strix Morph 96 ([GooDAnDReaDY](https://github.com/GooDAnDReaDY), #1285) and Strix Scope RX TKL, ATK Z87, CHERRY MX 8.2 TMR, and more.
- **Headsets and earbuds:** OPPO / OnePlus / realme earbuds ([Zhaoyi-ya](https://github.com/Zhaoyi-ya), #1280), Turtle Beach Stealth Pro II ([fadeinflames](https://github.com/fadeinflames), #1218, and [GooDAnDReaDY](https://github.com/GooDAnDReaDY), #1278, #1283), IO Graphite 2 Pro ([Srenko](https://github.com/Srenko), #1266), Logitech G PRO X 3, JBL Quantum 520 / 650 / 850 / 950, ROG Delta S Wireless, Dark Project HS5 V2, MCHOSE R9, and more.
- **Controllers:** Lenovo Legion Go ([josete734](https://github.com/josete734), #1274), Flydigi Apex 4, 8BitDo Pro 3, GameSir Cyclone 3 and G7 Pro, ZD Ultimate Legend, and more.

### Fixed

- **A headset could keep the PC awake**, by [GooDAnDReaDY](https://github.com/GooDAnDReaDY) (#1277).
- **WLMOUSE Beast X 4K** detection and charging, by [lishuoxyz](https://github.com/lishuoxyz) (#1252); **Rainy 75 V2**, by [008wudi](https://github.com/008wudi) (#1246).
- **AULA SC580SE** was read only once, by [Junhao43](https://github.com/Junhao43) (#1351); **XIBERIA K06S** stayed at 100 %, by [Lbt777](https://github.com/Lbt777) (#1332).
- **SteelSeries** headsets could take another command's reply for the level (#1303), and **sleeping Razer mice** lost their last level (#1310), by [regueiroangel](https://github.com/regueiroangel).
- **BlackShark V3** headsets are shown offline when the link drops, by [Planetes1mal](https://github.com/Planetes1mal) (#1202).
- **YUNZII and Qwertykeys NEO keyboards** were shown as mice on Bluetooth, by [karanshukla](https://github.com/karanshukla) (#1242).
- **Autostart** says why it does nothing when BatteryHub is set to run as administrator, by [stavrosgiannis](https://github.com/stavrosgiannis) (#1217).
- **Japanese translation**, a crash at start and a hang while reading, by [syumari](https://github.com/syumari) (#1210).
- **The widget no longer jitters** on the Windows 10 taskbar when a tray icon blinks (#1223).
- **Phone Link** levels are read in any Windows language.

### Good to know

- 3.0 does more than 2.9 and uses more: about 1.5 MB of memory without add-ons and about 4 MB with all three on. The measurements are in the README.

## New in v2.9

### Added

- **A picture of your own behind each device's hover card** (*Card background...* in the device's menu). The card colour covers it at 30, 45, 60 or 75 % so the text stays readable; *Use the plain card background* brings the plain card back.
- **After a new installation BatteryHub asks once** whether new versions should install silently (the automatic check plus *Install updates silently*; both can be changed later in the widget menu).
- **More devices**, many of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** Rapoo MT760 on its receiver ([Randsome-Arisa](https://github.com/Randsome-Arisa), #1196), Rapoo VT9 Pro V2 (#1174), Akko 8K receiver `38EE:0024` (decoded from two captures by its owner), EWEADN S9 Ultra V2 over USB ([Planetes1mal](https://github.com/Planetes1mal), #1187), DELL MS420DS level scaling ([another-le](https://github.com/another-le), #1189).
  - **Keyboards:** ASUS ROG Claymore II (#1175), Strix Scope NX Wireless Deluxe and Azoth Extreme Edition 20.
  - **Not confirmed yet:** Rapoo VT0 Air MAX `24AE:14A1`, Scope NX `0B05:19F8` and Azoth Extreme `0B05:1DA2`.

### Fixed

- **The widget's menu opens over a full-screen game.** The taskbar summoned over a game closed again at once and took the menu with it; the menu now belongs to BatteryHub's own window.
- **The widget could stay missing until Explorer was restarted** when Windows reports an empty notification area all session; it is placed from the tray items now (#1155).
- **Choosing a single monitor under *Show widget on* does nothing** when two monitors share one adapter: the monitor id is taken from the attached monitor (#1168).
- **The updater falls back when GitHub's API is rate limited**, by [MonsterXia](https://github.com/MonsterXia) (#1181).
- **The network speed block follows the icon colour** (arrows and text), by [zhixia11](https://github.com/zhixia11) (#1184, #1157).
- **A saved profile under *Set as defaults for new devices* can be removed again** by ticking it a second time.

## New in v2.8

### Added

- **Device display options are grouped under *Information display*** and **new devices get defaults** you can set per kind (all devices, mice, keyboards, headsets) from a device's menu or in *Settings*. Menu changes stay in the open menu. By [MengQingSSSS](https://github.com/MengQingSSSS) (#1145, #1065).
- **Smoother edges** on the hover card's bars, chips and markers, by [MonsterXia](https://github.com/MonsterXia) (#1164).
- **More devices**, many of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** DAREU A950GM over 2.4 GHz ([tanoqirue](https://github.com/tanoqirue), #1158).
  - **Not confirmed yet:** AJAZZ AJ199 4K `3554:F567` (#1154) and Lofree Hypace `3554:FB16` / cable `FB14` (#1169).

### Fixed

- **Sony WH-1000XM5 and other headbands were shown as earbuds** with a wrong level; they are now asked for their single level first (#1160).
- **A click-opened card closes when the taskbar auto-hides**, by [MengQingSSSS](https://github.com/MengQingSSSS) (#1145).

## New in v2.7

### Added

- **The GPU card shows dedicated video memory** (used, available, total), by [GooDAnDReaDY](https://github.com/GooDAnDReaDY) (#1153).
- **More devices**, many of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** Keychron M3 4K, VAXEE NP-01S V3, LAMZU Orbital 8K (Maya X V2) and Crystal V2 8K dongles (#1081, #1150), MCHOSE A5 Ultra first generation (#1135), ATK 8K dongle-M1 (#1149), Teevo Terra Pro (#1144), Rapoo VT3 Pro V2 ([AustinAatrox](https://github.com/AustinAatrox), #1146).
  - **Keyboards and pads:** GANSS GS3104T-PRO (#968), SXS-W910 macro pad (#1140).
  - **Controllers and headsets:** Flydigi Direwolf 4 and Sony WF-1000XM5 with left, right and case levels ([wsersigma228](https://github.com/wsersigma228), #1147, #1148), GameSir Nova Vision ([stranded-ER](https://github.com/stranded-ER), #1142).
  - **Not confirmed yet:** GravaStar Mercury M1 Pro, `379A:3608` Stellar, ARDOR GAMING Alpha, the VXE R1 SE+ 1K dongle (#1134) and ATK Phantom Ultimate.

### Fixed

- **Logitech G522, PRO X 2 and A20 X could show a wrong level while G HUB was running** (for example 30 % instead of 60 %). Diagnosed and tested on a G522 by [golxs](https://github.com/golxs).
- **ARDOR GAMING Fury V2** shows a level again when its battery frames change after charging (#792).
- The shared receiver `3554:F53C` is now listed as "Wireless mouse".

## New in v2.6

### Added

- **Network speed in a narrower block:** upload above download, one decimal below 100, by [zhixia11](https://github.com/zhixia11) (#1125).
- **Traffic totals** for the last five minutes on the network card, and *Internet speed test (browser)...* in its menu (opens speed.cloudflare.com), by [GooDAnDReaDY](https://github.com/GooDAnDReaDY) (#1119).
- ***Settings* → *Keep last level for*:** a sleeping or disconnected device can stay, dimmed, with its last level for 1 hour to 7 days. Off by default. By [huantuoshen-prog](https://github.com/huantuoshen-prog) (#1131).
- **The hover highlight covers only the device under the pointer**, by [IvaMeg](https://github.com/IvaMeg) (#1108).
- **More devices**, many of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** LAMZU Aurora 8K receiver ([fadeinflames](https://github.com/fadeinflames), #1103), AULA SC580 (also the ids of the EWEADN S9, #1077) and SC580SE (#1124), CHERRY XTRFY M50 Wireless (#1044), LEOBOG GM5 SE ([fadeinflames](https://github.com/fadeinflames), #1042), Rapoo VT9 Pro 4K (#11).
  - **Keyboards:** WOBKEY Rainy75 V2 (#1126), MADLIONS MAD G ([hrdcoreee](https://github.com/hrdcoreee), #1122), SteelSeries Apex Pro Mini Wireless on its cable (#146).
  - **Controllers and headsets:** BIGBIG WON / Black Shark `413D:2104` ([2965972825a-dotcom](https://github.com/2965972825a-dotcom), #1109), GameSir G7 Pro 8K standard edition, Razer Barracuda 2.4.
- `batteryhub-json` says when each level was measured ([Denofix](https://github.com/Denofix), #1113).

### Fixed

- **The widget sometimes did not appear after Windows sign-in** (#1107).
- **MCHOSE G98 V3** showed no level (#996), and **Alienware AW610M** was not listed (#1069).
- A stale "charging" state on VXE V75X-type keyboards; Rainy75 keyboards no longer show a false 0 % (#1034); VAXEE mice get longer to answer; the Ulanzi Vibe Key can sleep.
- A Rapoo mouse could be shown asleep after one missed report ([MengQingSSSS](https://github.com/MengQingSSSS), #1130).
- By [fadeinflames](https://github.com/fadeinflames) (#1101): battery history survives a locked file at startup, resets cover joined devices, a saved monitor is followed when it becomes primary, network speed is counted per adapter, truncated alert sounds are refused, and several installer fixes (version picker, disabled startup kept, silent purge).

## New in v2.5

### Added

- **Network speed redesigned:** download and upload share one line, each behind its own arrow, with fixed widths so the widget no longer jumps; the hover card shows a curve for each over the last five minutes, by [zhixia11](https://github.com/zhixia11) (#1099).
- **Smooth charts:** device battery charts (hover card and dashboard) and the sensor charts are curves instead of steps.
- **Logitech mouse DPI on the hover card**, like Razer's; *Settings* → *Mouse DPI on the hover card* turns DPI off.
- **More devices**, many of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** G-Wolves WARG 8K ([JiaL12](https://github.com/JiaL12), #1075), WAIZOWL OGM PRO V2 ([KimberlyWay](https://github.com/KimberlyWay), #1092), JZ M5 `362D:D107` / `D108` (#1001), Alienware AW610M (#1069), Xiaomi Gaming Mouse 2 on its receiver and cable (#1080), DAREU A950 PRO (#1027), Rapoo `24AE:1460` (#1078), Pulsar LINK 2 `3710:5504`, ENDORFY LIV, HATOR Quasar 3UL.
  - **Keyboards:** SteelSeries Apex Pro Mini Wireless (#146), ROG Strix Morph 96 Wireless (#1094), WOBKEY Rainy75 (#1056), MCHOSE G98 V3 (#996), VXE V75X, CHERRY MX 8.2 Xaga.
  - **Headsets and more:** Bang & Olufsen Beoplay Portal ([Jaredtf99](https://github.com/Jaredtf99), #1063), MCHOSE V9 Turbo ([seanluo-dev](https://github.com/seanluo-dev), #1055), Logitech G522 on its cable, HyperX Cloud MIX 2 (#791) and Instant Pair receivers (#1036), ROG Delta II Phantom Blade Zero (#252), Ulanzi Vibe Key.

### Fixed

- **CPU temperature disappeared after a restart.** If you used it in v2.4, BatteryHub asks once to set up its helper again.
- **GPU temperature on AMD cards**, by [zhixia11](https://github.com/zhixia11) (#1091).
- **Full taskbar:** the widget checks that the rings fit before drawing them ([DyAvr](https://github.com/DyAvr), #1097), a pending check no longer clears an overlap ([LanRenLan](https://github.com/LanRenLan), #1076), and the "not enough room" notification is shown only the first time ([DyAvr](https://github.com/DyAvr), #1098).
- Widget menu items are chosen with the left button only, by [huantuoshen-prog](https://github.com/huantuoshen-prog) (#1068).
- Dashboard device buttons are aligned and fit their names; a false GameSir Cyclone 2 entry is gone ([denwir](https://github.com/denwir), #1058).
- **Two identical Xbox pads** show as two entries (#1083).
- Delux M800 shows "Charging" instead of a wrong level while charging ([phfl0327](https://github.com/phfl0327), #1093), and the Rapoo VT9 PRO's charging state is read from its receiver ([zhixia11](https://github.com/zhixia11)).
- Newer MCHOSE mice can sleep: their receivers are left alone while the PC is idle ([3nrgcw](https://github.com/3nrgcw), #954).
- Less work on the interface thread, history is kept after the clock is set back, and setup checks the version it carries ([denwir](https://github.com/denwir), #959, #957, #951).

## New in v2.4

### Added

- **CPU temperature on desktop PCs** (AMD Zen and Intel). Switching it on asks once for administrator rights: BatteryHub installs the signed [PawnIO](https://pawnio.eu) driver (with winget, unless you have it) and a small helper that only reads the temperature and runs only while it is shown. *Remove the CPU temperature driver...* in the menu or uninstalling removes both, PawnIO only if BatteryHub installed it. Core Temp, HWiNFO and MSI Afterburner work as sources without that (#1002).
- **Temperatures:** the CPU and GPU icons differ, and *Widget* → *Temperature* sets whether the reading shows beside the ring and from which temperature it turns red (60 to 90 °C, or never).
- **Network speed** in the widget (off by default: *Widget* → *Show network speed*) (#1006).
- **Captions for devices of the same kind**, so two mice can be told apart (#1026).
- **Low-battery sound** at 20% and 10%, also with your own WAV, by [huantuoshen-prog](https://github.com/huantuoshen-prog) (#1013).
- **Battery bar, percentage switch and percentage text size**, by [huantuoshen-prog](https://github.com/huantuoshen-prog) (#1012). The current looks stay as they were.
- **Pause battery reads while a game is full screen** (off by default: *Settings*), for games that stutter on a read (#1036).
- **More devices**, most of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** ATK 8K receiver `373B:111A` ([dll-ops](https://github.com/dll-ops), #1041), the wired ATK A9 Ultimate paired with its wireless entry ([huantuoshen-prog](https://github.com/huantuoshen-prog), #1011), MCHOSE A5 V2 Ultra on its cable and second receiver (#1038), MCHOSE G3 Ultra Dual 8K (#985), Edifier HECATE G3M Pro (#508), Rapoo VT3S V2 ([MengQingSSSS](https://github.com/MengQingSSSS), #1037) and VT9 V2, A4Tech Bloody, AULA V9Pro+ / X9 receiver, VAXEE 8K receiver, Pulsar Link 8K Dongle, Rapoo's keyboard + mouse combo receiver `24AE:1235` (#1048), PWNage Symm 3 `3662:2012`.
  - **Keyboards:** CHERRY MX 8.3 on its USB cable ([yanghuiloong](https://github.com/yanghuiloong), #1050), iKBC W200 / W210 ([yoru727](https://github.com/yoru727), #1019), Rapoo V700DIY-75 ([DCS-Vincent](https://github.com/DCS-Vincent), #1016).
  - **Headsets:** ASUS ROG Strix Go 2.4 ([Rui0828](https://github.com/Rui0828), #1030), Corsair Virtuoso RGB Wireless ([enzorossi11](https://github.com/enzorossi11), #994), HyperX Cloud III S Wireless and Cloud Flight 2 on a shared Instant Pair receiver (#1036), XIBERIA K03S `36F9:C001`.
  - **Controllers:** BEITONG KP40 and KP70B, GameSir Cyclone 2 on its cable or dock.

### Fixed

- **Logitech G435** reconnects, and a clear rise of its voltage shows as charging, by [MatiasOrlandini](https://github.com/MatiasOrlandini) (#997).
- **Logitech over Bluetooth** is no longer listed twice, or greyed out, when it misses a read (#1047).
- **Less memory and CPU:** the GPU temperature comes from Windows instead of NVIDIA's `nvml.dll`, which took about 20 MB at every reading, and the widget no longer hands memory back a hundred times a second.
- **Ring style:** every earbuds layout looks as named, and temperature rings no longer overlap their labels.
- Levels a little above 100 (fresh batteries) show as full ([yoru727](https://github.com/yoru727)).
- MAONO microphones switched off show as disconnected.
- The network sensor's name is translated, and uninstalling no longer leaves a console window running `ping`.

## New in v2.3.1

### Fixed

- **CPU temperature** showed a constant 17 °C on boards that expose a single fixed thermal zone. A zone below 25 °C, or one that never changes for 10 minutes, is no longer taken for the processor, so the CPU temperature simply does not show there (many desktops give Windows no processor temperature).

### Added

- **Ring style and temperatures:** switching a temperature on no longer takes the processor's ring away. The load keeps its ring and the temperature gets a ring of its own, filled from 0 to 100 °C (red from 80 °C), with the reading beside it.

## New in v2.3

### Added

- **Razer mice: DPI on the hover card.** The mouse's on-board stages show as chips with the one in use highlighted; a left click switches to a stage, a right click → *Modify DPI* edits its value (100–20000, stored on the mouse). By [gyq180](https://github.com/gyq180), tried on a Viper Ultimate.
- **CPU and NVIDIA GPU temperatures** (off by default: right-click → *Widget* → *Temperature*), in °C or °F, by [ri-v-al](https://github.com/ri-v-al) (#991).
- **Bangla (বাংলা)**, by [riyazalsodie](https://github.com/riyazalsodie) (#949): 22 languages now.
- **Disconnected devices are marked in the dashboard**, by [denwir](https://github.com/denwir) (#960).
- **More devices**, most of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** Orbital Pathfinder V1 ([fadeinflames](https://github.com/fadeinflames), #944), ATK 1K / 8K dongles `373B:10F0` / `10F1`, 163 more ATK / VXE mice ATK's web driver reads (listed once they answer), ATK A9 Pro Max 2.0 NK and VXE R1 SE+ (Nearlink), MCHOSE V7 Pro, Sprime PM1, ASUS ROG Harpe II Ace and the newer ROG mice on their cables, Ninjutso and NANOS ids.
  - **Keyboards:** ATK A98 Pro ([#581](../../issues/581)), VGN V98Pro V4 (#939) and the other ATK / VGN keyboards ATK's web driver reads, MCHOSE G98 Pro on a SinoWealth receiver ([sanfreewhe](https://github.com/sanfreewhe), #977), NuPhy WH80 and Kick75 IO, ROG Falchion and Falchion RX, SONiX receivers that only answer the device-info read, the CHERRY MX 3.0S "Pokemon" dongle.
  - **Headsets and audio:** HyperX Cloud Flight 2, Razer Kraken V4, Logitech G325 LIGHTSPEED, MAONO DGM20W ([youSayHello1](https://github.com/youSayHello1), #592).
  - **Controllers:** GameSir Cyclone 2 (#952), more G7 Pro editions, NovaPro, Tarantula Pro and the Sapjoy pads, 8BitDo Ultimate 2C on its dongle (experimental).

### Fixed

- **Ring style:** a custom icon no longer sits on a square in the device's colour (#967).
- **`--listen`** writes its report also when a device never answers one of its requests, instead of nothing (#146).
- **AULA and MCHOSE keyboards** can go to sleep: while nobody has used the PC for 30 s they are no longer asked, and show their last level dimmed (#954).
- **HECATE G5 Max:** a receiver that stays silent after a restart is woken once per plug-in, as HECATE's own software does (from [byAmios](https://github.com/byAmios), #929).
- **Windows 10:** the widget sits left of "News and interests" instead of over it (#962; not tried on Windows 10 here).
- **HyperX Cloud Stinger Core:** the last level is kept when the dongle hands back an old reply (#922).
- **VXE MAD R:** while charging, the level last read on battery is shown ([stefan1575](https://github.com/stefan1575), #942).
- **NuPhy keyboards and the VXE X87** show as keyboards over Bluetooth ([3n0tik](https://github.com/3n0tik), #969, #980).
- From [denwir](https://github.com/denwir) (#958): a phone can show its Phone Link level, *Delete device* removes the row only once it happened, *Ignore devices* applies to the quick read, joining devices keeps the earbuds layout and one history point per moment, and two identical MCHOSE G87 V3 receivers are listed separately.

## New in v2.2

### Added

- **Many more devices**, most of them not tried on hardware here. The full list with ids is in the README.
  - **Mice:** AJAZZ AJ139P V3 MAX, ATK A9 Air+ (#940) and A9 PLUS 2.0 NK, HATOR Pulsar 3 PRO ([LysniakAndrii](https://github.com/LysniakAndrii), #914) and Quasar 3WL, DAREU CM610 MAX and AE6 V2, Ardor Gaming Prime, Ironcat One Pro, Glorious Model O PRO Wireless, Red Square Airox SE ([ri-v-al](https://github.com/ri-v-al), #915), Genesis Zircon 660 / 660 Pro / 500 G2, MCHOSE AX5 Pro Max, Ninjutso Sora V3, SteelSeries Prime Mini Wireless, iRocks M31R, Keychron TurboLink 8K and G6 HE 8K, Rapoo `24AE:1214`, LAMZU on the 8K Dongle V2, Fantech-style `32C2:0064`.
  - **Keyboards:** AULA HERO 68 Air / 75 HE, MCHOSE G98 V2 / G98 Pro and Mix 87-III, HATOR Skyfall 65, CHERRY MX 8.3, Keychron K10 HE ANSI ([Demonica22](https://github.com/Demonica22), #916).
  - **Headsets:** SteelSeries Arctis Nova 7 WoW, Razer Nari Essential, Turtle Beach Stealth Pro II, XIBERIA T7 / T10 / K03S / K06S, VXE V1 and Havit H2039BG (experimental).
  - **Controllers:** 8BitDo Ultimate 3C+ over 2.4 GHz ([highemissions](https://github.com/highemissions), #911) and `2DC8:3106`, BEITONG KP20 / KP20D / KP70C.
- **Headphones connected through BlueCaster**, by [4679](https://github.com/4679) (#932).
- The hover card shows **how old a measurement is**, by [ri-v-al](https://github.com/ri-v-al) (#919).
- **`batteryhub-json`** for scripts and other apps: every device once, as JSON, by [igoredm](https://github.com/igoredm) (#908). Built from source (`cargo build --release --bin batteryhub-json`); not part of the setup.

### Fixed

- **Logitech:** a late answer from a sleeping mouse could be taken for the next one and make the level jump.
- A switched-off **Steam Controller** now counts as disconnected.
- **HyperX Cloud Stinger Core:** a stale reply no longer shows as 5 % (#922).
- **HyperX Cloud Stinger 2** and **Razer Barracuda X (2022)** are asked at most once a minute instead of every 10 seconds (the original C++ BatteryHub fixed headsets going mute or dropping the link this way).
- **HECATE G5 Max:** more replies are accepted, and a silent cable no longer hides the receiver (from [byAmios](https://github.com/byAmios), #929).
- **Xbox Wireless Headset:** read from the headset's own status message when Windows gives nothing (#721).
- **Rapoo VT3 Max:** shown on battery too, not only while charging (#424).
- **AKG N9:** answers split into parts are put together.
- **AULA keyboards:** while on the cable, the level from before charging is shown instead of a frozen one.
- **MCHOSE V9 Pro:** the charging and full states are recognised, and one unanswered query no longer removes it.
- **Pulsar** mice on the PRO Dongle: valid replies are no longer rejected.
- Pads that only act as a **DualShock 4** show `?` instead of a constant 5 %.
- **Xbox 360-type pads** are listed beside Xbox controllers.
- **Auto-hidden taskbars** on other monitors: widgets are no longer moved or recreated while the taskbar is hidden (#901, please confirm).
- The mouse behind AJAZZ receivers keeps its level while it sleeps (#915); translated labels fit in *Device information* ([ri-v-al](https://github.com/ri-v-al), #920).
- `--listen`: its OK window opens on top instead of behind PowerShell.

### Changed

- **Under 1 MB in Task Manager:** memory over 0.7 MB is handed back to Windows at once, also at start. On one PC the whole widget takes under half a second of processor time a minute, a third of the original's.
- **Show CPU, GPU and RAM:** the graphics load comes from Windows itself, as in Task Manager; NVIDIA's library (about 20 MB at start) is no longer loaded.
- The *Help* menu's release list and the automatic update check run in short-lived processes of their own.
- **Less processor with Show CPU, GPU and RAM**, most of all at start: the graphics card is asked only what is needed, and the CPU temperature, which never showed a value, is no longer read.
- **Bluetooth** headphones and earbuds read by BatteryHub itself (Sony, Anker Soundcore, Galaxy Buds, Nothing / CMF, Moto Buds) are asked every 5 minutes instead of every minute, so level and charging can lag by that much.
- A **Barracuda X (2022)** that does not answer is asked less and less often: after switching it on, it can take up to 5 minutes to show.

## New in v2.1.1

### Fixed

- The right-click menu came up **empty** when opened from a notification-area icon (a v2.1 bug).
- **DualSense / DualShock 4 over Bluetooth:** BatteryHub no longer switches the controller to full reports by itself, which stopped input in some games (#906).
- **Auto-hidden taskbar:** the widget leaves the screen's edge free, so the taskbar can come up there (#905). On other monitors the widgets now move with the taskbar (#901, the idea of [ncbachh](https://github.com/ncbachh)'s #902).
- Fantech Raigor III no longer shows a false 64%; it shows `?`, as its receiver gives no level (#904).
- AULA F87 Pro V2 on `0C45:FEFE`: the keyboard's whole device-info request is sent. Not tried on hardware here.
- Separating joined connections brings back the settings and battery history from before the join, for joins made from this version on (#818).

### Added

- Rapoo VT9 PRO: charging and full state, by [zhixia11](https://github.com/zhixia11) (#897).
- Keychron M6 and similar mice on the Link-KM receiver `3434:D026`. Not tried on hardware here.
- *Settings* → **PlayStation battery over Bluetooth** (off by default): shows the level again, but some games then ignore the controller until it is turned off and on.
- A warning before joining devices of different kinds (#818).

### Changed

- PlayStation controllers over Bluetooth show `?` unless that option is on, or Steam or a game has already switched them to full reports. USB works as before.

## New in v2.1

### Added

- **Many more devices**, most of them not tried on hardware yet; many of these reads come from the original C++ BatteryHub. The full list with ids is in the README.
  - **Mice:** Pulsar, MCHOSE A5 Pro / Pro Max, Rapoo VT family and VT3 V2, LAMZU, Glorious Model O / D, Ninjutso Ten / Ten Air, VGN, VXE MAD R, ATK, ZOWIE EC-CW, Cooler Master, MSI, Finalmouse, Delux, CHERRY XTRFY, Corsair, MpandaMouse 4K, HyperX Pulsefire and more.
  - **Keyboards:** Semico tri-mode, many more SONiX receivers, ASUS ROG Azoth, MCHOSE K87 V3 / G87 V3 / G75 PRO V2, Cyberlynx RX75 Pro, VGN, Dark Project, ENDORFY, CHERRY, AJAZZ.
  - **Headsets:** HyperX (including Cloud Alpha 2 Wireless), Razer (including BlackShark V3 Pro and V2 HyperSpeed), Sony INZONE, ASTRO, Turtle Beach, JBL Quantum, ASUS ROG, Xbox Wireless Headset, Poly, MOONDROP, AULA Kunlun X5 and more.
  - **Bluetooth:** Sony, Anker Soundcore, Samsung Galaxy Buds, Nothing / CMF, Marshall, JBL Flip 7, GameSir Cyclone Pro, BigBigWon Armor X Pro.
  - **Controllers and more:** 8BitDo in D-input / Bluetooth mode, Flydigi Apex 5, BEITONG, Switch Pro style pads, MAONO microphone.
- **Phone battery from Microsoft Phone Link** (Windows in English, Japanese or Simplified Chinese), by [whytomato](https://github.com/whytomato) (#864).
- **Earbuds battery layout** (device menu): left and right apart, with battery bars, in two lines, or one percentage (#881).
- **Colour by level** (*Widget* → *Colour by level*): green, yellow or red, by [Galako](https://github.com/Galako) (#867).
- **Grey hover card** option (#850).
- Up to **8 slots inside the notification area**, by [whytomato](https://github.com/whytomato) (#862).
- The **setup** and the remaining menu and update texts are translated into all 22 languages.

### Faster and lighter

- Fixed: with *Show CPU, GPU and RAM* on and little room on the taskbar, the widget could switch between rings and its own style without end and use a whole processor core.
- The taskbar is checked far less after windows open and close, and animations are much cheaper to draw.
- Memory is handed back every few seconds: Task Manager usually shows around 1–1.5 MB.

### Fixed

- The widget sits **left of the Windows weather button** and other programs' widgets instead of hiding (#857, #476, [Galako](https://github.com/Galako) #866); *Next to the icons* no longer takes the weather button for the last icon (#889).
- Notification-area icons replace the widget only after about 15 s without room (#609).
- The CPU / GPU / RAM widget on the main taskbar is part of the taskbar like the devices' widget, so it hides and returns with it.
- Connections can be joined again after being separated (#818).
- Two identical Niceboy / AJAZZ receivers are tracked separately (#871).
- Battery history after the clock was set back, expiry of old devices, and saves that could overwrite a newer one (#870, #874).
- Logitech G435 audio checks and quick reads (#870, #875, #876).
- Safer update downloads and setup start (#872, #877–#880, [denwir](https://github.com/denwir)).
- ASUS ROG / TUF mice: a bug that rejected every reply is fixed (#370, please confirm).
- ARDOR GAMING Fury V2 no longer shows 100% as 10%; Sony WH-1000XM5 query (#868); Baseus earbuds are read while another app holds the connection; AirPods are no longer asked like Moto Buds.
- Corsair and HyperX Cloud III fixes, faster MCHOSE charging detection, and controllers' false 100% readings are ignored (from [artxamer](https://github.com/artxamer)'s #869).

## New in v2.0

### Added

- **CPU, GPU and RAM** on the taskbar (off by default, *Widget* → *Show CPU, GPU and RAM*): a widget of its own with its own place, the ring style included, and a card with the last five minutes and the memory used, available and in total. Started from [siniakgleb069-ux](https://github.com/siniakgleb069-ux)'s pull request #814.
- **Battery alerts per device:** your own notification level and XInput vibration with a test button, by [Dewaxe](https://github.com/Dewaxe) (#849).
- **Keep a device on the taskbar when it disconnects** (device menu, off by default).
- **Each monitor its own widget** with *Mirror other widgets* off: style, background, connection icons, CPU / GPU / RAM and shown devices too.
- **Animations:** changing levels slide and rings grow or shrink, the ring style and the compact layout pop in when switched, CPU / GPU / RAM appear and leave smoothly.
- **Icons** for the right-click menu items that had none.
- **The widget inside the notification area** (opt-in registry setting, see the README), by [whytomato](https://github.com/whytomato) (#841).
- **Devices, most of them not tried on hardware yet:** ATK N9 V2 headsets, Akko 8K receivers, Keychron Ultra-Link 8K and M5, HECATE G5 Max, 8BitDo Ultimate 2 Wireless, GameSir `3537:1098`, MOJHON gamepads, Baseus Eli 10i Fit, ARDOR GAMING Fury V2, ROCCAT Kone Pro Air, Redragon M916 / K1NG, MCHOSE A5 Ultra, VGN Dragonfly Turbo, EWEADN S7 / S9, MACHENIKE L9 X1, RK M3, Rapoo VT9 Air and VT7, LAMZU Maya, Zaopin 1K receiver, more CompX mice and SONiX keyboards, and QCY H3 Pro in USB mode. The full list is in the README.
- The window that requests support for a device is translated.

### Fixed

- With no room on the taskbar the widget first switches to rings; notification-area icons only when even those don't fit.
- The widget no longer stays invisible on a second monitor until the mouse goes over it.
- Third-party tray icons no longer cause false "no room" decisions (#822).
- StartAllBack segments: the outer device is no longer cut off (#850, please confirm).
- Compact layout: levels are aligned on one line (#845, #821).
- The hover card follows the taskbar's colour (#806).
- A connection that is off now can be joined with another one (#818).
- Logitech devices show as asleep again instead of disappearing (#586), and a level worked out from the voltage no longer reads too high while charging (#823).
- Moto Buds are read over their classic Bluetooth service.
- AJAZZ AJ139 V2: the level no longer jumps between readings.
- ASUS mice that are just waking up are asked again before no level is shown.
- MCHOSE X9 shows charging and full; a switched-off MCHOSE V9 Pro is no longer shown with a level.

## New in v1.9

- **Every monitor's widget is drawn for that monitor:** right size with different scaling or resolutions (#392, #595), and its own orientation.
- **Mirror other widgets** (on by default): turn it off and each taskbar's widget gets its own place, height and device order.
- **Widget position:** *Before the icons* (centred taskbar icons), and *Change position*: move the widget anywhere along the taskbar with the mouse, a click puts it down.
- **Lock device positions**, **Ring style** (icon inside a ring filled to the level), **Charging animation**, and per device a **Glowing icon**.
- **Your own icon per device** (#476): pick an ICO, PNG, BMP, GIF or JPEG in the device menu; it is scaled and cached, appears in the hover card and in the dashboard (device bar and header), and *Use the built-in icon* puts the original glyph back — the reset entry is always in the device menu (clickable once an icon is set) and is also a button in the dashboard. In ring style the custom icon sits inside the ring.
- **Connection icons** in the Widget menu: a single small grey icon right after the percentage — Wi-Fi with a bright bolt for LIGHTSPEED, Wi-Fi for Wi-Fi / 2.4 GHz, the Bluetooth logo for BT, plus USB / HID glyphs — fading in and out with the same animation when switched on and off. In ring style the icon is spaced clear of the ring.
- **Ring style on power:** the top arc moves aside with rounded ends and a green bolt takes the gap over a one-second animation; unplugging plays it back in reverse. The level is spread over the arc that remains after the gap opens, so 87% fills 87% of the visible ring instead of looking like a whole circle; the round cap no longer leaves stray bright pixels on the unfilled left side. 95% still shows 95%, never a fake 100%.
- **Card on click** (#439): a separate per-device option, so the card can still open on hover *and* be pinned with a left click. While it is pinned the strip stays unlit; moving the mouse away closes the hover highlight but leaves the card open. Old registries that stored this as *On hover: Card on click* keep working.
- **Join two connections of one device** (#644), e.g. Bluetooth and 2.4 GHz of the same keyboard: one reading wins (levels are never averaged), and the connections share one history, statistics and settings. *Separate the connections again* undoes it while keeping the combined history.
- **Devices:** Corsair Harpoon RGB Wireless, also next to an HS80 on one Slipstream receiver (by [yacker05](https://github.com/yacker05), #611); Logitech devices no longer show twice on LIGHTSPEED receivers (by [Bacurovisk](https://github.com/Bacurovisk), #602); WLMOUSE Beast X Mini on its cable and receiver is one device (#4); Steam Controller (2026) on its Puck `28DE:1304` / `1305`, read only by listening to the controller's own reports (#608); Rapoo VT9 PRO on its 1K receiver `24AE:185A` (by [zhixia11](https://github.com/zhixia11), #374, PR #714); Dark Project ME5 Pro on its 8K receiver `3554:F5BC` (by [xottab-ops](https://github.com/xottab-ops), #700, PR #703); EWEADN X23 Pro `04F3:026F` (by [yzcyayaya](https://github.com/yzcyayaya), #629, PR #633); Force One Phantom PRO `3554:F5CC` / `F5CA` (by [fabiop87](https://github.com/fabiop87), #622, PR #624); the Redragon Areson read also covers `25A7:FA4A` (#720); Rapoo VT3 Max Gen2 `24AE:1417` (#424), listened to only; Ninjutso Sora V2 `1915:AE1C` / `AE11` (#479); Sony PULSE 3D `054C:0D5E` (#437), listen-only status reports, nothing sent; Razer BlackShark V2 Pro for PlayStation `1532:1014` (#414), whose dongle is switched to remote mode for the read and back only while its playback and microphone are silent.
- **Unsupported list updated:** newly checked requests and why they can't be read yet (#277, #590, #596, #597, #598, #599, #604, #606, #610, #613); five devices moved out of it after a documented read was found (#374 / #388, #424, #479 / #569, #555). Please comment on an issue if you know a battery read for one of them.
- **Phones (experimental):** a level that stays the same keeps "charging" for 10 minutes, then it ends.
- **Request support for a device** now goes to the device-requests forum on [Discord](https://discord.gg/ST5YWwcCxb): one post per device.
- **Taskbar fixes:** a right-positioned widget stays visible on a secondary taskbar with StartAllBack (#612); a one-second tray-icon change no longer sends a "no room" notification or switches the widget to icons and straight back (#609); a transient layout change can no longer pop the widget out while its right-click menu is open (which closed the menu and left the widget seemingly off until the next tick), and the strip reacts again as soon as the menu closes.
- **Sleep:** a Logitech G435 that does not answer is now left alone for 15 minutes instead of being asked again every minute (#399). Reported for a device that stopped sleeping after support was added; not verified on that user's hardware.

## New in v1.8

### BatteryHub is free
- **BatteryHub is free and will stay free.** Nobody should pay for it; if you did, ask the seller for a refund. Shown once after a new installation, in *Help* and at the top of the README.

### Per device (right-click a device)
- **On hover:** the card, only a short tooltip, or nothing (the hover highlight stays).
- **Card:** its chart and its time left can each be turned off; without time left the card has no empty gap.
- **Battery only:** only the level is shown, nothing is recorded or worked out for the device. It asks first, because turning it on deletes the device's history.
- **Delete device** in the dashboard, for devices that are not connected.

### Phones over Bluetooth (experimental)
- **Phones** (e.g. iPhones) are read over the standard Bluetooth LE Battery Service and kept connected between reads, so the level keeps updating. Otherwise the level is the one Windows has, which many phones only update when they reconnect, so it can stay old.
- **Rising level means charging** (optional, also experimental, per phone): for phones whose charging state can't be read, a rising level counts as charging until it falls again.
- Tested on an iPhone 16.

### Taskbar
- **Widget position:** *Left*, *Next to the icons* (also with centred icons) or *Right*; the widget glides to its new place, on every monitor.
- **Taskbar full:** the widget hides where it would cover task buttons (per monitor); with no room on any taskbar, the levels move to notification-area icons, with a notification, until there is room again.
- **Compact layout:** icons above percentages (by [DyAvr](https://github.com/DyAvr), #456), popping in on every monitor.
- **Stardock Start11** works (by [artxamer](https://github.com/artxamer), #512).
- The tray icon can hide when no device is connected, and the refresh icon animates on every monitor.

### Right-click menu
- **Shorter:** *Widget*, *Settings*, *Help* and *Exit* (by [artxamer](https://github.com/artxamer), #520).
- **Help:** check for updates, install another version, request support for a device, GitHub, Discord, the free notice and the latest releases.

### New devices
- Logitech G435 on the older dongle (by [DopleZZ](https://github.com/DopleZZ), #481), HyperX Pulsefire Saga Pro (by [stanzeman](https://github.com/stanzeman), #553), Darmoshark M3 PRO (by [4679](https://github.com/4679), #511), ROG OMNI receiver (by [TIGamingTV](https://github.com/TIGamingTV), #452), JBL Quantum 800 (by [basziee](https://github.com/basziee), #443), Hitscan Hyperlight X (by [Dyzson](https://github.com/Dyzson), #427) and Hyperlight, Sony INZONE H5, G-Wolves mice, BEITONG KP70, Flydigi Vader 5 Pro, more ASUS ROG / TUF mice, VGN Dragonfly 4K and F2 Pro Max (#524), AJAZZ 8K receiver, MEETION mice.

### Fixed
- Logitech G435 on its newer dongle was never read; Audeze Maxwell; G733 level (by [TIGamingTV](https://github.com/TIGamingTV), #478); Smailwolf / AJAZZ `A8A5:2255` below 100 % (by [elcio96](https://github.com/elcio96), #494); a PMO wired keyboard without a battery showed 0 % (#434).
- The widget no longer disappears for up to a minute after it gets wider.
- Updates come only from this repository.

## New in v1.7.6

- **New devices:** Logitech G435 on its newer dongle (`046D:0ADF`) and ASTRO A20 X (`046D:0B35`), Razer BlackShark V2 Pro for Xbox (`1532:0A49`), Audeze Maxwell and Maxwell 2 (`3329:4B19` / `4B29`), HyperX Cloud II Wireless on the HP dongle (`03F0:0696`), Fractal Design Scape (`36BC:0001`), Attack Shark R11 Ultra (`3554:FB44`), ROG Strix Impact II Wireless (`0B05:1949`) and mice on the Incott 8K receiver (`093A:522C`).
- **Logi Bolt:** a sleeping keyboard or mouse on a Bolt receiver stays listed (by [NanoBitrin](https://github.com/NanoBitrin), #363).
- **Icon colour:** per device in its menu: the taskbar's, the brand's (e.g. Razer green, Logitech blue), a ready-made one or your own. Optionally red at the warning level.
- **Earbuds:** both buds in the right-click menu (L / R), and each bud turns red on its own.
- **Auto-hiding taskbars:** the right-click menu stays open with StartAllBack too.

## New in v1.7.5

- **New devices:** Logitech G522 LIGHTSPEED (`046D:0B18`) and G735 (`046D:0AD8`), HyperX Cloud Core Wireless (`0951:173F`), Razer BlackShark V3 X (`1532:057D`) and Kraken V3 Pro (`1532:052C`), MCHOSE V9 Pro 2 (`3837:6011`) and V9 Turbo+ (`3837:600A`), DAREU EM901X (`260D:1074`), Fantech Helios Go XD5 (`25A7:FA7C`) and Raigor (`1EA7:0066`), mice on the Niceboy MW400 receiver (`248A:FA02`), the Zaopin 8K (`3554:F527`) and ATK NK (`373B:10C9`) receivers, HyperX Cloud III Wireless (`03F0:05B7`), HyperX Cloud Stinger 3 Wireless (`03F0:03C6`, tested by [adskiykrik](https://github.com/adskiykrik), #313), VGN Dragonfly 3 Pro (`391D:1A03`, tested by [PromiseTzZ](https://github.com/PromiseTzZ), #272), and from [Simdrom](https://github.com/Simdrom)'s #311: ASTRO A50 X, ATK ZERO, MCHOSE L7 Ultra+ and X9, Machenike L7 Mix, DAREU EK75 Pro, IPI PIAO, AJAZZ AK820 MAX on `0C45:FEFC` and AJAZZ AJ159P.
- **Numbers in your language:** decimal comma where your language uses one (by [Bacurovisk](https://github.com/Bacurovisk), #255).
- **Battery time estimates:** a drop is no longer counted as a rise when charging starts, and the hours a device keeps showing the level it reached after a charge no longer make the battery look longer-lasting (a mouse at 3 days could jump to 8).
- **Right-click menu:** belongs to the widget you clicked, so it should stay open on auto-hiding taskbars.

## New in v1.7.4

- **Other monitors:** the widget no longer disappears from another monitor's taskbar when a borderless window covers that monitor (e.g. Wallpaper Engine after a click on the desktop); it steps aside only for real full-screen games and videos, exactly when Windows moves the taskbar behind them.

## New in v1.7.3

- **New devices:** SteelSeries Arctis GameBuds X (`1038:2317`, by [Simdrom](https://github.com/Simdrom), #246) and ASTRO A50 Gen 4 on its base station (`9886:002C`, #248).
- **Dashboard:** right at the top of the right-click menu, and it now lists every device with saved history, also the ones not connected right now.
- **Earbuds:** both buds' levels on the taskbar (left over right on a vertical taskbar) and in the card, and the charging case's level next to the name (AirPods).
- **Vertical, auto-hiding and other monitors' taskbars:** the widget shows on every monitor's vertical taskbar right above its clock, pops in and out when it appears on or leaves a monitor, animates smoothly there, and steps aside for full-screen games; the right-click menu stays open on an auto-hiding taskbar.
- **Card:** red chart and forecast at or below the device's warning level, and smoother switching between devices (also between cards of different height).

## New in v1.7.2

- **New devices:** RAWM Leviathan V4 on the RAWM HS Receiver (`1915:2346`, #188), GameSir G7 Pro 8K with its exact level instead of the Xbox one (by [denwir](https://github.com/denwir), #238) and Smailwolf RS6 (by [elcio96](https://github.com/elcio96), #233, #208); Corsair mice other than the Scimitar on Slipstream receivers, e.g. M65 RGB Ultra Wireless (#202).
- **Translations:** receiver names and the display side ("Display 2 (left)") are now translated in every language (by [Bacurovisk](https://github.com/Bacurovisk), #237).

## New in v1.7.1

- **New devices:** Razer Barracuda X (2022) on its 2.4 GHz dongle (`1532:0550` / `1532:0552`, #214, #186) and HyperX Cloud II Wireless (`0951:1718`, #200).
- **Taskbar animations:** devices pop in and out, the others slide aside to make room (with motion blur), and the "no devices" icon no longer flashes before the first check.
- **Better Portuguese (Brazil)** by [Bacurovisk](https://github.com/Bacurovisk) (#222).

## New in v1.7

- **21 languages** (#177): besides English, 20 new ones: Polish, German, French, Spanish, Portuguese (Brazil), Italian, Dutch, Czech, Hungarian, Swedish, Russian, Ukrainian, Turkish, Japanese, Korean, Chinese (Simplified), Chinese (Traditional), Vietnamese, Indonesian and Thai. BatteryHub follows the Windows language by default; pick another or make your own under *Language*.
- **Move and swap devices on the taskbar:** drag a device onto another place with the mouse (the others slide aside), or use *Move left / Move right* in its menu. Every device keeps its place, and a new device starts on the far left.
- **Hide a device** from the taskbar from its menu (#176).
- **AirPods and other earbuds:** their own icon, the weaker bud on the taskbar, a chart per bud in the card, and charging updates within seconds.
- **New dashboard look**, and the card's forecast per hour when you move the mouse along the chart.
- **New devices:** ASTRO A50 Gen 5 and Pulsar XS-1 TenZ (by [fevegit](https://github.com/fevegit), #174), NZXT Lift Elite (by [BatuDege](https://github.com/BatuDege), #184), Corsair Scimitar, SteelSeries Arctis Nova Pro Omni and the dock battery (by [Simdrom](https://github.com/Simdrom), #189), Cidoo QK61 V2 and other keyboards on `36B0:3002` (#175), Ardor Gaming receivers (#181, #185), IO Nova SE on its cable (#172).
- **Fixes:** Corsair headsets answering on another report (#161); devices not seen for 7 days are forgotten; times follow your current time zone.

## New in v1.6.1

- **New devices:** Gravastar Mercury X (#170), LAMZU 1K Champion (#149), IO Aurora (#151), Red Square Kiro (#153), VGN DragonFly F2 Ultra+ (#166), Corsair Void Wireless v2 (#168) and HS80 RGB Wireless (#161), Keychron Nape Pro on the Link-KM (#142), MCHOSE G3 V2 (#158).
- **Attack Shark X6 / R1** showed 10 % when full: its level is now read correctly (#8). Mice on the Xenta receiver show their model name (X11, X3 Max, V3 Pro, V6, IO Nova SE).
- **Refresh battery every 1 / 5 minutes** works again instead of opening another window (#171).

## New in v1.6

- **New devices:** Logitech G PRO X 2 LIGHTSPEED (#112) and G321 (#107), Razer Nari (#110), Corsair Virtuoso XT (#118) and HS80 MAX (#121), HyperX Cloud Alpha Wireless (#116), ASUS ROG Pelta (#133), ATK N9 Pro / N9 Ultra (#115, #129), ATK Mercury I (#134), ATK F1 V2 8K dongle (#130), MCHOSE K99 V3 / G75 V2 keyboards (#123, #126), Endgame Gear XM2w / OP1w 4k (#128), Redragon 2.4G receivers (#109, and SinoWealth from NeroHole in #111).
- **New setup** in a Windows 11 style window: install, update, reinstall, go back to any older release, and uninstall from Settings > Apps, keeping your settings and history unless you choose otherwise.
- **Device dashboard** (right-click a device): 7-day chart with charging marked, charge and discharge sessions, battery life and time left.
- **Battery history kept 7 days** and across restarts; nothing is made up where BatteryHub wasn't running.
- **Rename devices** and get a **notification at 5%**; device menu with icons.
- **Left or right taskbar** works (#127).
- **Hover card about 10x lighter** on the CPU when moving between devices.
- **Safer updates:** a release is installed only with a matching SHA-256 checksum.

## New in v1.5

- **About 40 newly supported devices** from your requests: HyperX (Cloud III S, Cloud II Core, Cloud Flight, Stinger Core), Razer BlackShark V2 Pro and Barracuda X Chroma, Corsair HS70 Pro, Logitech G533, Jabra Link 390, BenQ ZOWIE, Keychron Link, Flydigi Apex 6, and many AULA, MCHOSE, ATK, VXE, LAMZU, Scyrox, VGN, AJAZZ, EWEADN, Epomaker, Darmoshark and Delux mice and keyboards. Full list in the README, plus a list of devices that can't be supported and why.
- **Logitech receivers work without G HUB** (#41).
- **Other monitors:** the widget sits right next to each taskbar's clock and appears on all taskbars at once.
- **New option:** show as notification-area icons that Windows arranges (drag between other tray icons, no overlap with other widgets).
- **Hover card** with the device's level and a chart of the last 24 hours (kept for 24 hours only).
- **Shares the taskbar:** sits left of other programs' taskbar widgets instead of on top.
- **Contributions:** FNATIC BOLT (#48) and HyperX Cloud Flight tested on hardware (#93).
- **Hover highlight** like the taskbar's buttons, **only one copy** can run, and **less memory** (about 0.1–0.2 MB most of the time).

## New in v1.4.1

- Built with the Rust 2024 edition (was 2021). No change in behaviour.

## New in v1.4

- **Install updates silently** (menu, with the automatic check): new versions install in the background without asking or showing anything.
- **Razer BlackShark V3** also over its USB cable.

## New in v1.3.4

- **WLMOUSE** Beast X / Mini / Mini Pro / Max mice.
- **Razer BlackShark V3** headset over its HyperSpeed dongle.

## New in v1.3.3

- **Attack Shark mice:** fixed the mouse not showing up (e.g. X1); now also shows when it is on power.
- **`--listen VID:PID`** diagnostic: records what a device sends, for device requests.

## New in v1.3.2

- **Attack Shark mice** (e.g. X1) on the Xenta 2.4 GHz receiver (1D57:FA60): battery level and *Charging*, shown as asleep while the mouse is off. Protocol from [Attack Shark Battery KDE](https://gitlab.com/gabriel17166/Attack-Shark-Battery-KDE) by Gabriel Marques Ferrarezi (MIT). Not yet confirmed on hardware under Windows; please report in [#2](https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/2) whether it works for you.

## Fixed in v1.3.1

- **Request support for a device:** the issue it opens showed the version as `vv1.3`; it now says `v1.3.1`.

## New in v1.3

- **New black-and-white icon** for the program, the setup and the shortcuts.
- **Position on the taskbar** now moves the widget in 20 px steps (20 to 200 px).
- **Height on the taskbar:** new menu to move the widget 5 / 10 / 15 px up or down.
- **Listed in Settings → Apps:** BatteryHub now shows up under *Installed apps* with its version, and *Uninstall* there removes it cleanly. The setup keeps a copy of itself in the program folder for this. This also prepares BatteryHub for winget.
- **No Visual C++ Redistributable needed:** the program and the setup now start on a clean Windows. Before, they needed `VCRUNTIME140.dll`, which most PCs have but some don't.
- **Faster automatic update check:** about 2 s after start instead of 20 s. If the network is not up yet (e.g. right after sign-in), it tries again every 15 s, up to 8 times.

## New in v1.2.2

- **Update finished:** after an update (from the menu or with the setup), BatteryHub says once which version it was updated from and to.
- **No flash on the main taskbar** at start-up when the widget is set to show only on another monitor.

## New in v1.2.1

- **Show widget on** (right-click menu, with more than one monitor), like the original: *All monitors*, *Main monitor only*, or *Display 2 (left) only* for any other monitor. The monitor is remembered by its identity; while it is unplugged, the widget is on the main taskbar.
- **Position on the taskbar:** next to the notification area or 40 / 80 / 120 / 160 / 200 px from it, to make room for other taskbar widgets (e.g. an iCUE sensor).
- **Background behind taskbar text (for translucent taskbars):** optional rounded plate in the taskbar's colour, off by default.

## New in v1.2

- **ROCCAT Syn Max Air** headset (1E7D:3A3F) over its 2.4 GHz receiver: level from the battery voltage, *Charging* / *Full* on the dock, disappears when switched off. Contributed by [BrooklynBanana](https://github.com/BrooklynBanana). ROCCAT Swarm must not run at the same time (it holds the receiver).
- **Request support for a device...** (right-click menu): lists every device BatteryHub can see (HID, USB, Bluetooth). Pick the one that is not shown, check its name and type, add notes, and *Send* opens a GitHub issue in your browser, filled in with exactly what the window shows (name, type, notes, vendor / product id, HID and USB interface summary, Windows build). You submit it there; nothing is sent from the app. *Copy full report* copies the same plus the list of all devices. Also `batteryhub-taskbar.exe --report`. Light or dark, following the Windows app theme.
- **Automatically start with Windows** (menu): switch the autostart entry on or off without the setup.
- **Automatically check for updates** (menu, off by default): checks once when BatteryHub starts and, if there is a new version, asks whether to update.
- **Shorter tooltip:** `PRO 2 LIGHTSPEED: 96%` (plus charging / full / asleep).
- **Setup:** the autostart line shows the registry entry (`HKCU\...\Run\BatteryHub Taskbar`) instead of the program path.

## v1.1

- **Check for updates** (right-click menu): asks GitHub for the latest release and shows "No new updates" or "A new update is available: v1.1 -> v1.x - update now?". On *Yes* the setup is downloaded, verified against the release's SHA-256 checksum and started; it updates and restarts BatteryHub.
- **About 0.2 MB of RAM when idle** (Task Manager "Memory" column; was about 1.1 MB): memory that is only needed for a moment is handed back to Windows after every read and Bluetooth check, and settings are cached instead of read from the registry every second.
- **Setup:** when it is done (install, update, uninstall or exit), it thanks you, links to the project for a star and closes itself after 5 seconds. On an error it stays open.

## Fixes since v1.0 (v1.0.1 / v1.0.1.1)

- Unplugged receiver / cable: its device disappears at once instead of showing "asleep".
- Bluetooth devices (AirPods...) disappear / appear right when they disconnect / connect; AirPods only while connected to this PC.
- Headsets switched on or off on a 2.4 GHz dongle, and mice waking up behind a receiver, show within ~10 s.
- No duplicate, garbled strip after an Explorer restart (seen on the small Windows 10 taskbar of ExplorerPatcher).
- Safe fallback to notification-area icons on a vertical taskbar or an unknown Explorer layout; unit tests and CI.

## Which file do I need?

| Your PC | File |
|---|---|
| **Windows 10 / 11 on Intel or AMD** (almost every PC and laptop) | `BatteryHub-Taskbar-Setup-v3.0-x64.exe` |
| **Windows on ARM** (Snapdragon laptops such as Copilot+ PCs with Snapdragon X, Surface Pro X) | `BatteryHub-Setup-v3.0-arm64.exe` |

Not sure? *Settings -> System -> About -> System type*: "x64-based processor" is the first file, "ARM-based processor" the second. There is no version for macOS or Linux.

Both setups are code-signed. A new version may still show a SmartScreen warning at first: click *More info* -> *Run anyway*.
