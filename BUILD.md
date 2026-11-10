# Building AltHarbor on another Windows PC

The source in this folder has never been compiled. The PC it was written on has Smart App
Control enforced, and that setting was deliberately left on.

## Evidence that native builds are blocked on the authoring PC

Command, run in `app\src-tauri` at 2026-11-09 22:36:42 -05:00:

```
cargo check
```

Output (exit code 101):

```
error: failed to run custom build command for `proc-macro2 v1.0.107`
Caused by:
  could not execute process `<project>\app\src-tauri\target\debug\build\proc-macro2-1c0ac34a35bccc94\build-script-build` (never executed)
Caused by:
  An Application Control policy has blocked this file. (os error 4551)
```

Matching events in the `Microsoft-Windows-CodeIntegrity/Operational` log, same second, same file:

- ID 3033 (22:36:42.968): cargo.exe attempted to load `...\proc-macro2-1c0ac34a35bccc94\build-script-build.exe` that did not meet the Enterprise signing level requirements.
- ID 3077 (22:36:42.969): the same load blocked under `Policy ID:{0283ac0f-fff1-49ae-ada1-8a933130cad6}`.

Also, `HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy\VerifiedAndReputablePolicyState` reads `1`.

The block happens at cargo's first build script, before any AltHarbor code is compiled. So it
says nothing about whether AltHarbor's own code compiles.

## Requirements on the build PC

- Windows 10 or 11, x64, where locally built unsigned programs are allowed to run. That means no
  enforced Smart App Control and no WDAC policy blocking them. Check this before starting, the
  same way as above.
- Visual Studio 2022 Build Tools with the "Desktop development with C++" workload (MSVC v143
  and a Windows 10/11 SDK).
- Rust stable ≥ 1.95 (MSVC toolchain) via rustup. It was written against 1.99.1.
- Node.js 24 LTS, which includes npm.
- Microsoft Edge WebView2 Runtime (already present on current Windows 11).
- The `cargo` and `npm` steps below download crates and packages from crates.io and the npm registry.

## Steps

1. Copy the `app` folder to the build PC. Leave out `node_modules`, `dist` and `src-tauri\target`.
2. Open a terminal in `app` and run:

```bash
npm ci
```

```bash
npx tsc --noEmit
```

```bash
node scripts/check-i18n.mjs
```

```bash
cargo test --manifest-path src-tauri/Cargo.toml
```

3. Fix any compile errors in the new code. Then regenerate the TypeScript bindings, which were
   written by hand. Afterwards, `git diff` or compare `src/bindings` to see whether anything changed:

```bash
npm run bindings
```

4. Build the release exe. The bundle is disabled in `tauri.conf.json`, so this gives a bare exe:

```bash
npm run tauri build -- --no-bundle
```

Output: `app\src-tauri\target\release\altharbor.exe`

5. Run it once with no accounts. Open Tools → Lab and check that Resources fills in real numbers
   within a few seconds.

The data folder is `%LOCALAPPDATA%\AltHarbor`, separate from any RoALT install.

## Building on GitHub Actions (manual trigger)

`.github/workflows/build.yml` runs on a GitHub-hosted `windows-latest` runner. It runs
**only when you start it**: there is no push, pull-request or schedule trigger. It uses:

- no secrets;
- read-only repository access, and the checkout token is not kept;
- no release, signing or winget step.

RoALT's own `ci.yml`, `release.yml` and `winget.yml` were removed from this copy. They would run
on every push and publish under RoALT's name. The originals are still in `.research/RoALT`.

**What it does, in order:**

1. Installs Rust `1.99.1` with clippy. That is the version the source was written against; the
   project needs at least 1.95.
2. Sets up Node 24 and runs `npm ci` from `package-lock.json`.
3. Runs `npm run build`: tsc, the translation check and Vite.
4. Runs `cargo check --all-targets --locked`, then `cargo test --locked` (from `src-tauri/Cargo.lock`).
5. Reports any difference between the hand-written `src/bindings` and what ts-rs generates.
   This is a warning, not a failure. The generated bindings are uploaded as `generated-bindings`.
6. Runs `npm run tauri build -- --no-bundle -- --locked`.
7. Uploads the artifact `altharbor-windows-x64-<commit sha>`, kept 14 days. It contains:
   - `altharbor.exe` (unsigned)
   - `SHA256SUMS.txt`
   - `BUILD-INFO.txt`
   - `LICENSE`, `NOTICE.md`, `ALTHARBOR.md`, `BUILD.md`
