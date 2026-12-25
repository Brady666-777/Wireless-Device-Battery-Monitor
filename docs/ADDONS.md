# Writing a BatteryHub add-on

An add-on is a folder with a small program in it. BatteryHub starts the program, the program says
what to show, BatteryHub draws it. Everything else is the add-on's own: its code, its settings, its
data. BatteryHub only gives it a place in the dashboard and on the taskbar, and ways to be shown.

> An add-on is a program that runs on your PC with your rights. Only switch on add-ons you trust.
> BatteryHub does not review them. Each runs as a program of its own, apart from BatteryHub.

## A first add-on in two minutes

1. Make a folder called `clock` and put `addon.json` in it:

   ```json
   {
     "name": "Clock",
     "description": "The time, on the taskbar",
     "icon": "E823",
     "kind": "text",
     "run": ["python", "clock.py"],
     "files": ["clock.py"],
     "offers": {
       "settings": true,
       "shortcuts": false,
       "scroll": false,
       "show": true,
       "position": true,
       "lock": true,
       "hover": false,
       "click": false,
       "network": false
     },
     "settings": [
       {"kind": "toggle", "key": "Seconds", "name": "Show the seconds", "default": 1}
     ],
     "widgets": [
       {"name": "Clock", "glyph": "E823"}
     ]
   }
   ```

2. Put `clock.py` next to it (it needs Python on the PC; an `.exe` of your own needs nothing):

   ```python
   import json, os, sys, threading, time

   settings = {"Seconds": "1"}
   if os.path.exists("settings.ini"):
       settings |= dict(line.rstrip("\n").split("=", 1) for line in open("settings.ini", encoding="utf-8") if "=" in line)

   def listen():
       for line in sys.stdin:
           word, _, rest = line.strip().partition(" ")
           if word == "set":                       # the user changed something in BatteryHub
               key, _, value = rest.partition(" ")
               settings[key] = value
               if not value:
                   del settings[key]
               with open("settings.ini", "w", encoding="utf-8") as f:
                   f.writelines(f"{k}={v}\n" for k, v in settings.items())
       os._exit(0)                                 # BatteryHub is gone

   threading.Thread(target=listen, daemon=True).start()
   while True:
       text = time.strftime("%H:%M:%S" if settings.get("Seconds", "1") != "0" else "%H:%M")
       print(json.dumps({"label": "time", "text": text}), flush=True)
       time.sleep(1)
   ```

3. In BatteryHub open **Add-ons**, **Unofficial**, **From a file...**, pick `addon.json` and accept the
   warning. The add-on has a tab of its own now.

## What an add-on says about itself

BatteryHub knows nothing about your add-on. Its name, its description and its icon are the ones in its
`addon.json`, wherever they are shown: on the list of add-ons, on its page, on its tab and in the menu.
They are there as soon as the user has pasted the link or picked the file, before anything is
installed.

- `name`: the user's language comes from the add-on's `lang` folder once it is installed.
- `icon` and every `glyph`: the hex code of a character of Segoe Fluent Icons between `E000` and
  `F8FF`. Microsoft lists them all:
  <https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font>. Without one the
  add-on gets a puzzle piece.
- The name makes the id (`My Clock` is `my-clock`), which is the folder it is installed in. Two add-ons
  of one name are one add-on; the names of the official ones are taken.

## Two more examples, whole

### A device: a break timer

It stands among the devices with a ring, a hover card and a click. `addon.json`:

```json
{
  "name": "Break timer",
  "description": "Counts down to your next break: a click starts it again",
  "icon": "E916",
  "kind": "text",
  "run": ["python", "timer.py"],
  "files": ["timer.py"],
  "offers": {"settings": true, "shortcuts": true, "scroll": false, "show": true, "position": true,
             "lock": true, "hover": true, "click": true, "network": false},
  "settings": [
    {"kind": "cycle", "key": "Minutes", "glyph": "E916", "name": "Time to the break",
     "values": [15, 30, 60], "suffix": " min", "default": 30}
  ],
  "actions": [{"command": "again", "name": "Start again"}],
  "widgets": [{"name": "Break timer", "glyph": "E916", "device": true}]
}
```

`timer.py`:

