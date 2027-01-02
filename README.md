<p align="center">
  <img src="assets/delfin.png" width="120" alt="Delfin logo">
</p>

<h1 align="center">Cosmic for Windows</h1>

<p align="center">The COSMIC desktop of Pop!_OS, rebuilt for Windows in Rust: panel, dock, tiling, workspaces, launcher, file manager, settings and task manager. The program is called Delfin.</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/Atimaniac/Cosmic?label=version&color=63d0df" alt="Latest version"></a>
  <a href="../../releases"><img src="https://img.shields.io/github/downloads/Atimaniac/Cosmic/total?label=downloads&color=63d0df" alt="Downloads of all versions"></a>
  <a href="../../stargazers"><img src="https://img.shields.io/github/stars/Atimaniac/Cosmic?style=flat&color=63d0df" alt="Stars"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-63d0df" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/made%20with-Rust%20%2B%20Slint-63d0df" alt="Made with Rust and Slint">
</p>

<p align="center">
  <a href="../../releases/latest/download/delfin-setup.exe"><b>Download for Windows</b></a>
  · <a href="../../releases">All versions</a>
  · <a href="#install">How to install</a>
</p>

![The desktop: panel, dock, a window with COSMIC's header bar, and the workspaces](assets/screenshot.png)

Delfin is a full desktop shell that replaces `explorer.exe` **and** a file manager. It looks and works like the COSMIC
desktop, in light or dark, in English and Polish. Use the whole desktop, or only the file manager.
It is not made or endorsed by System76.

Until version 0.10.8 it looked like KDE Plasma; that version can still be downloaded, and its source is the tag `v0.10.8`.

Every window is made with [Slint](https://slint.dev), drawn by the processor: no graphics memory is
taken. (The desktop itself, the wallpaper with its icons, is a plain Windows window.)

Next to Explorer the panel runs in a test mode: both show the icons of the notification area, and Explorer keeps
the work area, its virtual desktops and the Windows key. Without Explorer the panel takes them over.

## Desktop shell (no Windows Explorer)

`delfin.exe --shell` runs:

- what is under [The desktop](#the-desktop) below: the panel, the dock, the launcher, tiling and workspaces
- **Delfin settings** (Settings › *Delfin*): English or Polish, updates from the latest GitHub
  release (checked against the SHA-256 in its notes, installed in place, then a restart), and the
  shell options *Minimize to tray* and *Back to Explorer*.
- **Desktop**: your Windows wallpaper, Desktop folder icons (double-click to open). Right-click an icon for
  Open With…, Run as administrator, Cut / Copy, Paste Into Folder, Copy Location, archives, Create Shortcut,
  Rename (F2), Trash and Properties; right-click the wallpaper for a new folder or text document and Paste.
  Ctrl+C / Ctrl+X / Ctrl+V work there too.
- **System tray** (notification area) (beside Explorer too: what programs say is passed on to it, so both show the same icons) that works like Explorer's: programs such as Steam,
  Discord or OneDrive show their icons, can hide to the tray when minimized, and get left / right /
  double / middle clicks and their context menus. Tooltips, balloon notifications; the icons sit behind a **^**
  (a right click on it chooses the ones that stay on the panel). Already-running programs re-add their icons when the shell starts.
- **Minimize to tray** (optional, Delfin settings → *Minimize to tray*): any minimized window is hidden
  into the tray (blue underline); click it to bring it back.
- **Startup apps** from the registry *Run* keys and Startup folders (disabled entries in Task
  Manager are respected).
- **Task Manager** (`delfin.exe --taskmgr`, Ctrl+Shift+Esc): processes grouped into apps and background
  processes with CPU, memory, disk and GPU use (end task, efficiency mode, priority, open location),
  performance graphs (CPU per core and speed, memory, disks, network, GPU with NVIDIA temperature),
  start-up apps (enable / disable), details and services (start / stop). With *Replace Windows Task
  Manager* (installer, Delfin settings or `delfin.exe --replace-taskmgr on|off`, needs administrator
  rights once) every start of taskmgr.exe, also from Ctrl+Alt+Del, opens it; this uses the same
  "Image File Execution Options" entry as Process Explorer's "Replace Task Manager".
- **Device Manager** (`delfin.exe --devmgr`, launcher → *Device Manager*, also `devmgmt.msc`): devices by type with
  their status, driver and IDs; enable, disable, uninstall, scan for hardware changes, show hidden devices.
  Opens instantly (no MMC console).
- **Pinned apps**: right-click an app in the launcher, an icon on the dock, a desktop icon or a program in the
  file manager → *Add to the dock*. Windows of a pinned app group under its icon (click to switch, middle
  click for a new window, right-click for a menu).
- **Properties** (`delfin.exe --props <file>`, right-click → *Properties*, Alt+Enter in the file manager):
  General, Shortcut (edit target, arguments, start in…), Compatibility (compatibility mode, run as
  administrator, high DPI…) and Details (version information, 32/64-bit).
- **Settings** (`delfin.exe --settings [page]`, launcher → *Settings*, every `ms-settings:` link): Delfin's
  take on Windows 11 Settings, which can't start without Explorer. System (display, sound, power plans and
  sleep, storage and cleanup, about / rename PC), Bluetooth & devices, mouse, network & Wi-Fi,
  personalization (wallpaper, dark mode), installed apps (uninstall), startup apps, accounts, time zone and
  language, Windows Update (check, install, history) and Delfin's own options. Search with Ctrl+F.
  What used to open old Control Panel windows is in Delfin too: keyboard layouts and key repeat, mouse
  pointers, trails and double-click speed, power and sleep buttons and the lid, setting the clock by hand,
  date and number formats, IP address and DNS of an adapter (DHCP or your own), proxy, Windows Firewall,
  printers (default printer, waiting documents), saved passwords (never shown, only removed) and environment
  variables. What needs administrator rights asks Windows first.
- **Picture viewer** (`delfin.exe --view <picture>`): fit or actual size, zoom at the pointer, drag, turn,
  full screen, moving GIF and WebP, photos from phones the right way up, HEIC/AVIF/RAW through Windows'
  codecs, the next and previous picture of the folder, delete to the Recycle Bin, set as wallpaper.
- **Animations** that don't slow anything down: pop-ups, notices, the launcher and the library fade and slide, another theme or wallpaper
  fades in everywhere at once. Windows moves a picture of them; nothing is drawn again. They follow Windows' own *Animation effects*, can be turned off
  (Settings › Personalization) and turn themselves off where they would stutter.
- **Terminal** (`delfin.exe --term [-d folder] [command]`), as COSMIC's: tabs, windows divided to the right and
  downwards, the colours of the theme, 256 and true colours, search, links with Ctrl+click, 10,000 lines of history.
  It runs PowerShell, the Command Prompt, WSL or Git Bash. Shortcuts: Ctrl+Shift+T tab, +D and +R split, +arrows go to
  another part, +W close, +C and +V, +F find; Ctrl++ and Ctrl+- the size of the text. Settings › Delfin can go back
  to Windows Terminal.
  Profiles (a program with its own folder and colours), colour schemes (eight, or `.ron` files of COSMIC's
  terminal) and every shortcut: Settings › Delfin › Terminal
- **On-screen keyboard** (`--osk`, Win+Ctrl+O, or its button on the panel): the letters of the layout in use,
  also with Shift and AltGr; it types into the window in front
- **First steps** (`--welcome`): language, colours, bars and habits; comes up once on a new PC
- **Accessibility, notifications, default apps**: their own pages in the settings. Shaken, the pointer grows
  for a moment; over a full-screen window it hides when it rests
- **Undo** in the file manager and on the desktop (Ctrl+Z): moving, copying, renaming, new things, the Recycle Bin.
  Also *Copy to…*, *Move to…*, checksums, and opening with one click
- **Task manager**: an overview with every graph and what uses the most
- **Text editor** (`delfin.exe --edit [file]`): find and replace (`:120` goes to line 120), undo, wrapping,
  keeps the file's encoding (UTF-8, with or without BOM, UTF-16, ANSI) and line ends, asks before closing
  with unsaved changes. Very large files are shown to read only.
- **Calculator** (`delfin.exe --calc`): whole expressions such as `200+10%` or `sqrt(2)*3`, with a history.
- **Archives as folders**: double-click a .zip, .7z, .rar, .tar… and browse it in the file manager; files
  opened from it open a copy, *Extract the selected* / *Extract everything* take files out.
  Pictures, texts and archives open in Delfin (Settings › Delfin › *Open pictures, texts and archives in
  Delfin*); Windows asks once whether Delfin should be the default for them.
- **What Explorer used to do**: app notifications (pop-ups and the list behind the bell, Do not disturb, `Win+N`),
  snapping by dragging to an edge or corner with a preview, `Win+I` Settings, the keyboard language indicator and safely
  removing USB drives. Sound devices are switched in Settings and in the pop-up of the speaker.
- **Folder icons**: Delfin's, softly coloured, in the accent colour, or Windows' own (Settings › Personalization › *Customize theme*).
- **Frosted glass** (Settings › Personalization › Colors): the blurred wallpaper shows through every Delfin window,
  in light and dark mode, with adjustable opacity. Delfin draws it itself, so it works with Windows' transparency
  effects off.
- **Recycle Bin** (`delfin.exe --recyclebin`, launcher → *Recycle Bin*, `shell:RecycleBinFolder`): what was
  deleted, from where and when; restore it, delete it for good or empty the bin.
- **Archives** (right-click in the file manager or on the desktop): *Extract Here*, *Extract to "name\"*,
  *Open in 7-Zip* and *Add to "name.zip"* / *"name.7z"*. Uses 7-Zip when it is installed (its progress
  window, password and overwrite questions), otherwise the `tar` that comes with Windows.
- **Shortcuts** besides COSMIC's (below): `Win+E` file manager, `Win+D` show desktop, `Win+I` Settings, `Win+V` clipboard
  history (texts and pictures, in memory only, when Windows' setting for it is on), `Win+;` emoji, `Win+P` which screens
  show the picture, `Win+PrtScn` a picture of everything, `Win+Home` minimize the others, `Win+Space` keyboard language,
  `Win+Ctrl+O` on-screen keyboard, `Ctrl+Shift+Esc` task manager.
- Folders opened anywhere in Windows open in Delfin.
- **Store apps without Explorer** (Windows 11): Windows' own Settings, the Store, Xbox, Calculator… need a part of
  Explorer. Windows 11 has it as a program of its own, `ShellAppRuntime.exe`; Delfin starts it. The Start menu, the search
  and the notifications of Windows that come along stay hidden. Windows 10 doesn't have that program. Settings ›
  Delfin › *Store apps without Explorer* switches it off.
- **Software** (Settings › Apps › *Software*): find, install, update and remove programs in one place, as with a package
  manager; a notification says once a day what can be updated. Windows' `winget` does the work.
- Store apps that start at sign-in are started too, and can be switched off (Settings › Apps › *Startup*, Task Manager).
- **A guard**: when the shell crashes or hangs it is started again within a second; after four times in two minutes
  Explorer takes over until the next sign-in.

### The desktop

- a **panel along the top** (workspaces, applications, clock, notification area, accessibility, tiling, sound, network,
  notifications, power; right-click it to choose what is on it, and drag things where you want them: numbered workspaces and a
  launcher button can be added) and a **dock** with a dot under running programs
- **applets on the dock** too, before the programs or after them: clock, sound, network, workspaces, notification area and all the
  others; drag them to change their order, right-click to add or remove them (also Settings › Personalization › *Applets*).
  The dock's own three buttons are applets like the rest: they can move or go
- one icon a program: a click shows the list when it has several windows, a middle click starts another one,
  minimised windows wait at the end of the dock with a picture of them, and icons are dragged to pin and sort them
- **adding to the dock:** drag an app out of the library, a file, folder or program from any window, a link out of a browser, or use the dock's own
  menu; drag an icon off the dock to remove it. A file dropped on a program's icon opens in that program
- **moving dock icons:** they grow under the pointer (can be turned off), make room while something is dragged, hop while
  a program starts or calls for you, and slide to their places; the mouse wheel goes through a program's windows
- with a maximised window the dock becomes a bar over the whole width; both can sit on other edges, in five
  sizes, and hide always or when a window is over them (Settings › Personalization)
- while a pop-up of the panel is open, resting on another button for half a second opens that one
- the **launcher** (`Win`, `Win+/`): open windows, then apps as you type; `Ctrl+1…0` starts one of them. Sums
  (`12*12`, `=sqrt(2)`; Enter copies), the web (`g`, `ddg`, `yt`, `w`, `gh` and words), the terminal (`t: command`)
- **`Alt+Tab` and `Win+Tab`**: the windows of all workspaces as a list like the launcher's
- **files of the whole PC** in the launcher (switch in Settings › Personalization or Storage): a Windows service
  keeps the names from the NTFS drives in memory and follows their changes. It is installed with administrator
  rights into Program Files, answers only people at this PC, and only with files they may see themselves.
  Words in any order, `*.pdf`, Polish letters with or without their marks
- the **app library** (`Win+A`): apps in a grid, folders along the bottom: make, rename, delete and sort your own,
  drag apps into them
- **tiling** (`Win+Y` or the button on the panel), for each workspace by itself: a new window takes half of the one in front, 8 pixels apart,
  moving for 200 ms. Drag a window onto another to put it beside it, or onto its middle to stack them; drag an
  edge to share the room differently
- **stacks** (`Win+S`): windows that share one place, with tabs above them. New windows open in the stack in front;
  drag tabs to sort them or out of the stack, `Win+←/→` goes through them. Works without tiling too
- **workspaces** that come and go as they are needed: there is always an empty one at the end. They slide past when
  you switch. `Win+W` shows all of them (pin one there to keep it when it is empty), the windows of the current one with live pictures; drag a window onto a
  workspace to move it, scroll to switch. (Beside Explorer there is only one: Windows keeps
  its own virtual desktops to itself.)
- the **pop-ups of the panel** with the contents of COSMIC's: sound, network with the VPN connections of
  Windows, Bluetooth (new devices are paired there, headphones and speakers connect), power mode and brightness,
  notifications by program, tiling, calendar, session (restart and shut down ask first)
- **windows of other programs**: COSMIC's header bar over the title bar Windows draws, rounder corners, windows that fly into
  the dock and back, and, if you want, frosted windows (all four in Settings › Personalization). Programs that draw their own
  title bar (browsers, Store apps) keep it
- **screenshots** (`PrtScn`, `Win+Shift+S`): the screen stands still; take a part (pull its edges and corners, or move
  it), a window, or a whole monitor, to the clipboard, Pictures or Documents (files are copied as well)
  `Ctrl+C` copies it, `Ctrl+S` saves it to Pictures; the part is remembered. Typing over the workspaces opens the launcher.
- **downloads**: a button with a progress bar appears on the panel while a browser (Chrome, Edge, Firefox and their
  relatives) is loading something; its pop-up shows each file with size, speed and time left, and a notification
  says when it is there. Browsers are only read, never changed
- **progress on the dock**: what a program shows on its taskbar button (copying, loading, an error, a badge with
  a count) is shown on its icon here, and Delfin's own copying does the same
- **USB drives and phones**: a button with the room left on each drive, which opens or ejects it; phones with their
  battery and room, their files, and *Copy new photos*, which brings only what isn't in Pictures yet
- new **notifications** below the clock, up to three at once, and COSMIC's indicator for the volume and the keyboard
  layout
- the **menu of a window** (`Alt+Space`, or `Win` and a right click): stack, float, full screen, a screenshot of it,
  move and resize by its edges, other workspaces, or keep it on all of them
- a **magnifier** (`Win+=`, `Win+-`, or `Win` and the wheel), inverted colours and shades of grey for the whole screen
- a line in the accent colour around the window in front (can be switched off in the pop-up of the tiling button)
- **night light**: warmer colours in the evening, done by the graphics card (Settings › Display, or the accessibility
  button on the panel)
- **title bars in COSMIC's colours** for every program whose title bar Windows draws (Windows 11)
- programs that are **never tiled** (menu of a window; the list is in Settings › Personalization)
- **themes** (Settings › Personalization): wallpaper, colours, corners, font and icons in one click. Eight come along, their
  wallpapers drawn by Delfin in the size of your screen; your own look can be saved as one, with its wallpaper, in a file that
  works on another PC. **Themes of COSMIC on Linux** (`.ron`, as on cosmic-themes.org) can be opened too
- **customize theme**: any accent colour, background of windows and of cards, a tint for the text (kept readable), the font of
  everything Delfin draws and that of the text editor
- **wallpapers**: another one for each monitor, and a slideshow from a folder (every 5 minutes to every day, in order or mixed)
- the volume of **each program by itself**, in the pop-up of the speaker
- COSMIC's nine accent colours, round, slightly round or square corners, the gaps around tiled windows, how thick the
  line is, focus that follows the pointer and a pointer that follows the focus (Settings › Personalization)
- COSMIC's colours in every Delfin window, light and dark

| | |
|---|---|
| `Win+arrows`, `Win+H/J/K` | Go to the window on that side |
| `Win+Shift+arrows`, `Win+Shift+H/J/K/L` | Move the window |
| `Win+1…9`, `Win+0`, with `Shift` | Go to a workspace (0: the last one), take the window along |
| `Ctrl+Win+arrows`, with `Shift` | The previous or next workspace, take the window along |
| `Win+Alt+arrows`, with `Shift` | Another monitor, take the window along |
| `Win+R`, `Win+Shift+R`, then arrows | Make the window larger or smaller while `Win` stays held |
| `Win+X`, then arrows | Let two tiled windows change places |
| `Win` + left or right mouse button | Move or resize the window under the pointer |
| `Win+O`, `Win+G` | Turn the split, take a window out of the tiling |
| ``Alt+` `` | The next window of the same program |
| `Win+=`, `Win+-`, `Win+.`, `Win+,` | Magnifier (emoji are on `Win+;`) |
| `Win+S` | Stack this window, or take the stack apart |
| `Win+M`, `Win+F11`, `Win+Q` | Maximize, full screen, close |
| `Win+Esc`, `Win+Shift+Esc` | Lock, log out (asks first) |
| `Win+W`, `Win+T`, `Win+B`, `Win+F` | All windows, terminal, browser, files |
| `Ctrl+Alt+Win+E` | Emergency: Explorer until the next sign-in (when Delfin is the Windows shell) |

Every one of them can have other keys, or none (Settings › Bluetooth & devices › *Keyboard shortcuts*). There are also
shortcuts for commands of your own, what the Windows key does alone (launcher, workspaces, app library, nothing) and
what Caps Lock is used for (Esc, Ctrl, Backspace, the Windows key, nothing).

**From Linux**, each can be switched on by itself:

- **Compose key** (Settings › *Keyboard shortcuts*): that key, then two or three others, make one sign: `' e` é, `l /` ł,
  `= e` €, `- - -` —, `- >` →, `o c` ©
- **Middle click pastes** (Settings › Mouse): what was selected with the mouse goes where you click with the middle
  button, without the clipboard. Only where text can be typed; never from or into password boxes

`Win+L` always locks. What comes from
COSMIC, and under which licence: [ui/cosmic/LICENSE.md](ui/cosmic/LICENSE.md).

### Try it without installing

```
taskkill /f /im explorer.exe
target\release\delfin.exe --shell
```
To get Explorer back: Settings › Delfin → *Back to Explorer*, or Ctrl+Alt+Del → Task Manager →
*Run new task* → `delfin.exe --uninstall-shell` (`explorer.exe` alone only opens a folder while `ShellAppRuntime.exe` runs).

### Install

Download **`delfin-setup.exe`** from [Releases](../../releases) and run it
(or run `delfin.exe --setup`). The installer:

- copies Delfin to `%LOCALAPPDATA%\Programs\Delfin\delfin.exe` (per user, no admin rights),
- makes Delfin the Windows shell **and** the file manager: panel, launcher, desktop and tray at
  sign-in, and folders opened anywhere in Windows open in Delfin (both can be switched off),
- adds a Start menu shortcut (and a desktop one if you want), and an entry in Settings › Apps
  that uninstalls it again (`delfin.exe --uninstall`),
- at the end, switches from Explorer to Delfin right away, or at your next sign-in.

Running the installer again over an existing installation updates it, even while Delfin runs.
Without the installer: Delfin menu (☰) → *System* → **Use Delfin as Windows shell…**, or
`delfin.exe --install-shell`, then sign out and back in.

**Go back:** Settings › Delfin → *Back to Explorer* (click twice), or `delfin.exe --uninstall-shell`.
Emergency (black screen): Ctrl+Alt+Del → Task Manager → *Run new task* → `explorer.exe`,
then run `%LOCALAPPDATA%\Programs\Delfin\delfin.exe --uninstall-shell`.

## File manager

### What it can do

- Toolbar with Back / Forward / Up / Home, a clickable **breadcrumb** location bar (click the empty area or Ctrl+L to type a path)
- **Places** panel (Home, Desktop, Documents, Downloads, Music, Pictures, Videos, your own places) and **Devices** with capacity bars
- **Icons / Compact / Details** views; zoom slider + Ctrl+mouse wheel
- **Tabs** (Ctrl+T, middle-click a folder) and **split view** (F3)
- **Information panel** (F11)
- Filter-as-you-type (Ctrl+F)
- Copy / Cut / Paste (runs in the background), Rename (F2), Move to Trash (Del), Delete permanently (Shift+Del), New Folder (Ctrl+Shift+N)
- **Windows file clipboard**: files copied or cut in Delfin can be pasted in Explorer, on the desktop, in another Delfin window or in any program that takes files, and the other way round
- **Right-click menu** of a file: Open With…, Run as administrator, Edit in Notepad, Set as Wallpaper, Paste Into Folder, Duplicate (Ctrl+D), Copy Location / Copy Name, Create Shortcut (here or on the desktop), archives, Pin to taskbar, Properties. Of the folder itself: Create New (folder, text document), Paste, View Mode, Sort By, Open in New Window, Properties
- **Type to find**: typing letters jumps to the file whose name starts with them; the same letter again goes to the next one
- Folders are read in the background: a slow one (network drive, sleeping disk) shows *Loading…* instead of freezing the window
- Open Terminal Here (F4)
- Recent: the files opened last, also those of other programs; each of them or all can be taken off the list
- The information panel shows pictures and the beginning of texts
- Hidden files toggle (Ctrl+H), sort by name/size/date/type, folders first
- Mouse back/forward buttons work
- Settings are saved in `%APPDATA%\delfin\config.ini`

### Keyboard shortcuts of the file manager

| Key | Action |
|---|---|
| Alt+Left / Alt+Right / Alt+Up / Backspace | Back / Forward / Up |
| Alt+Home | Home |
| Enter | Open |
| F2 | Rename |
| F3 | Split view |
| F4 | Terminal |
| F5 | Refresh |
| F9 / F11 | Places panel / Information panel |
| Ctrl+1 / 2 / 3 | Icons / Compact / Details |
| Ctrl+T / Ctrl+W / Ctrl+PgUp/PgDn | New tab / Close tab / Switch tab |
| Ctrl+L / Ctrl+F | Edit location / Filter |
| Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Select all, copy, cut, paste |
| Ctrl+Z | Undo |
| Ctrl+D | Duplicate |
| Letters | Jump to the file that starts with them |
| Del / Shift+Del | Trash / Delete permanently |

## Build & run

1. Install Rust: https://rustup.rs (choose the MSVC toolchain on Windows)
2. In this folder:

```
cargo run --release
```

The finished program is `target\release\delfin.exe`. You can pin it to the taskbar.
You can also start it in a folder: `delfin.exe D:\Projects`

## Project layout

- `ui/`: the windows (Slint); `ui/theme.slint` has the colours
- `src/slint_shell/`: the panel, dock, launcher, library, workspaces, pop-ups, notifications, Alt+Tab
- `src/shell/`: what the shell does with Windows: the notification area, shortcuts, snapping, the desktop
- `src/files/`, `src/settings/`, `src/taskmgr/`, `src/devmgr/`, `src/props/`: the programs
- `src/view.rs`, `src/edit.rs`, `src/calc.rs`: picture viewer, text editor, calculator; `src/inside.rs`: archives as folders; `src/viewers.rs`: Delfin as the program for pictures, texts and archives
- `src/glass.rs`, `src/frost.rs`: light or dark, frosted glass
- `src/fsops.rs`: listing, sorting, copy/move/delete
- `src/fast.rs`: copying many files at once and packing zips on all cores (the idea is from [WinRust](https://github.com/HuhDept/WinRust))
- `src/shellops.rs`: file clipboard, Open With, Run as administrator, shortcuts, wallpaper
- `src/renamebox.rs`: the small rename window the desktop uses
- `src/term/`: the terminal: `vt.rs` what is on the screen, `pty.rs` the pseudo console, `draw.rs` drawing, `select.rs` choosing, finding and links, `split.rs` divided windows
- `src/platform.rs`: Windows drives, free space, terminal
- `src/config.rs`: settings file
