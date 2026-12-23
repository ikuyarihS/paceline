# Paceline

Process control for Windows. Keeps the app in front fast, puts the right work on the right cores, and lets you pin games and services to always run at high priority.

## What it does

- **Your rules**: mark any app, game or service "Always prioritize" (high priority, never slowed, best cores) or "Never touch", right in the app.
- **Background calming**: busy background processes are slowed down only while they hurt what you are using.
- **Core placement**: performance cores, efficiency cores or the cache-heavy CCD per rule.
- **Power plans** that follow the load.
- **Games**: while a game runs, the game gets the best cores and the background jobs you name are paused (`hold.job_roots` in `data\config.json`: command-line patterns with a path in them; none are set at first, so nothing is paused). A program counts as a game only on real evidence (fullscreen in front while drawing 3D, or 3D for a minute or more). The Games page lists every program treated as a game and why; mark any of them "Always a game" or "Never a game" and that choice wins.
- **Your background jobs** (off until you switch them on in the `hold` part of `data\config.json`): pause disk-heavy ones only while the disk is slow (`disk`), hold new starts and the one that keeps growing while RAM runs out (`memory`), run them at the lowest priority all the time (`low_priority`), or pause them by hand with a file (`pause_file`). The Overview shows what is paused, why and since when. If Paceline ends for any reason, killed included, Windows 11 lets them run again by itself; on Windows 10 the next start does after a crash.
- **Memory**: frees the Windows standby list when it is large and free memory runs low, so games do not stutter. Needs a one-time admin setup (a small helper service; Plugins > Memory > Set up). "Free memory now" does it by hand.
- **Auto update**: checks at start (Settings > Updates), downloads in the background, checks the release signature, and installs on "Restart to update" or at the next start, never while a game runs. "Go back to the previous version" undoes an update.
- **Learning**: tries small changes, keeps what measurably helps, undoes what does not.
- **Dashboard**: what it is doing, what it changed and why, what needs your attention.
- **Plugins**: fan control and recording helpers run beside the engine and share signals.
- Every change is journaled and can be undone.

## Install

1. Install the .NET 11 Desktop Runtime (x64) from Microsoft: https://dotnet.microsoft.com/download/dotnet/11.0
2. Download `Paceline-<version>.zip` from the [Releases page](https://github.com/ikuyarihS/paceline/releases) and unzip it to a folder, e.g. `C:\Apps\Paceline`.
3. Run `paceline.exe install` (starts at sign-in, no admin needed). To update by hand, close Paceline and do steps 2 and 3 again in the same folder.
4. Start `PacelineApp.exe`. The tray icon turns Paceline on or off.

Existing rules from an ini file (UTF-8 or UTF-16): `paceline import <rules.ini>` (dry run), add `--apply` to write.

Games list from the command line: `paceline games` lists them, `paceline games always|never|auto <exe>` overrules.

Remove the memory helper: `paceline-memsvc.exe uninstall` (as administrator).

## Build

Rust (stable) and .NET for the desktop app:

```
cargo build --release
dotnet publish ui -c Release
cargo test
```