```python
import json, os, sys, threading, time

settings = {}
if os.path.exists("settings.ini"):
    settings = dict(line.rstrip("\n").split("=", 1) for line in open("settings.ini", encoding="utf-8") if "=" in line)
start = time.time()
wake = threading.Event()

def listen():
    global start
    for line in sys.stdin:
        word, _, rest = line.strip().partition(" ")
        if word == "again":                     # a click, or the user's shortcut
            start = time.time()
        elif word == "set":
            key, _, value = rest.partition(" ")
            settings[key] = value
            if not value:
                del settings[key]
            with open("settings.ini", "w", encoding="utf-8") as f:
                f.writelines(f"{k}={v}\n" for k, v in settings.items())
        wake.set()
    os._exit(0)

threading.Thread(target=listen, daemon=True).start()
said = ""
while True:
    whole = int(settings.get("Minutes", "30")) * 60
    left = max(0, whole - (time.time() - start))
    line = json.dumps({"device": True, "name": "Break timer", "icon": "E916", "alt_icon": "E7BA", "alt": left == 0,
                       "fill": round(100 * left / whole), "click": "again", "label": "Click to start again",
                       "hover": f"{int(left + 59) // 60} min left" if left else "Time for a break"})
    if line != said:                            # only what changed
        print(line, flush=True)
        said = line
    wake.wait(5)
    wake.clear()
```

### A widget it draws itself: the seconds as a bar

`addon.json`:

```json
{
  "name": "Seconds",
  "description": "The minute as a bar that fills up",
  "icon": "E91F",
  "kind": "draw",
  "run": ["python", "seconds.py"],
  "files": ["seconds.py"],
  "offers": {"settings": false, "shortcuts": false, "scroll": false, "show": true, "position": true,
             "lock": true, "hover": false, "click": true, "network": false},
  "widgets": [{"key": "bar", "name": "Seconds", "glyph": "E91F"}]
}
```

`seconds.py`: a click on the bar changes its colour.

```python
import json, mmap, sys, time

COLOURS = [(255, 160, 60), (90, 200, 120), (80, 90, 240)]   # blue, green, red
colour = 0
memory = {}

def say(what):
    print(json.dumps(what), flush=True)

say({"widgets": [{"key": "bar", "name": "Seconds"}]})
for line in sys.stdin:                          # ends when BatteryHub is gone
    word, _, rest = line.rstrip("\n").partition(" ")
    if word == "press":
        colour = (colour + 1) % len(COLOURS)
        say({"redraw": True})
    elif word == "draw":
        key, view, h, scale, light, room, name, colours, called = rest.split(" ", 8)
        if view not in ("0", "1"):              # no hover card and no icon of its own
            say({"drawn": key})
            continue
        scale = float(scale)
        # On the taskbar it is as high as it is told; its card is as high as it likes.
        w, h = round(80 * scale), int(h) or round(40 * scale)
        thick, top = round(8 * scale), (h - round(8 * scale)) // 2
        full = w * (time.localtime().tm_sec + 1) // 60
        # Blue, green, red, alpha; the colours multiplied by alpha: the empty part is a quarter there.
        on = bytes((*COLOURS[colour], 255))
        off = bytes(c // 4 for c in on)
        row, clear = on * full + off * (w - full), bytes(4 * w)
        if name not in memory:
            memory[name] = mmap.mmap(-1, 4 << 20, tagname=name)
        memory[name][:4 * w * h] = clear * top + row * thick + clear * (h - top - thick)
        say({"drawn": key, "w": w, "h": h, "next": 1000, "look": colour, "areas": [[0, 0, w, h]], "backed": False})
```

## Trying it out

- The page of the add-on has its log. An error of your program is there with its trace.
- What runs is the copy in `%LOCALAPPDATA%\BatteryHub\Addons\<id>`, not your own folder. After a change
  pick **From a file...** again: the new files are copied, and the settings are kept.
- A line on `stdout` that is not JSON is written into the log and left out. For your own messages use
  `stderr`.
- Whoever has no Python gets an add-on that does not start, or Windows offers to install Python. For
  other people a program of its own is better: `"run": ["clock.exe"], "files": ["clock.exe"]`.

## The questions every add-on answers

`offers` in the manifest answers every question below with `true` or `false`. **None may be left
out**: an add-on with a missing answer does not start, and its page and its log say which one is
missing (error A102). With a yes, BatteryHub adds what belongs to it to the add-on's page by itself.

