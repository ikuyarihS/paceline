# Releases and auto update

A release is three commands, in this order: commit, `sh scripts/publish-public.sh "<message>"`, then `scripts\release.ps1 ... -Publish` (step 2). Never push a tag by hand.

1. Once: `paceline keygen <key file>` makes the release key.
   - You type a passphrase of 12+ characters twice; it is not shown, and an existing file is never overwritten.
   - The key file stays off the repo (`.gitignore` has `*.key`).
   - Its public half is written in `scripts\release.ps1`, which builds it into every copy (`PACELINE_RELEASE_PUBKEY`).
   - The script stops before the build when the key file is another key. The key file is `-Key <path>`, else `PACELINE_RELEASE_KEY`, else `paceline-release.key` in the folder above the repo.
   - `update.public_key` in the config wins over the built-in key.
2. Each release:
   - Bump `version` in Cargo.toml and commit.
   - Run `sh scripts/publish-public.sh "<message>"`: its guard checks the shipped files, then it makes the public commit and pushes it.
   - Write the notes (they show in the app as What's new).
   - Run `powershell -File scripts\release.ps1 -Version 0.2.0 [-Channel beta] -Notes notes.md -Publish`. In order, the script:
     - stops when something is not committed, or the public commit does not have exactly the shipped files of this commit;
     - runs the tests, builds the engine, CLI, plugins and the app as one `PacelineApp.exe`, and checks that no folder or name of the build PC is in the exes;
     - makes `Paceline-<version>.zip` (what a new user downloads);
     - asks for the key passphrase, signs `release.json` (an ed25519 signature over each file's SHA-256) and puts the signed tag on the public commit;
     - with `-Publish`: runs the guard again, pushes that tag alone and creates the GitHub release on ikuyarihS/paceline with `gh`; without it: prints those two commands.
   - `sh scripts/publish-public.sh --push-tag v0.2.0` refuses a tag that is not on the public commit.
3. Try before publishing: the script also writes `feed.json` (GitHub's release list format, file:// links); `$env:PACELINE_UPDATE_FEED = 'file:///<out>/feed.json'; paceline update check` takes it like a published one. `probes/s19-signed-release.ps1` does this with a scratch key and checks that a tampered or forged release is refused.
4. An install checks when Paceline starts (Settings > Updates switch, on by default) and every 6 hours, never while a game is in front; Check now checks at once. Stable takes releases, Beta also prereleases; a version marked bad is never offered again.
5. A newer release is downloaded in the background into `app\<version>\`, every file checked against the signed manifest before it is kept, then waits: Update ready in Settings, a dot on the tray icon, "Update ready: restart" in the tray menu, one balloon. `state\update-status.json` holds the state line the app shows (checking, up to date, downloading n%, ready, waiting until your game closes, error; no_key in a copy without a release key, where the card offers no check).
6. It is applied on Restart to update, or by itself the next time the engine starts (sign-in, app restart), never while a game runs or the game hold holds ("Waiting until your game closes"). The engine undoes its changes and restarts into the new version; once that engine reports healthy, the app copies the new app, plugin and CLI exes into the install folder and starts again. Rules, data and settings stay.
7. The launcher runs a new version on probation: no health file within 2 minutes, twice, and it goes back to the previous version (kept on disk) and marks the new one bad. The install folder still holds the old exes then, and the tray says that Paceline went back when the app was open during the trial (Settings > Updates always shows the version in use). Go back to the previous version in Settings > Updates (or `paceline update rollback`) does the same by hand. Going back also drops a newer update that is waiting; the next check offers it again. Neither Go back nor an update that is asked for waits for a running check.
   An update by hand also works: close Paceline, unpack the newer zip over the folder, start it (or run `paceline install`). The version before stays as the one to go back to.
8. CLI: `paceline update check | apply | rollback | auto on|off | channel stable|beta | status`.
9. Priors pack: `paceline aggregate stats.jsonl <seq> priors.pack.json`, review it, `paceline sign-file <key> priors.pack.json`, upload both files to the `priors` release.
10. Why signed here and not in CI: the updater replaces its own exes and runs unelevated as the user, so it must check every release itself; signing in CI would put the key in a GitHub secret.