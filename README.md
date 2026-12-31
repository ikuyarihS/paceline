# Paceline

Process control for Windows. Keeps the app in front fast, puts the right work on the right cores, and lets you pin games and services to always run at high priority.

## What it does

- **Your rules**: mark any app, game or service "Always prioritize" (high priority, never slowed, best cores) or "Never touch", right in the app.
- **Background calming**: busy background processes are slowed down only while they hurt what you are using.
- **When the PC chokes** (CPU full, disk stuck, memory run out): within seconds the background apps behind it are slowed, all processes of an app together, and put back when it is over. While a game runs they are slowed from the start. The app in front, games, sound and recording are never touched, nor are keyboard, mouse and typing programs, a chat app you used in the last 10 minutes, or a program that does next to nothing. What was slowed gets its speed back at the latest 5 minutes after the PC last choked, also after a restart of Paceline; while a game runs background apps stay slowed, and where an anti-cheat blocks it Paceline keeps trying until it works. The first page says how often it happened today, what Paceline did, and the measured delay before and after; while it lasts, since when and how many programs run slowed. Settings: `data\pressure.json`, a file you make yourself, for example `{"enabled": false}` (all keys: `schema/pressure.schema.json`). A mistake in that file never stops Paceline: the settings from before stay on, and the Rules page says what is wrong.
- **Core placement**: performance cores, efficiency cores or the cache-heavy CCD per rule.
- **Power plans** that follow the load.
- **Games**: while a game runs, the game gets the best cores and the background jobs you name are paused (`hold.job_roots` in `data\config.json`: command-line patterns with a path in them; none are set at first, so nothing is paused). A program counts as a game only on real evidence (fullscreen in front while drawing 3D, or in front for a minute or more while drawing 3D). The Games page lists every program treated as a game and why; mark any of them "Always a game" or "Never a game" and that choice wins.
- **Your background jobs** (off until you switch them on in the `hold` part of `data\config.json`): pause disk-heavy ones only while the disk is slow (`disk`), hold new starts and the one that keeps growing while RAM runs out (`memory`), run them at the lowest priority all the time (`low_priority`), or pause them by hand with a file (`pause_file`). Jobs that a game or a recording has paused also leave RAM, so the game has it; they get it back when they go on (on by default, `"free_memory": false` in the same part switches it off). The Overview shows what is paused, why and since when. If Paceline ends for any reason, killed included, Windows 11 lets them run again by itself; on Windows 10 the next start does after a crash.
- **Heavy jobs wait for RAM**: when RAM is short, a new heavy job of yours (a build, a test run, a browser without a window) waits at its start until there is room, 45 seconds at most. Only jobs you named in `hold.job_roots`; your own programs never wait. Switch: Your rules.
- **Localhost pages stay up**: a job that serves a page (vite, next dev, `python -m http.server`, anything that listens on a port) is not paused when the PC is busy. A game pauses it unless you mark it "Never pause this" (Overview, tile Programs: press one of your jobs).
- **Programs that keep growing**: a program or a service that takes more and more memory or handles for hours is named, with how much, since when and what you can do. Paceline never closes it.
- **Apps that stop responding**: when the app in front hangs, Paceline writes down which one, from when to when and how it ended, on the Overview and in the Decisions log. It only watches this and changes nothing.
- **See it at a glance**: the Overview has the program you use in the middle, your cores around it, the others around it: blue runs as it likes, gray is slowed, dark with a pause mark is paused. Pull a program to another ring to decide about it yourself; Undo takes it back. Choose what stands around it (Settings, "Around the orbit"): four gauges, the fullest part, the last actions, or nothing. The tile Programs shows every running program by its CPU use, in the same colours; the last 24 hours are behind the tile Last hour. Nothing of it is drawn while you cannot see it.
- **Restart Explorer**: a button on the Overview (or `paceline explorer restart`) for a slow taskbar or slow folder windows. The button asks first. Both make sure the taskbar comes back, and the Decisions log lists each restart.
- **Memory** (off until you switch it on): frees the Windows standby list when it is large and free memory runs low. Needs a one-time admin setup (a small helper service; Plugins > Memory > Set up). "Free memory now" does it by hand.
- **Auto update**: checks at start (Settings > Updates), downloads in the background, checks the release signature, and installs on "Restart to update" or at the next start, never while a game runs. "Go back to the previous version" undoes an update.
- **Learning**: tries small changes, keeps what measurably helps, undoes what does not.
- **Dashboard**: what it is doing, what it changed and why, what needs your attention.
- **Plugins**: fan control and recording helpers run beside the engine and share signals.
- Every change is journaled and can be undone.

## Install

1. Download `Paceline-<version>.zip` from the [Releases page](https://github.com/ikuyarihS/paceline/releases) and unzip it to a folder, e.g. `C:\Apps\Paceline`.
2. Run `paceline.exe install` (starts at sign-in, no admin needed). To update by hand, close Paceline and do steps 1 and 2 again in the same folder.
3. Start `PacelineApp.exe`. The tray icon turns Paceline on or off; closing the window leaves only the tray part and the engine running (about 26 MB of memory together).

Nothing else to install: versions after 0.3.0 need no .NET.

Existing rules from an ini file (UTF-8 or UTF-16): `paceline import <rules.ini>` (dry run), add `--apply` to write.

Games list from the command line: `paceline games` lists them, `paceline games always|never|auto <exe>` overrules.

Remove the memory helper: `paceline-memsvc.exe uninstall` (as administrator).

## Build

Rust (stable):

```
cargo build --release
cargo test
```

`ui/` holds the window of 0.3.0 and before (.NET); it is no longer shipped.