| question | yes means | and then |
|---|---|---|
| `settings` | it has settings of its own | describe them in `settings` |
| `shortcuts` | keyboard shortcuts can trigger it | describe what they can do in `actions` |
| `scroll` | the mouse wheel over its widget does something | describe it in `wheel` |
| `show` | each widget can be switched on and off | section **Widgets** on its page |
| `position` | the widgets can be placed | section **Widget position**: side of the taskbar, distance, height, monitor |
| `lock` | the widgets can be held in place | **Lock position** in the same section |
| `hover` | a card opens when the mouse is over a widget | section **Hover card**; a widget needs a card (`device` or `card`) |
| `click` | a click on the widget does something | the click is sent to the add-on; without it nothing is |
| `network` | it uses the internet | its page says so |

`show`, `position`, `lock` and `hover` need at least one widget in `widgets`.

## When something is wrong

| code | meaning |
|---|---|
| A101 | the manifest cannot be read (missing, not JSON, no `name`, `kind` or `run`) |
| A102 | a question of `offers` is not answered |
| A103 | an answer is neither `true` nor `false` |
| A104 | a yes with nothing described for it, or something described with a no |
| A201 | the file cannot be loaded or started |
| A202 | the files are not those the user accepted |
| A203 | `run` starts something that is not the add-on's own |
| A301 | the add-on ended by itself; the exit code stands in the log |

The add-on's page shows the code. The whole story is in its log (see **The log**).

## `addon.json`

| field | required | meaning |
|---|---|---|
| `name` | yes | what it is called everywhere; its id is made from it |
| `description` | no | one line under the name |
| `kind` | yes | `text` (BatteryHub draws what it says) or `draw` (it draws its widget itself) |
| `run` | yes | the program and its arguments. It must be a file in the add-on's own folder, or an interpreter (`python`, `python3`, `pythonw`, `py`, `node`) whose first argument is a file in that folder. Anything else is refused |
| `offers` | yes | the answers, see above |
| `settings` | with `settings` | a list, see below |
| `actions` | with `shortcuts` | `[{"command": "next", "name": "Next"}]`: the command is the line your program gets |
| `wheel` | with `scroll` | `{"command": "volume", "key": "Wheel", "default": 1}`: a turn sends `volume 4` or `volume -4` while the key is held that the setting `Wheel` names (0 off, 1 Ctrl, 2 Shift, 3 Alt). With `"click": "mute", "click_key": "Mute"` a press of the wheel sends `mute` where the setting `Mute` is not 0 |
| `widgets` | no | one: `[{"name": "Clock", "glyph": "E823"}]`. With `"device": true` it stands among the devices and has a hover card. With `"setting": "ShowClock"` the widget has a switch in **My taskbar** that the add-on keeps under that key (off until the user switches it on): do no work for a widget that is off. With `"card": "load"` (any name; only `"kind": "draw"`) the widget shows a **reading** and has a hover card, see **Readings** |
| `asks` | no | what the user is asked once, when the add-on is switched on: `[{"key": "Covers", "name": "Sharper covers", "about": "What it does, and what it sends where."}]`. The answer comes as `set Covers 1` or `set Covers 0`. Give the same key to a `toggle` in `settings`, off by default, so it can be changed later |
| `note` | no | a line under the settings on its page |
| `icon` | no | its icon on the list, on its page and in the menu: a character of Segoe Fluent Icons as hex, `"E787"` |
| `files` | for a link | the files BatteryHub copies or downloads with the add-on, as paths next to `addon.json`: `["clock.py"]`. No spaces, no `..` |

A setting is `{"kind", "key", "name", "default"}`, with `"glyph": "E768"` for its icon on the page. `kind` is `toggle` (0 or 1), `cycle` (one of
`"values": [15, 30, 60]`, chosen from a list, shown with `"suffix"`; `"names": ["Never"]` are words for the
first of the values), `wheel` (the key held for the wheel) or
`choose` (one of the lines of `choices.txt` in the add-on's folder: `id<TAB>name`, or
`id<TAB>name<TAB>icons/one.png` with a picture from that folder; `"auto"` is what no choice is
called). The value is sent with `set`, see **The add-on's own file**.

The folder's name is the add-on's id. The program starts with that folder as its working directory,
without a console window.

## The protocol

One JSON object per line, UTF-8, on **stdout**. Every line replaces the one before. Flush after each
line. Lines over 64 KB are ignored. Printing more than a few times a second gains nothing.

### `kind: "text"`

```json
{"label": "ping", "text": "23 ms"}
```

- `text`: the value, big. Up to 24 characters. Empty hides the add-on until the next line.
- `label`: small, above the value. Optional, up to 24 characters.