8. Runs `cargo clippy -D warnings` last, so a lint failure doesn't stop the exe being uploaded.
   You can switch this off when starting the run.

No account data, cookies, vault or logs exist on the runner, so none can reach an artifact.

**To trigger it.** You do these steps yourself; nothing has been pushed or run.

1. Make a **private** GitHub repository whose root is this `app` folder. Don't include
   `.research`: it holds other projects' code, and MultiAlt is GPL-3.0. `.gitignore` already
   leaves out `node_modules`, `dist`, `src-tauri/target` and `.claude`.
2. Commit and push to the default branch. GitHub only offers "Run workflow" for a workflow on
   the default branch.
3. Start it in one of two ways:
   - In GitHub: open **Actions → Build AltHarbor (Windows) → Run workflow**, pick the branch, then **Run workflow**.
   - With the GitHub CLI:

```bash
gh workflow run build.yml --ref main
```

4. Watch it. The first run takes roughly 20–40 min because nothing is cached yet.

```bash
gh run watch
```

**To download the exe:**

- In GitHub: open the run's page, scroll to **Artifacts** and download
  `altharbor-windows-x64-<sha>` (a zip).
- With the GitHub CLI, get the run id from `gh run list --workflow build.yml`, then:

```bash
gh run download <run-id> --name altharbor-windows-x64-<sha> --dir altharbor-ci
```

Then check the hash in PowerShell against `SHA256SUMS.txt`:

```
Get-FileHash .ltharbor-ciltharbor.exe -Algorithm SHA256
```

Private repositories use your account's Actions minutes; Windows runners count at a higher rate.

**What a green run proves:** the code compiles, the unit tests pass on GitHub's runner, and an
exe was produced.

**What it doesn't prove:**

- That Smart App Control on this PC will let the exe run. The exe is unsigned and has no
  reputation, so Smart App Control may well block it here. This has not been tried.
- Any live Roblox behaviour: login, signup, launching, multi-instance or the benchmark.

## Still untested

The only checks that were run are `tsc --noEmit`, `check-i18n.mjs`, `vite build`, and a render
of the Lab page against mock IPC data in a browser. Everything else is untested:

- **The GitHub Actions workflow itself**: it has never run. Only its YAML was checked, by
  parsing it. A first run may need fixes.
- **Whether Smart App Control accepts a CI-built `altharbor.exe`** on this PC. It is unsigned.
- **Compilation** of all Rust: RoALT's original code under this toolchain, and the new or changed
  files: `instances/pressure.rs`, `signup.rs`, `launcher/bench.rs`, `launcher/bulk.rs`
  (`wait_for_room`), `instances/rejoin.rs`, `webview.rs` (`capture`, `capture_signup`),
  `storage/mod.rs` and `015_account_passwords.sql`, `commands.rs`, `vault/backup.rs`,
  `online.rs`, `self_update.rs`, `news.rs`, `main.rs`, `model.rs`, `instances/metrics.rs`.
- **Every Rust unit test**: RoALT's existing ones and the new ones:
  - pressure gate hysteresis, limit messages, capacity advice, bounded history, PID-reuse descendants, policy limits;
  - password generator, rejection sampling, username rules, signup commit mismatch / expiry / empty password;
  - benchmark stage plan, health verdicts, startup peaks;
  - backup password round trip.
- **Live Windows readings**: commit charge, the `\Memory\Pages Input/sec` counter, manager and
  WebView2 process measurement, and loop lag.
- **Launch pause**: whether it actually holds batch launches and auto-rejoins under real pressure.
- **Signup assistant end to end**: whether Roblox's signup page still uses `signup-username` and
  `signup-password`, cookie capture after signup, the identity check, the atomic save, and the
  refusal to overwrite. **No account was created.**
- **Stored passwords**: reveal and copy with re-authentication, export into an encrypted backup,
  and restore.
- **Staged benchmark with real clients**: launch, health judgement, closing the unhealthy
  stage's clients, the soak run, the saved report. **No Roblox client was launched**, so nothing
  shows that any number of simultaneous clients works, 20 included.
- **Disabled outbound calls**: never contacting upstream's counter and updater was not observed
  on the network.
- **Rebranding**: the release exe's name, window titles and log file name.
- **RoALT behaviour carried over unchanged**: multi-instance, process tracking, reconnect
  backoff, settings restore, whether FPS and graphics settings take effect, and live-preview
  defaults. None were re-verified here.
