# Ludus · Game Save Backup for Windows

[中文说明](README.md)

Ludus backs up Minecraft Java Edition worlds to a private Git repository and restores any snapshot. Version **0.7.5** is a native Rust + Slint desktop application plus a headless `ludus-cli` executable. Ludus is open source under **GPL-3.0-only** (see [LICENSE](LICENSE)). GitHub remotes can be created from the app with a saved token; GitLab, Gitea, self-hosted HTTP(S)/SSH remotes, and local bare repositories work too.

## Highlights

### 0.7.5 (clearer retention settings)
- The GFS controls now read “最近 [days] 天 · [weeks] 周 · [months] 月” and a dynamic line underneath explains the current policy: all of today's snapshots are kept; the newest snapshot of each day, week, and month within the configured windows is kept; 0 for weeks or months skips that tier.
- The daily policy shows its own dynamic explanation, and the auto-backup description no longer gets clipped at the card edge.

### 0.7.4 (open source)
- Released under **GPL-3.0-only**. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- New **关于 Ludus · 许可证** (About Ludus · License) button in the sidebar shows the copyright notice, no-warranty statement, and links to the license and source code. Installers and portable builds include `LICENSE.txt` and `THIRD_PARTY_NOTICES.md`.
- The release repository `XJungit/ludus` is public; update checks work anonymously. Tokens remain optional for private forks and higher API limits.
- CI defaults to read-only permissions, uses SHA-pinned actions, runs unit tests in addition to integration tests, and only a tag-triggered release job receives write permission.

### 0.7.3 (connection test feedback)
- **Test connection** now gives visible feedback. On success a dialog shows the repository, branch, and remote HEAD (or that the remote is empty), and a persistent status line remains in the Settings credentials card. On failure the dialog title is “连接失败” and the card shows the failure reason. Previously a successful test only appended a line to the Overview log, so nothing appeared on the Settings page.
- The test uses the current unsaved form values for repository, branch, and token, so it can validate a configuration before saving.

### 0.7.2 (task cancellation)
- The status bar shows a **Cancel task** button while a background task is running. Queued tasks are removed immediately; the running backup/restore/verify/prune/download task stops at the next safe checkpoint and reports “任务已取消”.
- Cancellation is cooperative and only occurs before mutating phases: it never interrupts a Git commit/push or the folder move of a restore. Already committed/pushed work is not rolled back; uncommitted working-tree copies are resynced on the next run. Git transfers or fsck calls that are already executing finish before the cancel takes effect.

### 0.7.1 (update and drag-and-drop polish)
- Update checks and downloads can authenticate with the saved GitHub token, or with a dedicated token in the `LUDUS_UPDATE_TOKEN` environment variable. At that time the release repository was private; as of 0.7.4 `XJungit/ludus` is public and update checks work anonymously. Failed token access falls back to anonymous requests.
- Drag game folders onto the main window to add roots: `.minecraft`, a game root, a launcher instance folder, a `saves` folder, or a world folder. The resolved root is added to the Settings list and becomes active after saving settings. Instance folders are mapped to their inner `.minecraft` directory.