- `icon`: a character of Segoe Fluent Icons as hex (`"E720"` is a microphone), drawn above the text. Optional.
- `color`: the icon's colour as hex RGB (`"E5484D"`). Optional.

A click on the add-on in the taskbar sends the line `click` to its **stdin**.

#### A device of its own

A text add-on that says `"device": true` is one of the devices on BatteryHub's widget instead, with
a hover card, a ring and a click of its own. BatteryHub draws all of it; the add-on only says:

```json
{"device": true, "name": "Microphone", "kind": "microphone", "icon": "E720", "alt_icon": "F781",
 "alt": false, "fill": 80, "hover": "Microphone on \u00b7 80%", "click": "click", "wheel": "volume",
 "label": "Click to mute or unmute"}
```

- `name`, `kind` (`"Mouse"`, `"Headset"`, `"Keyboard"`, `"Phone"`, `"Microphone"`, `"Earbuds"`; anything else is a speaker), `icon`, `label` (the card's hint), `hover` (the card's line).
- `alt`: the second state. The widget fades over to `alt_icon`, in red.
- `color`: the icon in this colour (`RRGGBB`), for example grey while there is nothing to show.
- `fill`: 0 to 100, the ring around the icon and the percentage beside it.
- `click`: the line a click sends to the add-on. `wheel`: a turn of the wheel (with the key the user
  chose) sends `<wheel> 4` or `<wheel> -4`.

All other text add-ons that are on share one widget, side by side. It can be moved along the taskbar and
pulled off it like the built-in ones.

### Readings

What an add-on measures (a load, a temperature, a speed) can be shown in the style of BatteryHub's
own widgets: a ring or a block of text, with the user's text size, spacing and colours.

```json
{"readings": [{"widget": "load", "percent": 12},
              {"widget": "heat", "text": "55 \u00b0C", "label": "CPU", "fill": 55, "hot": false, "beside": true},
              {"widget": "speed", "text": "\u2191 1.2M/s\n\u2193 8.4M/s", "room": ["888M/s"]}]}
```

A program can say readings too: `"kind": "draw"`, and in the manifest a `"card"` on each widget that is a
reading. The widgets without one are drawn by the program, as below.

- `widget`: which of the widgets of the manifest. `name`: what it is called now, if not as there.
- `percent`: 0 to 100, drawn as a level. Or `text`: up to two lines; a line may start with an arrow.
- `label`: beside the ring. `fill`: how far the ring goes round. `beside`: the text stands beside
  the ring, not only in the hover card. `hot`: in red.
- `room`: the widest texts there can be, so that the widget does not change its width all the time.

A reading that is left out of a line is gone. Say a line only when something changed. The icon and
the hover card of a reading are drawn by the add-on (below, views 2 to 4).

### Drawing

An add-on whose widget has `"draw": true` in the manifest (a program: `"kind": "draw"`) makes the
picture of its widget itself, pixel by pixel. BatteryHub puts it on the taskbar, moves it, keeps it
in place, and shows it off the taskbar. What is in the picture is the add-on's own business.

The add-on says what there is to show:

```json
{"widgets": [{"key": "clock", "name": "Clock"}]}
```

A program may have up to 8 widgets (`"widgets"` in the manifest, each with its own `key`); BatteryHub then asks for the picture of each by that key. A widget that is left out is hidden. `name` is what it is called now (optional). BatteryHub then asks
for pictures with a line on **stdin**:

```
draw <key> <view> <h> <scale> <light> <room> <memory> <colours> <name>
```

| part | meaning |
|---|---|
| `view` | 0 a row on the taskbar, 1 a card off the taskbar, 2 the hover card, 3 the icon, 4 the icon where the widget's label stands beside it (only how opaque its pixels are counts for an icon) |
| `h` | the height in pixels of a row or an icon; 0 for the cards, which are as high as they need to be |
| `scale` | pixels for one at 100 %: 1.5 on a screen at 150 % |
| `light` | 1 on a light taskbar: draw dark text |
| `room` | pixels to leave free on the left of a card with a back of its own, for the grip |
| `memory` | the name of the shared memory for the picture (4 MB) |
| `colours` | for the hover card, hex 0xBBGGRR with commas between: panel, text, dim text, stroke, accent, blue, red, the empty part of a bar. Empty otherwise |
| `name` | the rest of the line: what the user calls the widget |

