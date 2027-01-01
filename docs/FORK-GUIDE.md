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
  - `~/.local/share/velvet/plugins/` (only the 3 core metadata/catalog Wasm plugins: `anilist`, `tmdb`, `trakt`; AIOStreams is the sole stream source, with all companion scraper/debrid plugins removed).
- **Source checkout:** `~/projects/velvet` on the Pi (`origin` → `https://github.com/biiome/velvet`).
- **Build offload machine:** A faster Windows x86_64 PC (linked via T3 Code when available) used for running the Rust test suite and cross-compiling `aarch64-unknown-linux-gnu` release binaries.

> **Fork self-updater:** `update_check.rs` is pointed at `biiome/velvet`, and [`.github/workflows/pi-release.yml`](../.github/workflows/pi-release.yml) builds native ARM64 (`aarch64-unknown-linux-gnu`) releases on GitHub Actions (`ubuntu-24.04-arm`). Push a `pi-vX.Y.Z` tag (or run the workflow with `tag: vX.Y.Z`) to publish a release on `biiome/velvet`, then run `velvet-brain update` on the Pi.

---

## 2. Fork Customizations (vs. Upstream `getvelvet/velvet`)

All fork customizations live in `crates/velvet-brain` so that `crates/velvet-ranker`, `crates/velvet-proto`, and the TV clients remain 100% compatible with upstream. (REMUX blocking is handled directly in AIOStreams.)

### A. Hide Titles Without a Digital Release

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

### B. Preserve AIOStreams / Custom-Addon Stream Order

When `builtin_scrapers` is disabled and a custom Stremio addon (such as AIOStreams) is active, Velvet trusts the addon's own sorting/filtering and uses its first playable cached result as the default (`auto_play`) instead of letting `velvet-ranker` scramble the list.

- **Order preservation ([`crates/velvet-brain/src/lib.rs`](../crates/velvet-brain/src/lib.rs)):**
  - In `rank_with_goose_v2_signals`, activates automatically when `!self.plugins.builtin_scrapers_enabled() && self.plugins.active_addon_count() > 0`.
  - Still runs `velvet_ranker::rank_candidates_v2_for_profile` so every stream receives full UI metadata (`parsed`, `provenance`, `print`, `optical_badge`, `why`) and hardware compatibility vetoes (unsupported codec, Hi10p, DV FEL, over-resolution, over-bitrate, CAM, 3D, AVI).
  - Keeps addon streams intact through the English movie title-token filter and trusts the addon's episode matcher (avoiding false `VETO_IDENTITY_AMBIGUOUS` vetoes on playback links).
  - `restore_addon_stream_order` immediately restores input order: on 4K TVs (`device_class.is_tv() && max_height >= 2160`), feasible cached 4K streams (`resolution >= 2160`) come first in exact addon order followed by feasible cached non-4K streams in addon order (so the first playable 4K stream becomes `auto_play`, with clean fallback when no 4K exists); on 1080p TVs and browsers, feasible cached streams stay in exact addon order. Uncached and hardware-vetoed streams follow at the bottom with `veto_line` intact. Owned local/adapter files still precede remote streams when present.

### C. Fork-Scoped Self-Updater & GitHub Actions Pi Release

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

1. **Digital-release filter:** `GET http://127.0.0.1:7420/api/v1/home` should not list upcoming or theatrical-only movies in `warm-movies`.
2. **AIOStreams order preservation:** `POST http://127.0.0.1:7420/api/v1/streams/resolve` with `builtin_scrapers = false` and AIOStreams active should pick AIOStreams' first playable cached 4K stream on 4K TVs (`max_height >= 2160`, falling back to non-4K in addon order when no 4K exists) and AIOStreams' first playable cached stream on 1080p TVs.
3. **AIOStreams-only plugins:** `velvet-brain doctor --json` should show only the 3 core metadata/catalog plugins (`anilist`, `tmdb`, `trakt`) and `aiostreams` as the sole stream provider.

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
- Resolve any merge conflicts while preserving all fork features (digital-release filtering, AIOStreams/custom-addon order preservation with 4K-first on 4K TVs, and fork-scoped updater/CI).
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
   - Live digital-release filter, AIOStreams order preservation, and plugins smoke tests pass.
3. **Automatically update reachable TV APKs** (`velvet-tv.apk` from the matching upstream `getvelvet/velvet` release, verified against `SHA256SUMS.txt`) on all ADB-reachable household TVs without asking first (`adb install -r` + silent `ACTION_PROVISION` broadcast), and verify connected TVs in `doctor --json`. If a TV is asleep/offline (e.g., Bedroom TV), note it concisely.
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
