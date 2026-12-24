# Memory and CPU: BatteryHub (Rust) vs. original BatteryHub (C++) 1.1.0

Measured on 2026-11-21 on Windows 11 (build 26300), x64, with the same devices connected: Logitech PRO 2 LIGHTSPEED, SteelSeries Arctis Nova 3P receiver and AirPods (Bluetooth). Both programs used their defaults: taskbar strip, battery refresh every minute.

Each program was sampled every 2 s with [`measure.ps1`](measure.ps1), which reports the numbers Task Manager shows. "Steady" means after start-up (t ≥ 30 s).

## Latest: side by side, v3.0 vs. C++ 1.1.5

Measured on 2026-12-23, both programs at once, sampled every 2 s for 120 s after 35 s to start. The Rust program was a test build of 3.0 (build 128) with the release's optimization and debug assertions on, because only such a build can run on a copy of the settings; the C++ version was the installed 1.1.5 with its own settings, showing the devices only. A second installed copy of BatteryHub kept running on the same PC during both runs, and the PC was in light use. Whether a song played during the run with the add-ons was not recorded; an animated music widget costs more. Raw samples: [`side-by-side-rust-v3.0.csv`](side-by-side-rust-v3.0.csv), [`side-by-side-rust-v3.0-addons.csv`](side-by-side-rust-v3.0-addons.csv), [`side-by-side-cpp-1.1.5.csv`](side-by-side-cpp-1.1.5.csv), [`side-by-side-cpp-1.1.5-run2.csv`](side-by-side-cpp-1.1.5-run2.csv).

| | **Rust v3.0**, add-ons off | C++ 1.1.5, same run | **Rust v3.0**, add-ons on | C++ 1.1.5, same run |
|---|---:|---:|---:|---:|
| RAM in Task Manager, median | **1.54 MB** | 2.79 MB | 3.95 MB | **2.85 MB** |
| RAM in Task Manager, average | **1.43 MB** | 2.74 MB | 3.61 MB | **2.84 MB** |
| RAM in Task Manager, max | **2.69 MB** | 3.56 MB | 5.39 MB | **3.16 MB** |
| Working set incl. shared system DLLs, average | **5.32 MB** | 10.55 MB | **10.35 MB** | 10.56 MB |
| Private bytes (commit), average | **5.40 MB** | 6.44 MB | 10.13 MB | **6.54 MB** |
| CPU time per minute | **1.27 s** | 1.88 s | **1.81 s** | 1.92 s |
| Threads (max) | **17** | 18 | 25 | **17** |
| Handles (max) | 426 | **390** | 675 | **405** |

## Side by side, v2.2 vs. C++ 1.1.1

Measured on 2026-11-30, set up as for v2.1 below. Raw samples: [`side-by-side-rust-v2.2.csv`](side-by-side-rust-v2.2.csv), [`side-by-side-cpp-1.1.1-v2.2.csv`](side-by-side-cpp-1.1.1-v2.2.csv). The C++ app's CPU time varies from run to run (1.19–1.56 s a minute over two days).

| | **Rust v2.2** | C++ 1.1.1 |
|---|---:|---:|
| RAM in Task Manager ("Memory" = private working set), median | **0.44 MB** | 2.84 MB |
| RAM in Task Manager, average | **0.42 MB** | 2.80 MB |
| RAM in Task Manager, max | **0.68 MB** | 3.11 MB |
| Working set incl. shared system DLLs, average | **1.30 MB** | 10.27 MB |
| Private bytes (commit), average | **4.18 MB** | 6.44 MB |
| CPU time per minute | **0.44 s** | 1.37 s |
| Threads (max) | **11** | 17 |
| Handles (max) | **301** | 409 |
| Program file | 3,032 KB | **2,630 KB** |

### Memory under 1 MB: with CPU, GPU and RAM on

