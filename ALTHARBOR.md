# AltHarbor

AltHarbor is a local-only Roblox account manager for Windows. It is a fork of **RoALT** by
inspectsoftware (MIT). Base: `.research/RoALT` at `d16b3e277ce24859a5159354a6f289891b09fe2f`.
`LICENSE` (MIT, inspectsoftware's copyright) and `NOTICE.md` are kept unchanged. RoALT's notice
says a fork must use its own name and branding, so the visible name is AltHarbor and links to
upstream's Discord, donations and releases are hidden (`src/features/donate/links.ts`).

- **MultiAlt** (GPL-3.0) was read for reference only. None of its code is copied here.
- **RobloxAccountManagerPlus** contains only docs and screenshots, no source.

## Screenshots

Captured from the dev-only preview (`npm run dev` in a browser, `src/dev/mockIpc.ts`) at 1280×800.
The screenshots use fictional demo data: every account, game and number is invented. The preview's
"Preview · fake data" badge is hidden for these captures only.

<img src="docs/images/sessions.webp" alt="Sessions: launches paused for low memory, with the reason, Open Performance and Cancel batch, beside four running clients" width="900">

**Sessions:** running clients, the launch queue, and why launches are paused with what to do next.

| | |
|---|---|
| <img src="docs/images/home.webp" alt="Overview: four running clients with live previews"><br>**Overview** | <img src="docs/images/home-light.webp" alt="Overview in the light theme"><br>**Overview, light theme** |
| <img src="docs/images/accounts.webp" alt="Accounts: status, groups and a details panel"><br>**Accounts** | <img src="docs/images/play.webp" alt="Play: who plays, where to, and a batch with one failed account"><br>**Play** |
| <img src="docs/images/monitor.webp" alt="Monitor: CPU, memory, commit, GPU and I/O per client"><br>**Monitor** | <img src="docs/images/servers.webp" alt="Servers: a game's public servers by players, ping and FPS"><br>**Servers** |
| <img src="docs/images/performance.webp" alt="Performance: presets and fine-tuning"><br>**Performance** | <img src="docs/images/settings.webp" alt="Settings: launching and recovery"><br>**Settings** |

## Build status on this PC

**Compiled and tested on GitHub Actions and on this PC; the CI exe runs here.** While Smart App
Control was on, it blocked cargo's build scripts here (`os error 4551`, CodeIntegrity event 3077).
The user later turned it off themselves. The local build also needed Strawberry Perl for the
vendored OpenSSL (see BUILD.md).

| Check | Where | Result |
|---|---|---|
| `npm run build` (tsc, i18n check, Vite) | CI and local | pass |
| `test:sounds`, `test:news`, `test:liquid` | local | pass |
| `cargo check --all-targets --locked` | CI (`windows-latest`, Rust 1.99.1) | pass |
| `cargo test --locked` | CI | 529 passed, 0 failed, 13 ignored |
| `cargo clippy --all-targets --locked -- -D warnings` | CI | pass |
| ts-rs bindings vs `src/bindings` | CI | identical |
| `npm run tauri build -- --no-bundle` | CI | `altharbor.exe`, 15,792,640 bytes, unsigned |
| `cargo check --all-targets` / `cargo test` | local (Strawberry Perl 5.42.3.1 via `OPENSSL_SRC_PERL`) | pass; 529 passed, 0 failed, 13 ignored; bindings unchanged |
| 9 safe ignored tests | local | 9 pass (`captures_a_real_window` after its fix, see below) |
| CI exe started on this PC (no accounts) | local | starts, DPAPI vault unlocks, all sections open, closes cleanly |
| Lab → Resources against Windows counters | local | total RAM, commit charge/limit and manager memory match Windows within one sample |

CI run 3: commit `8a49386`, exe SHA-256
`cac2182a3dbea5616fefdecc4e1cc007158121584dd91ddcb21aef4d24176e62`. Runs 1–2 failed on three
`self_update` tests (the rebrand had changed a signed test vector and a recorded upstream release)
and on one clippy `needless_borrow`; all were fixed.

Nothing has been launched against Roblox, and no account was added or created. The only Roblox
request so far is one sign-in check of a made-up, invalid cookie, which was correctly refused.

### Ignored tests (13)

| Test | Needs | Safe to run locally |
|---|---|---|
| `autopsy::asks_windows` | this PC's Application event log | yes |
| `capture::captures_a_real_window` | a desktop session (captures the taskbar) | yes |
| `gpu::reads_real_counters` | Windows GPU counters | yes |
| `window::move_loop_…`, `window::size_loop_…`, `resize::dragging_an_edge_…` | opens and moves its own test windows | yes; best with no typing meanwhile |
| `capture::measures_flashes` | `ROALT_TEST_HWND` set to a client window | returns at once without it |
| `news::live`, `rolimons::live`, `roblox_api::live_public_endpoints` | network to DevForum, Roblox newsroom, Rolimons, public roblox.com APIs; no cookie | yes; public reads only |
| `diagnostics::redacts_real_logs` | this PC's Roblox logs | ask first: reads logs that name the user's accounts |
| `resize::real_client_window` | starts Roblox | ask first |
| `online::live` | pings upstream RoALT's usage counter | no: AltHarbor deliberately never contacts it |

Local results (2026-11-10):
- Pass: `asks_windows`; `reads_real_counters` (37 processes with GPU memory); the three window tests; `news::live`; `rolimons::live` (2,583 items); `live_public_endpoints`.
- `captures_a_real_window` used to capture the taskbar. On this PC it failed 4 of 4 runs ("not one flat colour"), because the taskbar auto-hides. It now creates, paints and destroys a window of its own, so it touches no other app. It passed 3 of 3 runs with the taskbar still auto-hidden.
- Not run: `redacts_real_logs` (Roblox logs), `real_client_window` (starts Roblox), `online::live` (upstream counter).

## Architecture (what was added or changed)

The architecture is RoALT's, with a thin React/Tauri 2 UI. Everything below is in Rust unless
the table says otherwise.

| Area | File | What |
|---|---|---|
| Resource monitor | `src-tauri/src/instances/pressure.rs` | One shared 2 s loop reads: available RAM; commit charge against the commit limit; CPU over all logical processors; `\Memory\Pages Input/sec`; and the manager's own process and its WebView2 descendants as separate groups (private WS, WS, private bytes, CPU). Descendants are found with a Toolhelp tree; a child that started before its parent is skipped (a reused PID). The ring buffer holds 900 samples. |
| Launch gate | `pressure.rs` `Gate`, `launcher/bulk.rs` `wait_for_room`, `instances/rejoin.rs` `skip_reason` | Batch launches and auto-rejoins wait while a limit has been crossed for N readings in a row. They resume after M readings back under the limit. The batch note says why. Waiting can be cancelled. |
| Capacity advice | `pressure.rs` `advise` | Room left from measured per-client working set, commit and CPU, after the configured headroom. Commit is counted too, so a trimmed working set is never treated as freed memory. |
| Signup assistant | `src-tauri/src/signup.rs`, `webview.rs` `capture_signup` | Opens Roblox's official signup page and fills only empty username and password fields. Passwords come from a CSPRNG (`getrandom`), 20 characters, rejection-sampled. The user does the profile, captcha and verification. Identity is checked with bounded retries on 429. Save happens only after the user confirms the user id and the password actually used. One transaction inserts the account and its password, and an existing account is never overwritten. One window at a time, with a 30 s cooldown. The pending signup expires after 30 min. |
| Stored passwords | `storage/migrations/015_account_passwords.sql`, `storage/mod.rs`, `commands.rs` | A vault-encrypted `password` column (AES-256-GCM, AAD `altharbor.password.<user_id>`). Reveal and copy need the same re-authentication as a cookie. Encrypted `.roalt` backups carry it. A restore writes it only for a new row or a row whose cookie was just verified as that user. |
| Benchmark | `src-tauri/src/launcher/bench.rs` | A staged real-client run (see below). |
| Owned close | `commands.rs` `close_owned_instance` | Closes a tracked client by its id (PID + start time). Used by the benchmark. |
| Telemetry/updates off | `online.rs`, `self_update.rs`, `news.rs`, `model.rs` | Upstream's usage counter is never contacted. Upstream's release channel is disabled, because it would install RoALT over this fork. The RoALT release feed is removed from News. Discord presence is off by default. |
| UI | `src/features/lab/LabView.tsx` (+ `lab.css`), Tools → **Lab** | Resources, signup assistant and benchmark. Polls only while the page is visible. English only. |

## Feature matrix

Legend: **Existing** = in RoALT and kept · **Modified** = changed here · **New** = added here ·
**Unsupported** = deliberately not provided.

| Feature | Status | Notes |
|---|---|---|
| Account groups, aliases, notes, colours, search, ordering | Existing | `storage` groups/meta/`reorder_accounts` |
| Session status (valid / invalid / challenged) | Existing | |
| Interactive official login (WebView2, user presses Log In) | Existing | `webview::capture_login` |
| Explicit cookie / `user:pass` import of user-owned accounts | Existing | |
| Encrypted vault (DPAPI or master password + Argon2id), SQLCipher DB | Existing | Never falls back to plaintext. Crash-safe migration in `storage/cipher.rs`. |
| Encrypted backup / restore | Existing → Modified | Now includes stored passwords. Restore never overwrites with another user's cookie. |
| Place / server / private-link / user targets, favourites | Existing | |
| Sequential, cancellable batch launch with delay and 403 back-off | Existing | |
| Startup concurrency | Existing (fixed at 1) | Launches are strictly sequential. Concurrency above 1 is not offered. |
| Pause launches under sustained pressure, with the reason | New | |
| PID + process creation time tracking; PID-reuse safe | Existing | `instances::process::started` checks |
| Running / joining / in-game / disconnected / exited / expired cookie | Existing | Log watching (`logwatch`) |
| Bounded reconnect with back-off and a crash breaker | Existing → Modified | Also waits while resources are under pressure. |
| Focus / close owned clients, window layouts | Existing | |
| Exit leaves clients running; limits released, settings restored | Existing | `RunEvent::Exit` handler |
| Never closes unrelated clients | Existing | Exception: `multi_instance_take_over` closes Roblox's singleton handle inside running clients, and only on the user's confirmation. It doesn't terminate them. |
| Multi-instance behind one component with diagnostics | Existing | `instances::multi` (named mutex, optional cookie-file lock). No injection. |
| Manager vs. WebView2 vs. Roblox memory/CPU, separately | New | Lab → Resources |
| Private WS, WS, private bytes, available RAM, commit, CPU (normalized) | New (system/manager); Existing (per client) | CPU % is "of all logical processors" everywhere. |
| GPU metrics | Existing | Per-process engine utilization and dedicated memory, from PDH |
| Bounded history | New | 900 samples |
| Capacity advice from measurements + headroom | New | `performance.rs` also has RoALT's own suggestions |
| CPU cap / affinity / EcoQoS, optional | Existing | Off by default. Effects not benchmarked here. |
| Working-set trim: optional, infrequent | Existing | Off by default (`trim_every_min: 0`) |
| Hard memory cap / auto-restart on memory, off by default | Existing | `mem_restart_mb: 0` |
| Shared Roblox settings preserved and serialized | Existing | `client_settings` LOCK + restore; `flags` saved and restored |
| FPS / graphics: requested vs. verified | Existing (partial) | RoALT waits until the client has read its settings file. It does not confirm the in-game frame rate. Unverified. |
| Arbitrary FastFlag collections | Existing (user-entered only) | Roblox applies only its allowlist; nothing extra is shipped |
| Live previews off unless requested | Existing, **unverified** | The default preview rate is 15 fps when previews are shown. Whether any preview starts without a request was not checked. |
| Signup assistant (official page, manual verification) | New | |
| Staged real-client benchmark with soak | New | |
| Remote dashboard / telemetry / webhooks / external control | Off | No web server in this build. Usage counter and updater disabled. The Discord webhook exists but is opt-in only (no URL is set by default). |
| CAPTCHA bypass, proxy rotation, verification evasion | Unsupported | |
| Account suppliers, MAC / MachineGuid changes, network resets | Unsupported | |
| Anti-cheat bypass, client injection, reading client memory | Unsupported | |
| Concurrent (parallel) startup | Unsupported | Sequential is safer for 403s and shared-settings serialization |
| New screens translated | Not done | Lab is English only |

## Benchmark procedure (real clients, explicit authorization)

This test has **not** been run: no accounts were used and no Roblox clients were launched.

1. Build and run AltHarbor. This needs a PC where locally built binaries can run (see Build status above).
2. Add the test accounts. Close other heavy apps. Note the Windows page-file setting.
3. Lab → Resources. Set the launch gate. Defaults: ≥ 3072 MB available, ≤ 90 % commit,
   ≤ 92 % CPU, ≤ 2000 page-ins/s, pause after 3 readings and resume after 3.
4. Lab → Benchmark. Pick at least 20 accounts in launch order and paste the target: a private
   server link, then separately a public place. Settle 60 s, measure 120 s, soak 30–60 min.
   Tick the authorization box. Start.
5. Stages run 1, 2, 4, 8, 12, 16, then 20. Each stage is one ordinary batch: sequential, 8 s
   apart, pressure-gated. Then settle, then measure. A stage is **unhealthy** when any of these happen:
   - a client is not in a game, or a client disconnected or exited;
   - available RAM drops below the floor;
   - commit goes above the limit;
   - average CPU goes above the limit;
   - average page-ins go above the limit;
   - manager loop lag goes above 1 s;
   - the gate is closed for more than 25 % of the window.

   An unhealthy stage stops the escalation. Only the clients that stage started are closed. The
   highest healthy count is then soaked.
6. The report is saved to `%LOCALAPPDATA%\AltHarbor\benchmarks\bench-<ms>.json` (the data
   folder, separate from any RoALT install). It holds startup peaks, sustained averages and maxima, page-ins,
   manager overhead, loop lag and the reasons for each stage.
7. Repeat once with the Performance tab's CPU cap or EcoQoS on and once with them off. That
   benchmarks their effect instead of assuming it.

A synthetic test does not show 20-client capability. Only a passing stage 20 plus a clean soak in
a saved report does.

## Known limitations

- The Rust is unverified. None of the code added here has been compiled or tested on this PC.
  Expect some compile fixes on first build.
- The signup page's field ids (`signup-username`, `signup-password`) and the logged-out home page
  as the signup form (`endpoints::SIGNUP_PAGE`) are assumptions about Roblox's current site. If
  they change, the user types the values. The password then has to be entered in the
  confirmation dialog.
- Roblox may reject a password at signup. The assistant can't detect which password was finally
  accepted, so it saves the one the user confirms.
- The Lab UI is English only. New TS bindings were written by hand to match the Rust types;
  regenerate them with `npm run bindings` once cargo runs.
- Page-ins/s is the paging signal. Hard-fault rates per process are not collected.