### 0.7.0 (P1 — access and maintainability)
- Any Git remote: `owner/repo` (GitHub only), full Git URLs, or a local bare repository. Tokens are sent only to github.com; other platforms use Git Credential Manager or SSH.
- Create a private GitHub repository from Settings, including repositories under an organization (`owner/repo`).
- `ludus-cli`: `status`, `list [--cloud]`, `scan [--deep]`, `backup`, `snapshots`, `restore`, `verify`, `prune`, `gc`, `test`, `diagnostics`, `repo-create`, and `update-check`; `--json` emits structured output.
- Snapshot diff: select a non-oldest snapshot in History and click "对比上一快照" to list file-level additions, modifications, deletions, and renames.
- Redacted local diagnostics export: version/system info, config, recent JSONL logs, and world statistics with tokens, repository URLs, configured roots, and absolute paths hidden. Nothing is uploaded.
- In-app update check: reads the latest GitHub Release, downloads only `Ludus-Setup-*.exe`, verifies the asset `sha256:` digest published by the GitHub Releases API, then lets the user confirm a silent install. Code signing (Authenticode) and an independent Ed25519 signature are **not** implemented yet.
- Portable mode (`portable.flag` next to the executable → `LudusData\`), launcher auto-discovery (Prism, MultiMC, Modrinth App, ATLauncher, CurseForge), and an uninstall prompt that can remove `%LOCALAPPDATA%\Ludus` while clearly stating that game saves and remote repositories are never touched.

### 0.6.0 (P0 — reliability and performance)
- v3 content fingerprints with per-file SHA-256 cache (`scan_cache.json`); full re-read every 24 hours or on a deep scan.
- Automatic backup after a world closes: non-destructive `session.lock` probing, 3 s quiet period (45 s cap), per-world skipping, `notify` file watching with a 10-minute fallback scan.
- Read-after-write SHA-256 verification during copy, per-world manifests under `.ludus/manifests/`, restore verification, preflight checks (readability, repository not inside the save, free space ≥ save size + 2 GB), and `verify` (git fsck + manifest comparison).
- Retention policies (fixed, daily, GFS, keep-all), pinned/protected snapshots, preview-before-prune, metadata remapping after history rewrites, and local `git gc`.

## Install and build

- Installer: `dist/installer/Ludus-Setup-0.7.5.exe` (Inno Setup; shows the GPLv3 license page; installs `Ludus.exe`, `ludus-cli.exe`, `LICENSE.txt`, and `THIRD_PARTY_NOTICES.md`).
- Portable folder: `dist/Ludus-Rust/Ludus.exe`, `dist/Ludus-Rust/ludus-cli.exe`, plus `LICENSE` and `THIRD_PARTY_NOTICES.md`.
- Requirements: Windows 10/11 x64 and Git for Windows (`git.exe` on PATH). No Python runtime is needed. Building requires Rust 1.85+ (verified with 1.101.0, MSVC), Inno Setup 6.7+ for the installer.

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --test rust_core
cargo test --lib
cargo build --release
pwsh .\build-rust.ps1
```

CI (`.github/workflows/ci.yml`) runs formatting, Clippy, unit tests, and the Rust core integration tests, then builds the installer. Workflow permissions default to read-only `contents: read` and actions are pinned to full commit SHAs. A separate release job, triggered only by `v*` tags, receives `contents: write` and publishes the GitHub Release with the installer and its `.sha256` file.

## GUI quick start

1. Open **Settings**. Enter a Git remote (`owner/repo` for GitHub, a full Git URL, or a local bare path), branch, and game root folders. For GitHub, add a fine-grained PAT with read/write access to repository contents; leave the token blank when using Git Credential Manager or SSH. Save, then test the connection.
2. Use **Create private repository** to have Ludus create a private GitHub repository with the saved token; the full name is filled back into the field and still needs Save.
3. **Backup now** uploads changed files as a commit. Unchanged worlds are skipped.
4. **Local saves** supports multi-select backups. **Cloud saves** lists every world in the remote repository even when local files are missing, and can restore them with one click.
5. **History** lists snapshots, restores to a new sibling directory, or replaces an existing save after first moving it to `<name>_backup_<timestamp>`. Snapshots can be pinned (never pruned) and annotated locally.
6. **Snapshot diff**: select a non-oldest snapshot and use **对比上一快照** (compare with previous snapshot).
7. **Auto backup**: enable a 1–1440 minute interval and optionally back up a world after it closes. Worlds locked by a running game are skipped. Closing the window can hide Ludus to the tray.
8. **Retention and maintenance**: choose fixed-N, daily, GFS, or keep-all; for GFS, set how many recent days, weeks, and months to cover (all of today's snapshots are kept, plus the newest snapshot per day/week/month in those windows; 0 for weeks or months skips that tier); **Clean old history** previews removals before rewriting local and remote history (force-with-lease) and running `git gc`. Pinned snapshots are always kept.
9. **Verify latest backup**, **Reclaim local space**, **Check for updates** (download → SHA-256 verification → confirm → silent install), and **Export diagnostics** are in Settings.

The current UI text is Simplified Chinese. A full bilingual interface is not yet implemented.

## CLI

`ludus-cli` uses the same data directory and configuration as the GUI (`LUDUS_HOME`, portable mode, or `%LOCALAPPDATA%\Ludus`). Exit codes: 0 success, 1 runtime failure or failed verification, 2 usage error. Progress goes to stderr; `--json` prints result JSON to stdout.

```powershell
ludus-cli status
ludus-cli --json list --cloud
ludus-cli scan --deep
ludus-cli backup --all
ludus-cli backup --world "Alpha" --force
ludus-cli snapshots --world "Alpha" --limit 20
ludus-cli restore --world "Alpha" --commit <SHA>
ludus-cli restore --world "Alpha" --replace
ludus-cli verify
ludus-cli prune --mode gfs --daily 7 --weekly 4 --monthly 12   # preview only
ludus-cli prune --apply
ludus-cli gc
ludus-cli test
ludus-cli diagnostics
ludus-cli repo-create my-world-vault --save
ludus-cli update-check
```

- `--world` accepts a unique world name or a full key. Cloud-only worlds are resolved for `snapshots`, `restore`, and `verify` (`restore --replace` requires a local world).
- `backup` defaults to all local worlds; it refuses worlds whose `session.lock` is in use unless `--force` is passed (which also skips the running-game check).
- `prune` is preview-only unless `--apply` is given. `--mode/--keep/--daily/--weekly/--monthly` override the saved policy for that invocation. Both preview and apply require local and remote history to be in sync.
- `verify` exits 1 when verification fails. `diagnostics` writes a redacted JSON file locally and never uploads it.
- `update-check` works anonymously because `XJungit/ludus` is public. It can still use the saved GitHub token, or `LUDUS_UPDATE_TOKEN` to override it, for private forks or higher API rate limits.

## Data and portable mode

- Default data directory: `%LOCALAPPDATA%\Ludus` containing the local Git work repository, `config.json`, `state.json`, `scan_cache.json`, `logs/`, `diagnostics/`, and `updates/`.
- GitHub tokens are encrypted with Windows DPAPI for the current user. They are never committed, logged, or passed on the Git command line (authentication uses `GIT_CONFIG_COUNT` for github.com).
- `LUDUS_HOME` overrides the data directory. `MC_CLOUD_SAVE_HOME` / `MC_CLOUD_SAVE_TOKEN` are still recognized for older setups. `LUDUS_UPDATE_TOKEN` optionally overrides the token used for update checks/downloads only.
- **Portable mode**: create an empty file named `portable.flag` beside the executable; data goes to `LudusData\` beside the executable. `LUDUS_HOME` still takes precedence.
- Uninstalling the installed build asks whether to delete `%LOCALAPPDATA%\Ludus` (default: keep). It never deletes game saves or remote repositories. Portable `LudusData\` is not touched by the uninstaller.
- Version 0.6.0 migrated `v2:` fingerprints to `v3:`; upgrades preserve configuration, state, and repository layout. Deleted files in a world are removed from the repository mirror on the next backup.

## Security and limitations (0.7.5)

- Automatic updates rely on HTTPS to github.com plus the release asset SHA-256 digest from the GitHub API. The app and installer are **not Authenticode-signed** and there is no independent signature; Windows may warn about an unknown publisher. Only update from the official `XJungit/ludus` repository.
- Update checks work anonymously because `XJungit/ludus` is public. The saved token (or `LUDUS_UPDATE_TOKEN`) remains optional for private forks or higher API limits; failed token access falls back to anonymous requests.
- Interface text is Simplified Chinese only; there is no English UI switch yet.
- Task cancellation is cooperative and takes effect only at safe checkpoints; an in-flight Git transfer, fsck, or directory move waits for the current step to finish and child processes are not force-killed.
- Minecraft Java Edition worlds are supported (official launcher, PCL2/HMCL version isolation, Prism, MultiMC, Modrinth App, ATLauncher, CurseForge layouts); other games are not yet supported.
- History cleanup rewrites commits and force-pushes with lease. Keep protected snapshots if you need them, and expect other devices to require re-syncing after a cleanup.
- Backup stops if Minecraft is running (detected by `javaw.exe` modules), except with explicit `--force` in the CLI or per-world auto-backup lock checks.
- Repositories work best under 1 GB. Use retention policies and `gc`; remote garbage collection is controlled by the hosting provider.

## Tests

`cargo test --test rust_core` runs ten serial integration tests using a temporary `LUDUS_HOME` and local bare remotes (no real repository is touched). `cargo test --lib` covers GitHub version comparison and repository-name parsing. The Python 0.3.1 reference implementation and its tests remain in the repository.

## Architecture

See [ARCHITECTURE.md](ARCHITECTURE.md) (Chinese; section 10 summarizes 0.7.0/0.7.1, section 12 summarizes 0.7.2, section 13 summarizes 0.7.3, section 14 summarizes 0.7.4, section 15 summarizes 0.7.5).

## License and open source

Ludus is released under the **GNU General Public License v3.0 only (GPL-3.0-only)**; see [LICENSE](LICENSE).

- You may use, study, modify, and redistribute Ludus. If you distribute modified versions or binaries, GPLv3 requires providing the corresponding source, preserving copyright and license notices, and adding no further restrictions.
- The program comes with no warranty; see GPLv3 sections 15–17. The in-app **关于 Ludus · 许可证** dialog shows the copyright notice, no-warranty statement, and how to obtain the license.
- Third-party dependencies (including Slint 1.19.1, used under its GPL-3.0-only option) and asset credits are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- See [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) before contributing; report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).
- Repository: https://github.com/XJungit/ludus . Ludus is an independent project and is not affiliated with Mojang Studios, Microsoft, GitHub, or the Slint developers. Minecraft is a trademark of Mojang Studios.