One build at a time with the settings of a real installation (CPU, GPU and RAM widget on, ring style, mirrored on two monitors, automatic update check on), a small window opened and closed every 15 s, private working set sampled every 5 ms. "Once a second" is what Task Manager would show.

| | **v2.2** | v2.2 before these changes |
|---|---:|---:|
| First 5 s: once a second, max | **0.68 MB** | 28.97 MB |
| Later: median | **0.48 MB** | 2.41 MB |
| Later: once a second, max | **1.06 MB** (1 of 95 over 1 MB) | 28.20 MB |
| Later: any sample, max | **3.54 MB** | 28.32 MB |
| Committed memory, max | **8.6 MB** | 30.9 MB |
| CPU, busiest second of the first 5 s (of 12 threads) | **1.46 %** | 6.1 % |
| CPU, busiest second later | 0.70 % | 0.64 % |
| CPU time per minute later | 1.25 s | 0.89 s |

(Here 1 MB is 1000 KB. v2.2: one run of 100 s; before: one of 70 s, on another day.) What changed: a thread looks at the resident private memory every 10 ms and hands everything back when it is over 700 KB; the graphics load comes from `D3DKMTQueryStatistics` instead of `nvml.dll`; the automatic update check runs in a process of its own. For the processor: the CPU temperature counter, 455 ms of CPU to open and never showing a value (wrong unit), is gone; a graphics card listed several times is asked once, and an engine that never ran only every 30 s (11 ms a read before, 3 ms now); the sensors' sliding digits get fewer frames. Looking every 30 ms instead took about 0.35 s a minute less, with more of the once-a-second looks over 1 MB (15 of 515). The sections below were measured before the memory thread.

### Memory: the release list in a process of its own

Each build ran alone for 100 s (after 15 s to start) while a small window was opened and closed every 15 s; two runs each, in turn.

| | **v2.2** | v2.2 loading the list itself |
|---|---:|---:|
| RAM in Task Manager, median | **1.40 / 1.44 MB** | 1.71 / 1.69 MB |
| RAM in Task Manager, 95 % of samples below | **1.54 / 1.61 MB** | 1.90 / 1.90 MB |
| RAM in Task Manager, max | **1.71 / 1.78 MB** | 2.39 / 2.40 MB |
| Private bytes (commit) | **3.98 / 3.96 MB** | 4.86 / 4.85 MB |
| CPU time per minute, counted in cycles | 144 / 135 ms | 134 / 154 ms |

(Here 1 MB is 1000 KB.) Fetching the list for the Help menu loaded 16 network and TLS libraries (`webio.dll`, `schannel.dll`, `ncrypt.dll`, `DNSAPI.dll` and others) into the widget, where they stayed.

### Before and after the v2.2 optimizations

Each build ran alone for 100 s (after 15 s to start) while a small window was opened and closed every 15 s; two runs each, in turn. No Bluetooth device was connected (several were paired).

| | **v2.2** | v2.2 without them |
|---|---:|---:|
| CPU time per minute | **122 / 131 ms** | 216 / 159 ms |
| CPU time per minute, counted in cycles | **163 / 165 ms** | 277 / 210 ms |
| RAM in Task Manager, median | 1.70 / 1.74 MB | 1.74 / 1.78 MB |

What changed: the paired Bluetooth devices are listed once and only their connection is read until one connects; USB and HID devices are listed without building device sets; the taskbar's alignment and auto-hide settings are read once a tick.

## Earlier: side by side, v2.1 vs. C++ 1.1.1

Measured on 2026-11-29, both programs running at the same time on the same PC (Windows 11 build 26300, x64, two monitors), the same devices connected (Logitech receiver, SteelSeries 2.4 GHz headset dongle, Bluetooth), default refresh (every minute), the CPU / GPU / RAM widget off. The C++ app was given 75 s to start, then both were sampled every 2 s for 3 minutes with [`compare.ps1`](compare.ps1) (44 samples each). Raw samples: [`side-by-side-rust-v2.1.csv`](side-by-side-rust-v2.1.csv), [`side-by-side-cpp-1.1.1-v2.1.csv`](side-by-side-cpp-1.1.1-v2.1.csv).

