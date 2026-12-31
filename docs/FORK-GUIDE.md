# Fork Operations & Upstream Upgrade Guide

This repository (`biiome/velvet`) is a maintained personal fork of [`getvelvet/velvet`](https://github.com/getvelvet/velvet) deployed on a Raspberry Pi (`aarch64` Linux) serving household Android TV / Google TV clients.

Read this alongside [AGENTS.md](../AGENTS.md) before making changes, deploying, or upgrading to a new upstream Velvet release.

---

## 1. Deployment Topology

- **Runtime host:** Raspberry Pi (`aarch64-unknown-linux-gnu`, Debian 13 / glibc 2.41).
- **Installed binary:** `~/.local/bin/velvet-brain` (symlinked at `~/.local/bin/velvet`).
- **Service:** Per-user `systemd` unit at `~/.config/systemd/user/velvet-brain.service`, started with `--config ~/.config/velvet/velvet.toml`.
- **Config & data:**
  - `~/.config/velvet/velvet.toml` (brain config) and `~/.config/velvet/secrets.toml` (**never read or print** — see the Golden Secret Rule in [AGENTS.md](../AGENTS.md)).
  - `~/.local/share/velvet/data/` (`velvet.db`, artwork cache, identity/pairing files).
  - `~/.local/share/velvet/plugins/` (3 core Wasm plugins: `anilist`, `tmdb`, `trakt` + companion `provider-pack` scraper/debrid plugins).
- **Source checkout:** `~/projects/velvet` on the Pi (`origin` → `https://github.com/biiome/velvet`).
- **Build offload machine:** A faster Windows x86_64 PC (linked via T3 Code when available) used for running the Rust test suite and cross-compiling `aarch64-unknown-linux-gnu` release binaries.

> **Fork self-updater:** `update_check.rs` is pointed at `biiome/velvet`, and [`.github/workflows/pi-release.yml`](../.github/workflows/pi-release.yml) builds native ARM64 (`aarch64-unknown-linux-gnu`) releases on GitHub Actions (`ubuntu-24.04-arm`). Push a `pi-vX.Y.Z` tag (or run the workflow with `tag: vX.Y.Z`) to publish a release on `biiome/velvet`, then run `velvet-brain update` on the Pi.

---

## 2. Fork Customizations (vs. Upstream `getvelvet/velvet`)

All fork customizations live in `crates/velvet-brain` so that `crates/velvet-ranker` (and its Goose C kernel hash verified by `scripts/check-contracts.py`), `crates/velvet-proto`, and the TV clients remain 100% compatible with upstream.

### A. Block REMUX Streams From Playback

Untouched 40–80 GB Blu-ray/UHD REMUX disc rips are filtered out everywhere while normal encodes (WEB-DL, WEBRip, BluRay x264/x265/HEVC/AV1) remain untouched. Watch Here's browser `ffmpeg` container remuxing (`Lane::Remux`) is unaffected.

- **Detection & resolution filtering ([`crates/velvet-brain/src/lib.rs`](../crates/velvet-brain/src/lib.rs)):**
  - `is_remux_release` / `is_remux_candidate` combines `velvet_ranker::parse_release(...).is_remux` with compound tokens (`bdremux`, `brremux`, `blurayremux`, `uhdremux`, `dvdremux`, `4kremux`, `2160premux`, `1080premux`, `hybridremux`) while avoiding false positives on movie title words (e.g. *"The Remux Archive [1080p WEBRip]"*).
  - `BrainState::gather_resolve` strips REMUX candidates from scraped results (before debrid cache checks) and from owned local/adapter candidates.
- **Release Radar & Season Planner:**
  - [`crates/velvet-brain/src/season/radar/providers.rs`](../crates/velvet-brain/src/season/radar/providers.rs) (`source_hash`)
  - [`crates/velvet-brain/src/season/radar.rs`](../crates/velvet-brain/src/season/radar.rs) (`Hint::matches`)
  - [`crates/velvet-brain/src/season/radar/fit.rs`](../crates/velvet-brain/src/season/radar/fit.rs) (`score`)
  - [`crates/velvet-brain/src/season/evidence.rs`](../crates/velvet-brain/src/season/evidence.rs) (`fit` & `assess`)
  - [`crates/velvet-brain/src/radar/play.rs`](../crates/velvet-brain/src/radar/play.rs) (`eligible` & `movie_identity`)
- **Playback safety net ([`crates/velvet-brain/src/http.rs`](../crates/velvet-brain/src/http.rs)):**
  - `play_stream_inner`, `finish_debrid_play`, and `resolve_candidate_for_watch` reject REMUX candidates or unlabeled torrents whose resolved filename is a REMUX with HTTP `422` (`REMUX_DISABLED`). In Watch Here, `WatchResolveError` uses `SourceFallback::Continue` so automatic playback advances to the next non-REMUX candidate.

### B. Hide Titles Without a Digital Release

Movies that have not yet been released digitally (future releases or theatrical-only movies) and unreleased/upcoming shows are hidden from browse and search surfaces.

- **Release window evaluation ([`crates/velvet-brain/src/series.rs`](../crates/velvet-brain/src/series.rs)):**
  - `parse_tmdb_release_window` & `tmdb_movie_release_window` reuse the cached `brain_kv` entry `tmdb:movie:{id}:release_dates` to extract both Digital/Physical (`type 4 | 5`) and Theatrical (`type 1..=3`) dates.
  - `retain_digitally_released` (for `MediaItem`) and `retain_digitally_released_lens` (for `LensItem`):
    - Always preserve owned `local:` / `adapter:` media.
    - Immediately hide future premieres (`premiered > today`), future years (`year > today.year()`), and `WorkStatus::Upcoming`.
    - Fast-path keep older movies (`>= 365` days since premiere, or `year < today.year() - 1`) without network calls.
    - For recent/current-year movies, check TMDb release dates concurrently (2.5 s per-lookup timeout): keep if Digital/Physical date `<= today`, or if no Digital/Physical date is logged and theatrical premiere is `>= 365` days old.
- **Wired surfaces ([`crates/velvet-brain/src/http.rs`](../crates/velvet-brain/src/http.rs)):**
  - `filter_home` (Home rails, excluding `continue-*`, `saved*`, and `radar*`).
  - `feed_page` (all catalog/browse feeds, excluding `history_*`, `saved_*`, and `radar_*`).
  - `search` (all search paths) and `recall` (local-only cache check so theatrical-only titles never flash before `/api/v1/search` merges).
  - `filter_discovery` (`/api/v1/discovery` lens pages, active for both restricted and unrestricted profiles).

### C. Original-Audio Stream Ranking & Foreign-Dub Filtering

Ensures playback always prefers the title's original audio language (e.g. English for *The Blacklist*, Hindi for Bollywood films, Korean for Korean titles, Russian for Russian titles) and never auto-plays Russian or other foreign-dubbed releases.

- **Release-name language classification ([`crates/velvet-brain/src/lib.rs`](../crates/velvet-brain/src/lib.rs)):**
  - `classify_release_language` (`ReleaseLangFit::Clean` / `ForeignTaggedMulti` / `ForeignOnly`) resolves the desired audio language from `audio_mode`, explicit `preferred_audio_lang`, and TMDb/Trakt `original_language`.
  - Recognizes counted/prefixed multi-track tags (`2xRus`, `3xRus`, `3Rus`, `2xUkr`, `14xRUS`), Russian dubbing studios and CIS tracker repacks (`NewStudio`, `LostFilm`, `Baibako`, `ULTRAHDCLUB`, `BLUEBIRD`, `RGzsRutracker`, `ExKinoRay`, etc.), Cyrillic script on non-Cyrillic titles, and expanded regional languages (`Telugu`, `Tamil`, `Korean`, `Hungarian`, `Czech`, `VOSTFR`, etc.) while skipping title words (e.g. *"Russian Doll"*) and subtitle tags (`Eng.Subs`, `Sub.Eng`, `ESub`).
  - In `rank_with_goose_v2_signals`:
    - Clean original/untagged releases keep `lang_fit = 2`.
    - Foreign-tagged multi-audio repacks (`2xRus.Eng.TrollUHD-ULTRAHDCLUB`, `3xRus.Eng`, `HUN.ENG`, `MULTi VFF`) and understood non-original dubs (e.g. English dub on a Hindi/Korean title) are demoted to `lang_fit = 1` so clean native releases win regardless of audio codec tie-breaks.
    - Foreign-only dubs (`3Rus`, `2xRus`, `NewStudio`, `BLUEBIRD`, `VOSTFR`, `Telugu` on a Hindi film) get `lang_fit = 0` and `lang_unfit = true` (`VETO_NO_TARGET_SUB_OR_AUDIO`) for remote candidates so they are never auto-played.

### D. Fork-Scoped Self-Updater & GitHub Actions Pi Release

- **Updater target ([`crates/velvet-brain/src/update_check.rs`](../crates/velvet-brain/src/update_check.rs)):** `GITHUB_OWNER` is set to `"biiome"` so `velvet-brain update` and background update checks target `biiome/velvet` releases instead of upstream `getvelvet/velvet`.
- **Automated ARM64 CI releases ([`.github/workflows/pi-release.yml`](../.github/workflows/pi-release.yml)):** Runs on `ubuntu-24.04-arm`, executes `velvet-brain` library tests, builds the release binary with `VELVET_BUILD_VERSION`, packages `velvet-brain-aarch64-unknown-linux-gnu.tar.gz` + `SHA256SUMS.txt`, and publishes a GitHub Release on `biiome/velvet` (triggered via `pi-vX.Y.Z` tags or manual `workflow_dispatch`).

---

## 3. Build, Test, and Deploy Workflow

Release builds of `velvet-brain` use `opt-level = 3`, `lto = "thin"`, and `codegen-units = 1`, which is slow on a Raspberry Pi. Offload compilation and test runs to the Windows build PC whenever available.

### Step 1: Fast Local Checks (on Pi)

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --check
python3 scripts/check-contracts.py
bash scripts/check-hygiene.sh
```

### Step 2: Unit Tests & Cross-Compile (on Windows Build PC)

On Windows, set `CC_x86_64_pc_windows_msvc=clang-cl` for host tests (MSVC `cl.exe` does not dead-code-eliminate `gs_divfail` in `velvet-ranker`'s C kernel).

```powershell
# Targeted + full velvet-brain library unit tests
$env:VELVET_SKIP_PLUGINS = "1"
$env:CC_x86_64_pc_windows_msvc = "clang-cl"
cargo test -p velvet-brain --locked --lib

# Release cross-compile for Raspberry Pi (glibc 2.28 floor <= Debian 13's glibc 2.41)
# Requires: rustup target add aarch64-unknown-linux-gnu, cargo-zigbuild, zig
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28 -p velvet-brain --locked --target-dir target-aarch64
```

Transfer the built binary (`target-aarch64\aarch64-unknown-linux-gnu\release\velvet-brain`) to the Pi (e.g., `scp -o BatchMode=yes ... <user>@<pi-lan-ip>:/tmp/velvet-brain-new`).

### Step 3: Atomic Swap & Verification (on Pi)

```bash
set -euo pipefail
file /tmp/velvet-brain-new          # verify: ELF 64-bit LSB pie executable, ARM aarch64
chmod 0755 /tmp/velvet-brain-new
/tmp/velvet-brain-new --version

# Back up previous binary and swap atomically
cp -p ~/.local/bin/velvet-brain ~/.local/share/velvet/velvet-brain.prev.bak
install -m 0755 /tmp/velvet-brain-new ~/.local/bin/velvet-brain.new
mv -f ~/.local/bin/velvet-brain.new ~/.local/bin/velvet-brain
rm -f /tmp/velvet-brain-new

systemctl --user restart velvet-brain.service
systemctl --user status velvet-brain.service --no-pager
~/.local/bin/velvet-brain doctor --probe --json
```

### Live Smoke Tests

1. **REMUX filter:** `POST http://127.0.0.1:7420/api/v1/streams/resolve` for a popular 4K movie should return `0` REMUX candidates; `POST /api/v1/streams/play` with a REMUX candidate should return HTTP `422` (`REMUX_DISABLED`).
2. **Digital-release filter:** `GET http://127.0.0.1:7420/api/v1/home` should not list upcoming or theatrical-only movies in `warm-movies`.
3. **Original-audio ranking:** `POST http://127.0.0.1:7420/api/v1/streams/resolve` should select clean original-language streams across English (*The Blacklist*), Hindi (*Jawan*, *DDLJ*), and Korean (*Parasite*) titles — demoting `2xRus.Eng` / `3xRus.Eng` / `MULTi VFF` repacks below clean native releases and vetoing foreign-only dubs (`3Rus`, `2xRus`, `NewStudio`, `BLUEBIRD`, `VOSTFR`).

### TV Provisioning Notes

- **Discover TVs:** `velvet-brain tv discover --json` (and `_adb-tls-connect._tcp.local.` mDNS for Android 11+ Wireless Debugging devices like Chromecast with Google TV).
- **Silent background provisioning (no app launch / no interruption):**
  ```bash
  adb -s <tv-ip>:<port> shell am broadcast \
    -n tv.getvelvet/.ProvisioningReceiver \
    -a tv.getvelvet.ACTION_PROVISION \
    --es brain_url "http://<pi-lan-ip>:7420"
  ```
- **Update APK on a TV:** `velvet-brain tv sideload <tv-host> --brain-url http://<pi-lan-ip>:7420 --json` (or `adb -s <tv-ip>:<port> install -r velvet-tv.apk` for Wireless Debugging ports).

---

## 4. Upstream Upgrade Plan (When a New `getvelvet/velvet` Version Ships)

Follow this checklist whenever a new release (e.g. `v0.4.5`, `v0.5.0`) is published on `github.com/getvelvet/velvet`:

### 1. Review the Upstream Release
- Check the release notes and diff from our current base tag to the new tag:
  - Look for **database schema migrations** (`crates/velvet-db`), **WIT interface changes** (`wit/`), **toolchain pin bumps** (`rust-toolchain.toml`, Zig version), or **changes to our touched files** (`http.rs`, `lib.rs`, `series.rs`, `radar/play.rs`, `season/*`).
  - Check whether `getvelvet/provider-pack` also shipped updated companion scraper/debrid Wasm plugins.

### 2. Back Up Live State on the Pi
Before running a newer binary that may migrate `velvet.db`:
```bash
mkdir -p ~/.local/share/velvet/backups/$(date +%F)
cp -p ~/.local/bin/velvet-brain ~/.local/share/velvet/backups/$(date +%F)/velvet-brain
# Stop briefly to get a clean SQLite/Turso snapshot (live velvet.db holds an exclusive lock)
systemctl --user stop velvet-brain.service
cp -p ~/.local/share/velvet/data/velvet.db* ~/.local/share/velvet/backups/$(date +%F)/
systemctl --user start velvet-brain.service
```

### 3. Rebase (or Merge) the Fork Onto the New Upstream Release
```bash
git remote get-url upstream >/dev/null 2>&1 || git remote add upstream https://github.com/getvelvet/velvet.git
git fetch upstream --tags

# Work on an upgrade branch first so master stays clean until verified
git checkout -b upgrade/vX.Y.Z
git rebase upstream/master   # or: git rebase vX.Y.Z
```
- Resolve any merge conflicts while preserving all fork features (REMUX blocking, digital-release filtering, and original-audio ranking / foreign-dub filtering).
- If `rust-toolchain.toml` bumped the Rust version, make sure the build PC installs the new pinned toolchain (`rustup target add aarch64-unknown-linux-gnu`) before cross-compiling (or offload the ARM64 build to GitHub Actions via `gh workflow run pi-release.yml -R biiome/velvet --ref master`).

### 4. Verify Contracts, Hygiene, and Tests
- On Pi: run `cargo fmt --check`, `python3 scripts/check-contracts.py`, and `bash scripts/check-hygiene.sh`.
- On Windows build PC: run `VELVET_SKIP_PLUGINS=1 CC_x86_64_pc_windows_msvc=clang-cl cargo test -p velvet-brain --locked --lib` and cross-compile `velvet-brain` with `cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28 -p velvet-brain --locked --target-dir target-aarch64`.

### 5. Update Core Wasm Plugins (and Companion Plugins if Needed)
Download `velvet-plugins.tar.gz` and `SHA256SUMS.txt` from the matching `getvelvet/velvet` release tag, verify the SHA-256 checksum, and replace the 3 core plugins (`anilist.component.wasm`, `tmdb.component.wasm`, `trakt.component.wasm`) in `~/.local/share/velvet/plugins/` (keeping `0600` permissions and leaving companion plugins intact unless `provider-pack` also updated).

### 6. Deploy, Verify, and Push
1. Atomically swap `~/.local/bin/velvet-brain` and run `systemctl --user restart velvet-brain.service`.
2. Run `velvet-brain doctor --probe --json` and verify:
   - `brain_reachable: true`, `config_ok: true`, updated `version`, `TMDb` & `TorBox` slots `status: "ok"`.
   - Live REMUX filter, digital-release filter, and original-audio ranking smoke tests pass.
3. Update TV APKs (`velvet-tv.apk` from the matching release) when desired, and verify connected TVs in `doctor --json`.
4. Merge/fast-forward `upgrade/vX.Y.Z` into `master` and push to `origin` (`biiome/velvet`) — use `--force-with-lease` only if you rebased already-pushed fork commits; otherwise prefer a normal merge commit on `master` to avoid rewriting published history.

### 7. Rollback Procedure
If anything breaks after upgrading:
```bash
systemctl --user stop velvet-brain.service
install -m 0755 ~/.local/share/velvet/backups/<date>/velvet-brain ~/.local/bin/velvet-brain
# Only if a DB migration caused issues:
# cp -p ~/.local/share/velvet/backups/<date>/velvet.db* ~/.local/share/velvet/data/
systemctl --user start velvet-brain.service
```