Write the picture into that memory as `w` times `h` pixels of 4 bytes (blue, green, red, alpha;
premultiplied), at most 1048576 pixels, and answer:

```json
{"drawn": "clock", "w": 160, "h": 40, "next": 1000, "look": 1, "areas": [[0, 0, 40, 40]], "backed": false}
```

- `next`: milliseconds until the widget looks different by itself; 1 for as soon as can be, 0 for
  not before the add-on says `{"redraw": true}`. Every frame costs the user's PC something: say 0
  when nothing moves.
- `look`: another number when something else is shown; BatteryHub blends the one into the other.
- `areas`: where a click is for the add-on (left, top, right, bottom). Anywhere else it moves the
  widget or opens its menu.
- `backed`: the card has a back of its own; without one it lies on BatteryHub's plate.

Without `w` and `h` there is no picture. A press in one of the `areas` comes as

```
press <key> <view> <x> <y> <w> <scale>
```

### The menu

An add-on can add rows to the menu of its widgets. A row that is chosen sends its `command`:

```json
{"menu": [{"command": "zone", "name": "Time zone...", "glyph": "E823", "on": false}]}
```

### The official add-ons

The official add-ons say and read the same lines, but are DLLs that BatteryHub downloads from
`addons/dist/<version>` in its repository and loads into its own process: see `addons/`. All of their
code, settings, texts and pictures are in them: a test keeps BatteryHub's own code free of them. They
export

- `bh_addon_manifest`: the manifest, with its `name`, `description` and `icon`. BatteryHub's own list of the three is
  only for showing those that are not installed yet;
- `bh_addon_run`: the add-on, on a thread of its own, with one function to wait for a line and one
  to say a line;
- `bh_addon_draw`: a picture, as above, without the shared memory (`addons/draw.rs`). One that says a
  device draws its icon (view 3) and the icon of its second state (view 4) with it;
- `bh_addon_words`: its translations in the language BatteryHub is switched to (`addons/words.rs`);
- `bh_addon_admin`: see below.

### Administrator rights

An official add-on that needs something only an administrator can do (a driver) starts BatteryHub
elevated with `--addon-admin <id> <command> "<its file>"`. Windows asks the user. BatteryHub checks that
the file is the official add-on, copies it to `%ProgramFiles%\BatteryHub add-ons\<id>`, where only
administrators can write, and calls `bh_addon_admin(folder, command)` of that copy. With the command
`remove` the add-on takes everything away again and BatteryHub deletes the folder; uninstalling the
add-on or BatteryHub does the same. An add-on that left something keeps `Admin=1` in its file.

Add-ons written by users never get these rights.

## The log

Every add-on, official or not, has a log of its own: `%LOCALAPPDATA%\BatteryHub\Addons\.logs\<id>.log`
(the last 24 hours, at most half a megabyte), opened from the add-on's page. BatteryHub writes into it:

- when it was started and stopped, and by whom;
- why it was refused, with the code;
- how it ended, with the exit code;
- everything your program prints to **stderr**, so an uncaught error is there with its trace;
- lines it could not read.

Your program can add a line itself:

```json
{"log":"the player did not answer (code 5)"}
```

At most 120 lines a minute are written. Do not write personal data into it: users send it along when
they ask for help.

## Translations
BatteryHub translates every text an add-on says (names, labels, settings, menu items, and what it
shows) with the English text as the key. An add-on brings its translations as `lang/<code>.txt` in
its folder, one file for each language BatteryHub has (`pl.txt`, `de.txt`, ...), in the same format as
BatteryHub's own files (`English text = translation`). They are read when the language is chosen;
a text the add-on has no translation for stays English.

You do not have to write the files from nothing: open the add-on's page in BatteryHub and click
**Translate the add-on: a file for each language**. BatteryHub makes `lang` in the add-on's folder with
a file for each of its languages (and for a language of your own, if you made one), with every text
of `addon.json` in it: the name, the description, the settings, the widgets, the menu. Translate what is
after each `=`:

```
# Polski: English text = translation
Clock = Zegar
The time, on the taskbar = Godzina na pasku zadań
Show the seconds = Pokaż sekundy
```

- A text your program says while it runs (`label`, a menu row) is not in `addon.json`: add a line for it.
- Clicked again after the add-on got new texts, it adds only the missing lines.
- To see a change, pick the language in BatteryHub again.
- To give the translations to others, keep `lang` next to your `addon.json`. Added from a file it comes
  along by itself; for a link every file has to be in `files`: `"files": ["clock.py", "lang/pl.txt"]`.