| | **Rust v2.1** | C++ 1.1.1 |
|---|---:|---:|
| RAM in Task Manager ("Memory" = private working set), median | **1.38 MB** | 2.45 MB |
| RAM in Task Manager, average | **1.34 MB** | 2.44 MB |
| RAM in Task Manager, max | **2.01 MB** | 3.28 MB |
| Working set incl. shared system DLLs, average | **4.72 MB** | 9.72 MB |
| Private bytes (commit), average | **4.78 MB** | 6.73 MB |
| CPU time per minute | **0.21 s** | 1.20 s |
| Threads (max) | **12** | 17 |
| Handles (max) | **391** | 420 |
| Program file | 2,936 KB | **2,630 KB** |

### What changed after the measurements below

Each run alone, about 100 s after 30 s to start, sampled every 0.9 s, before and after the memory is handed back again (a second after each receiver check, else every 10 s):

| | without | **v2.1** | without, with CPU / GPU / RAM | **v2.1, with CPU / GPU / RAM** |
|---|---:|---:|---:|---:|
| RAM in Task Manager, median | 2.19 MB | **0.91 MB** | 3.14 MB | **1.50 MB** |
| RAM in Task Manager, max | 2.43 MB | **2.35 MB** | 3.35 MB | **3.11 MB** |
| CPU time per minute | 0.18 s | **0.13 s** | 0.59 s | **0.40 s** |

The differences in CPU time between these runs are within their spread. The CPU / GPU / RAM widget's redraw loop on a nearly full taskbar, reproduced with a pretend taskbar item: 58 s of CPU a minute and 27.8 MB before the fix, 0.55 s and 2.6 MB after it.

## Earlier: side by side, after v2.0 vs. C++ 1.1.1

Measured on 2026-11-29, both programs running at the same time on the same PC (Windows 11 build 26300, x64, two monitors), same devices connected (Logitech receiver, SteelSeries 2.4 GHz headset dongle, Bluetooth), default refresh (every minute). The C++ app was given 75 s to start, then both were sampled every 2 s for 3 minutes with [`compare.ps1`](compare.ps1) (44 samples each). Raw samples: [`side-by-side-rust-next.csv`](side-by-side-rust-next.csv), [`side-by-side-cpp-1.1.1-2026-11-29.csv`](side-by-side-cpp-1.1.1-2026-11-29.csv).

| | **Rust, after v2.0** | C++ 1.1.1 |
|---|---:|---:|
| RAM in Task Manager ("Memory" = private working set), median | **2.32 MB** | 2.67 MB |
| RAM in Task Manager, average | **2.28 MB** | 2.57 MB |
| RAM in Task Manager, max | **2.46 MB** | 3.32 MB |
| Working set incl. shared system DLLs, average | **10.51 MB** | 10.59 MB |
| Private bytes (commit), average | **4.74 MB** | 6.48 MB |
| CPU time per minute | **0.27 s** | 1.32 s |
| Threads (max) | **12** | 15 |
| Handles (max) | **379** | 404 |
| Program file | 2,914 KB | **2,630 KB** |

### Processor spikes and memory jumps (v2.0 vs. after)

Each build ran alone for 100 s (after 15 s to start) while a small window was opened and closed every 15 s, so that the taskbar changed. Memory and CPU cycles were sampled every 0.2 s; the processor has 12 threads.

| | **after v2.0** | v2.0 |
|---|---:|---:|
| CPU time per minute | **165 ms** | 1061 ms |
| Busiest second | **27 ms (0.22 %)** | 153 ms (1.27 %) |
| Page faults per second | **52** | 2467 |
| Samples where memory moved by more than 400 KB | **2 of 500** | 46 of 500 |
| RAM in Task Manager, median / max | 2.34 / 3.89 MB (start-up) | 0.08 / 2.09 MB |

