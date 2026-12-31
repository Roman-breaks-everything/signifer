# Signifer: keyboard layout indicator for Windows

Click into a text field, and the current keyboard language appears next to the mouse pointer, before you type the first letter. It follows the pointer and disappears after a moment.

- A flag for English (US) and Russian, a two-letter code for any other language.
- Only where you can type: nothing on buttons, links or icons, and nothing when you select text.
- One exe, no installer, about 2 MB of memory.

**[Download signifer.exe](https://github.com/Roman-breaks-everything/signifer/releases/latest)** · Windows 10, 64-bit · free for noncommercial use · English and Russian

![Signifer: click into a text field, the layout flag appears next to the pointer](docs/signifer.gif)

Written in Rust on top of Win32, no frameworks: one small exe, about 2 MB of memory.

## Features

- **Flag at the pointer.** Click into a text field and a small flag of the current layout
  appears next to the mouse pointer: the Russian tricolour, the US flag for English (US),
  a grey tag with a two-letter code for any other language. If you switch the layout
  while the flag is visible, it updates as soon as the mouse moves.
- **Only where you can type.** No flag on buttons, links, icons, folders, menus, read-only
  text or file names in Explorer. The check uses the pointer shape, the text caret and
  accessibility (MSAA) info about the element under the click. It works in classic Windows
  apps, browsers and Electron apps (VS Code, Slack, Telegram Desktop).
- **Not when you select text.** No flag on drag-selection, double or triple click, or
  Shift+click.
- **Settings window** (left-click the tray icon): flag size, how long the flag stays on
  screen, where it appears around the pointer (8 positions) and the interface language.
  Changes take effect when you click Save; Esc closes the window without saving. Light and
  dark theme follow Windows.
- **English and Russian interface.** By default Signifer uses the Windows display language;
  pick English or Russian in the settings window to change it.
- **Tray icon** follows the taskbar theme. Right-click it for Settings and Exit.

Settings are stored in `%APPDATA%\signifer\settings.ini`.

## Install

1. Download `signifer.exe` from the
   [latest release](https://github.com/Roman-breaks-everything/signifer/releases/latest).
2. Put it into any folder, for example `%LOCALAPPDATA%\Programs\Signifer`, and run it.
   There is no installer and nothing else to install: it is a single exe. A keyboard icon
   appears in the tray.

Requirements: Windows 10 x64. Tested on Windows 10 22H2.

**Windows warning.** The exe is not code-signed, so on the first run Windows may warn you:
- "Windows protected your PC" (SmartScreen): click **More info**, then **Run anyway**.
- "The publisher could not be verified": click **Run**.

**Start with Windows.** Press `Win+R`, type `shell:startup` and put a shortcut to
`signifer.exe` into the folder that opens.

## Build

You need Rust with the `stable-x86_64-pc-windows-gnu` toolchain (via rustup).

```powershell
.\build.ps1
```

After building, `build.ps1` closes the running copy, copies `signifer.exe` to the project
root and starts it. The `target` folder is only needed for building. To start Signifer with
Windows, put a shortcut to `signifer.exe` into the Startup folder (`Win+R` → `shell:startup`).

To debug the field detection, set the `SIGNIFER_LOG` environment variable to a file path:
Signifer will write what it found for every click there.

## Known limitations

- In Chromium-based apps, a click below the last line of a multi-line text field shows no flag.

## License

[PolyForm Noncommercial 1.0.0](LICENSE.md). You may use, change and share Signifer and
forks of it for any noncommercial purpose. Selling it, or a fork of it, is not allowed.

The tray icon is `keyboard_layout_float` from
[Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons) by Microsoft,
MIT License (`assets/FLUENT-ICONS-LICENSE.txt`). The same icon is embedded in the exe
(`assets/signifer.ico`, written into the exe by `build.rs`, no resource compiler needed).