A program that draws its widget itself, or wants the language for anything else, is sent `lang <code>`
(`lang pl`) when it starts and whenever the user changes the language. It can read the same files:

```python
def words(code):
    try:
        lines = open(f"lang/{code}.txt", encoding="utf-8").read().splitlines()
    except OSError:
        return {}
    return dict(line.split(" = ", 1) for line in lines if " = " in line and not line.startswith("#"))
```

## The add-on's own file
An add-on keeps everything of its own itself: its settings, its keyboard shortcuts, and where its
widgets are. It is `settings.ini` in its folder, a line `key=value` each; BatteryHub never writes
it. When the user changes something in BatteryHub (a setting of the manifest, a shortcut, a widget
moved), the add-on is sent

```
set <key> <value>
```

It keeps the value (an empty one removes the key), writes its file, and uses it from then on.
BatteryHub reads the file only to show what the add-on keeps. A key has no spaces and no `=`:

- a setting: the `key` of the manifest, e.g. `Seconds=1`
- a shortcut: `Key.<command>`, the keys as RegisterHotKey's modifiers in the high word, the key in
  the low one
- a widget on the taskbar: `place.<where>.<value>`, numbers BatteryHub gives back as they were
- the widgets off the taskbar: `floats`

An add-on that is off cannot be changed: BatteryHub says so to the user.

## Lifetime

- Switching the add-on off, uninstalling it or quitting BatteryHub ends the program and everything it
  started.
- If the program exits by itself, BatteryHub starts it again after a few seconds.
- stdin closing means BatteryHub is gone: exit.

## How an add-on gets onto the PC, and off it

`addon.json` is only a description. BatteryHub reads the name, description and icon from it, and
**copies** (from a file) or **downloads** (from a link) the files it lists in `files` into its own
folder, `%LOCALAPPDATA%\BatteryHub\Addons\<id>`. It then starts the program from there.
Uninstalling stops the program and removes that folder (to the Recycle Bin); the entry stays on the
list so the add-on can be installed again, until the user deletes the entry.

## Why an add-on is a program and not a library

Every add-on that is not BatteryHub's runs as a program of its own and talks to BatteryHub through
a pipe (its input and output). That keeps it apart from BatteryHub: it can be stopped, it can crash
without taking BatteryHub with it, and BatteryHub never loads foreign code into itself. Only the
**official** add-ons are DLLs loaded straight into BatteryHub's process, because that uses less of
the PC. Each of them is checked against the signed checksums of its release before it is installed.

## How BatteryHub guards the user

- The user is warned, and has to accept, before an add-on is installed or switched on.
- BatteryHub keeps a fingerprint of `addon.json` and the files it lists, taken when the user accepted
  the add-on. If any of them changes afterwards (by the add-on itself, by another program, by hand),
  the add-on is **switched off** and the user is told. It runs again only when the user accepts it
  again.
- An add-on that came from a link is compared with GitHub when BatteryHub starts. If the files there
  differ, the user gets a warning (once for each new version). Nothing is updated by itself.
- A manifest cannot make BatteryHub start another program: see `run` above.
- Writing to the add-on's own folder is allowed, but only files `files` does not list (a cache, a
  log). A listed file that is changed stops the add-on.

## Making an add-on official

An add-on that is not official is never loaded into BatteryHub's process. If you would like yours
to become an official one (a DLL that comes with BatteryHub, installed from the Add-ons page), ask
for it on the BatteryHub Discord: <https://discord.gg/aVp2E7a9tb>. The code is reviewed first.

## Sharing an add-on

**With a link.** Put `addon.json` and the files it lists in `files` in a public GitHub repository.
Users open **Add-ons**, **Unofficial**, paste the link and click **Add link**. All of these work:

```
https://github.com/you/clock-addon
https://github.com/you/addons/tree/main/clock
https://github.com/you/addons/blob/main/clock/addon.json
```

BatteryHub reads the name, description and icon from `addon.json` and shows the add-on on the list.
The files are downloaded only when the user clicks **Install** and accepts the warning.

**With a file.** Users click **From a file...** on the same tab and pick your `addon.json`. It is
installed at once, with the files next to it that `files` (or `run`) names.

An uninstalled add-on stays on the list, to be installed again, until the user deletes it with the
bin button.