What changed: the taskbar's items are fetched from its Windows 11 XAML window in one call; next to the clock they are checked once after a window opens or closes instead of four times; memory is no longer handed back after every read; Windows' segment heap.

## Earlier: side by side, v1.7.3 vs. C++ 1.1.1

Measured on 2026-11-25, both programs running at the same time on the same PC (Windows 11 build 26300, x64, two monitors), same devices connected (Logitech PRO 2 LIGHTSPEED receiver, SteelSeries 2.4 GHz headset dongle, Bluetooth), default settings (refresh every minute). The C++ app was given 75 s to start, then both were sampled every 2 s for 3 minutes with [`compare.ps1`](compare.ps1) (44 samples each). Raw samples: [`side-by-side-rust-v1.7.3.csv`](side-by-side-rust-v1.7.3.csv), [`side-by-side-cpp-1.1.1.csv`](side-by-side-cpp-1.1.1.csv).

| | **Rust v1.7.3** | C++ 1.1.1 |
|---|---:|---:|
| RAM in Task Manager ("Memory" = private working set), median | **0.09 MB** | 2.88 MB |
| RAM in Task Manager, average | **0.20 MB** | 2.84 MB |
| RAM in Task Manager, max | **1.82 MB** | 3.73 MB |
| Working set incl. shared system DLLs, average | **0.58 MB** | 10.51 MB |
| Private bytes (commit), average | **5.33 MB** | 6.78 MB |
| CPU time per minute | **0.23 s** | 1.52 s |
| Threads (max) | **10** | 17 |
| Handles (max) | **379** | 427 |
| Program file | **1,598 KB** | 2,630 KB |

v1.7.3 does much more than v1.1 (about 60 drivers, the hover card with forecast, the dashboard, copies on other monitors, animations); its CPU time per minute doubled (0.11 -> 0.23 s), its memory went down.

## Earlier: side by side, v1.1 vs. C++ 1.1.0

Both programs running at the same time on the same PC (Windows 11 build 26300, x64), same devices connected (Logitech PRO 2 LIGHTSPEED receiver, SteelSeries Arctis Nova 3P dongle, Bluetooth), default settings (refresh every minute). The C++ app was given 75 s to start (it restarts itself once), then both were sampled every 2 s for 3 minutes with [`compare.ps1`](compare.ps1). Raw samples: [`side-by-side-rust-v1.1.csv`](side-by-side-rust-v1.1.csv), [`side-by-side-cpp-1.1.0.csv`](side-by-side-cpp-1.1.0.csv).

| | **Rust v1.1** | C++ 1.1.0 |
|---|---:|---:|
| RAM in Task Manager ("Memory" = private working set), median | **0.20 MB** | 4.66 MB |
| RAM in Task Manager, average | **0.33 MB** | 4.65 MB |
| RAM in Task Manager, max | **0.82 MB** | 4.92 MB |
| Working set incl. shared system DLLs, average | **1.27 MB** | 27.47 MB |
| Private bytes (commit), average | **4.59 MB** | 5.98 MB |
| CPU time per minute | **0.11 s** | 0.88 s |
| Threads (max) | **9** | 15 |
| Handles (max) | 367 | 375 |
| Program file | **500 KB** | 1,958 KB |

Handles stayed flat (366 -> 367) over the run, and the Rust process used 16 GDI objects, so there is no leak. Rust v1.1 has more handles than v1.0 (229) because of the newer features: device-change notifications, the hover tooltip and Bluetooth connection checks.

## RAM as Task Manager shows it (v1.1)

v1.1 hands memory back to Windows after every periodic job (battery read, Bluetooth check every 3 s, receiver check every 10 s) and caches its settings instead of reading the registry every second. Private working set of v1.1, sampled every second for 90 s after start-up:

| | v1.0.1.1 | **v1.1** |
|---|---:|---:|
| Median | 1.12 MB | **0.20 MB** |
| Average | 1.05 MB | **0.21 MB** |
| 90th percentile | - | **0.21 MB** |
| Max (briefly, during a full read) | 1.36 MB | 1.52 MB |

## RAM as Task Manager shows it (v1.0.1)

Task Manager's default "Memory" column is the **private working set**: memory that belongs to the program alone and is in RAM right now. Measured with the `\Process(*)\Working Set - Private` counter, 30 samples over 60 s for each program (measured one after the other, default settings):

| | **Rust** | C++ 1.1.0 |
|---|---:|---:|
| Private working set, average | **0.76 MB** | 4.15 MB |
| Private working set, max (during a read) | **1.39 MB** | 4.29 MB |

## Result

| | **Rust v1.0** | C++ 1.1.0 | Difference |
|---|---:|---:|---:|
| Program file size | **368 KB** | 1,958 KB | −81% |
| Working set (avg, steady) | **2.4 MB** | 29.4 MB | −92% |
| Working set during a read (peak) | **17.8 MB** | 29.8 MB | −40% |
| Private memory (avg, steady) | **3.2 MB** | 5.6 MB | −43% |
| Handles (max) | **229** | 392 | −42% |
| Threads (max) | **10** | 15 | −33% |
| CPU time per minute (steady) | **~0.02 s** | ~0.64 s | −97% |

## What the optimisation changed (Rust, before → after)

Both builds were measured back to back under the same conditions (3 minutes each, the C++ app running at the same time in both runs): [`baseline.csv`](baseline.csv) and [`optimized.csv`](optimized.csv).

| | Before | After |
|---|---:|---:|
| Working set (avg, steady) | 23.7 MB | **2.4 MB** |
| Private memory (avg, steady) | 3.9 MB | **3.2 MB** |
| Handles (max) | 303 | **229** |
| CPU time per minute | 0.37 s | **0.02 s** |

What was changed:

1. **Bluetooth LE listening only while reading.** The AirPods / Fast Pair broadcast watcher used to run all the time and handle every advertisement nearby (dozens per second). It now runs for the few seconds of each read and is stopped in between. This is the main CPU saving.
2. **No full device scan on every read.** The HID device list (which opens every HID device) is cached. It is rebuilt only at start-up, after a device connects or disconnects, on *Refresh devices*, and at least every 10 minutes. Container ids of devices are cached too.
3. **Bluetooth fallback reads only Bluetooth device nodes** (`BTHENUM`, `BTHLE`, `BTHLEDEVICE`) instead of enumerating every device node on the system.
4. **Windows.Gaming.Input is loaded only when an Xbox-type controller is present** (an XInput slot in use, or a Microsoft / GameSir gamepad over Bluetooth).
5. **No IME / text services**, since the program never takes text input.
6. **Memory used only during a read is handed back** to Windows after each read (`SetProcessWorkingSetSize`). This is why the steady working set is low. During a read it briefly rises again (peak 17.8 MB), mostly from shared system DLLs.

## Notes

- Working set includes shared system DLLs (GDI, WinRT, Bluetooth, and DLLs that tools such as Windhawk inject into every process). Private memory is what the program itself allocates.
- The C++ app does more: about 100 device drivers, battery history, an updater, brand colours and more options. Part of the difference is less code doing less work, not only the language.
- The C++ app restarted itself about 40 s after launch, so its steady state was measured on the restarted process. Its first-run samples are in [`cpp.csv`](cpp.csv). The first Rust run (before the optimisation) is in [`rust.csv`](rust.csv).

Reproduce:

```powershell
.\bench\measure.ps1 -Exe "$env:LOCALAPPDATA\Programs\BatteryHub\Taskbar\batteryhub-taskbar.exe" -Seconds 180 -Csv bench\optimized.csv
.\bench\measure.ps1 -Exe "C:\Program Files\BatteryHub\BatteryHub.exe" -Seconds 180 -Csv bench\cpp.csv
```
