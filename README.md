<div align="center">

<img src="docs/images/icon.png" alt="AltHarbor" width="120">

# AltHarbor

**Every Roblox alt, one click from any game.**<br>
A fast, local-only account manager and multi-client launcher for Windows.<br>
Your cookies stay encrypted on your PC. Nothing is sent anywhere except Roblox.

<sub>AltHarbor was inspired by RoALT.</sub>

![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4?style=for-the-badge&logo=windows&labelColor=1a1a1a)
![Tauri 2](https://img.shields.io/badge/Tauri-2-24c8db?style=flat-square&logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-2024-dea584?style=flat-square&logo=rust&logoColor=white)
![React 19](https://img.shields.io/badge/React-19-61dafb?style=flat-square&logo=react&logoColor=white)
![Telemetry: none](https://img.shields.io/badge/telemetry-none-2ea44f?style=flat-square)

<br>

[Features](#-features) &nbsp;·&nbsp;
[Install](#-install) &nbsp;·&nbsp;
[Quick start](#-quick-start) &nbsp;·&nbsp;
[Privacy](#-safety-and-privacy) &nbsp;·&nbsp;
[For developers](#-for-developers)

<br>

<img src="docs/images/sessions.webp" alt="AltHarbor's Sessions page: launches paused for low memory, with the reason, Open Performance and Cancel batch, beside four running clients" width="900">

<sub>Screenshots use fictional demo data: every account, game and number is invented.</sub>

</div>

<br>

## 💡 What is AltHarbor?

If you play Roblox on more than one account, you know the routine: sign out, sign in, find the game again,
and only ever one client open at a time. AltHarbor removes all of that.

- **Add each account once**, through Roblox's own sign-in page. AltHarbor keeps it signed in.
- **See every account at a glance**: online status, Robux, friends, whether the sign-in still works.
- **Paste any game link** and launch one account, or ten, into it. Even into the same server.
- **Run several Roblox windows side by side**, and let AltHarbor bring back any that crash or get kicked.

It runs entirely on your PC. There is no AltHarbor account and no tracking. Rolimons values (off by default) only
download Rolimons' public item list.

<table>
<tr>
<td width="50%"><img src="docs/images/accounts.webp" alt="Accounts: every account with its status, groups and a details panel"><br><sub><b>Accounts:</b> status, groups and details at a glance</sub></td>
<td width="50%"><img src="docs/images/play.webp" alt="Play: pick who plays, then where to, with a batch's progress per account"><br><sub><b>Play:</b> who plays, where, and each account's progress</sub></td>
</tr>
<tr>
<td><img src="docs/images/performance.webp" alt="Performance: presets, For this PC, and fine-tuning"><br><sub><b>Performance:</b> presets, For this PC and fine-tuning</sub></td>
<td><img src="docs/images/servers.webp" alt="Servers: a game's public servers by players, ping and FPS"><br><sub><b>Servers:</b> pick a server, send any accounts into it</sub></td>
</tr>
<tr>
<td><img src="docs/images/monitor.webp" alt="Monitor: CPU, memory, commit, GPU and I/O per client, with totals"><br><sub><b>Monitor:</b> what every client uses</sub></td>
<td><img src="docs/images/discord.webp" alt="Discord: rich presence, a webhook and which events it posts"><br><sub><b>Discord:</b> your status, and alerts in your own channel</sub></td>
</tr>
<tr>
<td><img src="docs/images/settings.webp" alt="Settings: launching and recovery options, with a search for any setting"><br><sub><b>Settings:</b> launching, recovery, and a search for any setting</sub></td>
<td><img src="docs/images/home-light.webp" alt="Overview in the light theme: four running clients"><br><sub><b>Light theme:</b> or dark, or follow Windows, with any accent</sub></td>
</tr>
</table>

<br>

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 🔐 Encrypted vault
Cookies are encrypted with **Windows DPAPI**, or with your own **master password** (Argon2id + AES-256-GCM)
with auto-lock and an optional **recovery code**. Reveal and copy sit behind **Windows Hello** or the master password.

</td>
<td width="50%" valign="top">

### 👥 Accounts at a glance
Avatars, live presence, Robux, the RAP of each account's limiteds, Plus, friends, followers and 2-step status. Groups, aliases, notes,
favourites, search and filters. Check sign-ins, one or all, in a click. Your **MAIN** account stays out of
select-all, so a batch never takes it by accident.

</td>
</tr>
<tr>
<td valign="top">

### 🚀 Launch anything
Paste a game link, place ID, job ID, private server or share link, a profile or `@username`:
AltHarbor works out what it is. Join a friend, or save a target as a favourite.

</td>
<td valign="top">

### 🪟 Multi-instance
Run several clients side by side. Launch a batch one after another, all into **the same server**
or spread over **different servers** (your own private ones, random or the closest), with live progress per account.

</td>
</tr>
<tr>
<td valign="top">

### 🔁 Auto-rejoin and restart
A disconnected client rejoins the same game on its own. Opt-in: crashed, frozen or memory-hungry
clients restart too. A crash breaker gives up on an account after too many tries.

</td>
<td valign="top">

### 🗺️ Server browser
Browse public servers by players or ping, see your private servers, and send any accounts into
the one you pick. **Details** shows a game's likes, visits, favourites, passes with prices and badges with how rare they are.

</td>
</tr>
<tr>
<td valign="top">

### 📈 Monitor
CPU, memory, disk/network and uptime per client, with sparklines and totals.

</td>
<td valign="top">

### 🎚️ Performance
Presets for how hard AltHarbor works your PC, and you see every change before it applies. **For this PC** watches
your running clients and suggests what to turn on. FPS cap, lowest graphics and graphics flags, per-client CPU
caps, core pinning and memory trims, and shareable performance profiles. The account you're playing stays free of limits.

</td>
</tr>
<tr>
<td valign="top">

### 🔔 Discord alerts
Crashes, disconnects, restarts and finished batches posted to **your own** webhook, kept encrypted
in the vault. Opt-in. Optional rich presence on your Discord profile.

</td>
<td valign="top">

### ⬆️ Roblox updates
Shows when Roblox is out of date and installs the update with Roblox's own installer, after checking
it is signed by Roblox Corporation. Optional auto-update when no client runs.

</td>
</tr>
<tr>
<td valign="top">

### 🖥️ Overview
Every running client as a live preview, even hidden ones, in cards you can drag and resize. Click a picture to
bring that client to the front; right-click to minimize, shrink, limit or close it. Browser-style **account tabs**
give each account its own game and options.

</td>
<td valign="top">

### 🛡️ Public networks
Windows calls some networks **Public** (café, hotel, school Wi-Fi). Turn off **Allow public networks** in Settings,
Security, and AltHarbor won't launch on them and a master-password vault locks there.

</td>
</tr>
<tr>
<td valign="top">

### 🪟 Harbor and Clear Glass
Open the menu to reach every page. Pick the **Harbor** look or the see-through **Clear Glass** one, dark or light, any
accent colour, your own background image, and motion you can turn down in Settings.

</td>
<td valign="top">

### 🌍 18 languages
English, Arabic (fully right to left), Bosnian, Chinese (Simplified), Filipino, French, German, Indonesian,
Japanese, Korean, Polish, Portuguese (Brazil), Russian, Spanish, Swedish, Thai, Turkish and Vietnamese.

</td>
</tr>
<tr>
<td valign="top">

### 📰 News
The Roblox DevForum's announcements and release notes, the Roblox Newsroom and Roblox client
updates, in one tab on Overview, with unread counts.

</td>
<td valign="top">

### 📤 Cookie export
Export the cookies of the accounts you pick to a `username:cookie` file, for a backup or another tool. It needs your
master password if you set one, and AltHarbor deletes the file after 10 minutes.

</td>
</tr>
</table>

<br>

## 📥 Install

Download `altharbor-<version>-windows-x64.exe` from the
[latest release](https://github.com/Yuno123alt/altharbor-releases/releases/latest) and run it. It is one file, with no
installer. Each build is signed, and AltHarbor checks that signature before it updates itself. You can also
[build it from source](#-build-from-source).

The file is not code-signed with a Windows certificate, so Windows may ask you to confirm before it runs.

| Requirement | |
|---|---|
| Windows | 10 (1809 or later) or 11, x64 |
| WebView2 Runtime | Built into Windows 11 |
| Roblox | Installed normally (AltHarbor can install or update it for you) |

Your accounts and settings live in `%LOCALAPPDATA%\AltHarbor`. **Settings → Data** opens that folder or moves it to
another folder or drive.

<br>

## 🏁 Quick start

<details open>
<summary><b>1. Add your first account</b></summary>
<br>

Press **Add account** (or `Ctrl+N`). A clean Roblox sign-in window opens: sign in as usual, including 2-step or
passkeys. AltHarbor keeps the sign-in, closes the window and throws its browser profile away. You can also paste a
`.ROBLOSECURITY` cookie; it is checked before it is saved.

</details>

<details>
<summary><b>2. (Optional) Set a master password</b></summary>
<br>

By default the vault is locked to your Windows account, so it opens silently. For extra protection, set a master
password in **Settings**. AltHarbor then asks for it on start and locks itself after you've been idle.

</details>

<details>
<summary><b>3. Launch a game</b></summary>
<br>

Go to **Play** (`Ctrl+3`), pick an account, paste a game link and press the big **Play** key (`Ctrl+Enter`).
Pick several accounts to launch a batch. Under **More options**, turn on **Same server** to put them all in one server.

</details>

<details>
<summary><b>4. Run several clients at once</b></summary>
<br>

**Multi-instance** is on by default (the switch is in **Settings → Launching**); start AltHarbor before Roblox. If
Roblox is already open, AltHarbor says so and offers **Close Roblox** or **Take over**. Every client AltHarbor starts
shows up on **Overview** (`Ctrl+1`), with its state, server and uptime.

</details>

<details>
<summary><b>5. Let it look after your clients</b></summary>
<br>

In **Settings → Launching**, turn on **Auto-rejoin** (and, if you like, **Auto-restart**). Open **Monitor**
(`Ctrl+6`) to see what each client uses.

</details>

<details>
<summary><b>⌨️ Keyboard shortcuts</b></summary>
<br>

| Keys | Action |
|---|---|
| `Ctrl+1` … `Ctrl+9` | Overview, Accounts, Play, Servers, Settings, Monitor, Discord, Debug, Performance |
| `Ctrl+N` | Add account |
| `Ctrl+F` | Search accounts |
| `Ctrl+Enter` | Play |
| `F5` | Refresh |
| `?` | List the shortcuts |

</details>

<br>

## 🔒 Safety and privacy

<table>
<tr>
<td width="50%" valign="top">

#### ✅ What AltHarbor does

- Talks **only** to `*.roblox.com` and `*.rbxcdn.com`, plus GitHub to look for AltHarbor updates (can be turned off), Rolimons' public item list (only with Rolimons values on), and your Discord webhook.
- Encrypts every cookie with **AES-256-GCM** under a key protected by **Windows DPAPI**, plus your master password if you set one.
- Encrypts the **whole database** too (SQLCipher, AES-256), with its own DPAPI-protected key: a copied database file can't be read on another PC or Windows account.
- Signs you in through **Roblox's own page**, in a throw-away browser profile.
- Installs Roblox updates **only** when the installer is signed by Roblox Corporation.
- Updates itself **only** when you click Update now, and only with an installer that carries AltHarbor's release signature.
- Redacts launch tickets from anything it reads in Roblox's logs.
- Keeps **Browse** on Roblox: no other site, no Create, no downloads, no pop-up windows. With **Lock purchases** on, Browse refuses Robux-spending requests before they leave your PC (in-game purchases happen in the Roblox client, which AltHarbor can't block).

</td>
<td width="50%" valign="top">

#### 🚫 What AltHarbor never does

- **Never** reads or writes the Roblox client's memory or files, with two exceptions for the clients it starts: Roblox's own settings file (`GlobalBasicSettings_13.xml`, only the frame-rate cap and graphics quality) and the FFlags in the version folder's `ClientSettings\ClientAppSettings.json` (the allowlisted rendering flags, plus any custom FFlags you add). Both are put back as they were once the client has read them.
- **Never** sends telemetry. There is no usage counter, and no AltHarbor account.
- **Never** writes cookies, tickets or launch arguments to its logs.
- **Never** changes Windows settings, except the opt-in bandwidth limit.
- **Never** contacts Discord's servers unless you paste a webhook. Rich presence goes only to the Discord app on your PC.
- **Never** contacts Rolimons unless you turn on **Rolimons values** (Settings > About). Then it downloads only Rolimons' public item list while counting limiteds, and sends no user ID, name or cookie.

</td>
</tr>
</table>

<details>
<summary><b>The details</b></summary>
<br>

- **Discord rich presence (on by default).** AltHarbor tells the Discord app on this PC, over its local pipe, the game's
  name and how many clients run. Discord shows that on your profile. Turn it off under **Settings → Show on Discord**.
- **Discord alerts (opt-in).** If you paste a webhook in the Discord tab, alerts go to that webhook on `discord.com`. The URL is
  kept encrypted in the vault, and messages name accounts by display name and username only, with mentions disabled.
  Nothing is sent while the vault is locked.
- **Roblox updates** come from Roblox only: the version from `clientsettingscdn.roblox.com`, the installer from
  `setup.rbxcdn.com`, run only when its signature checks out as Roblox Corporation's.
- **AltHarbor updates** are looked up on GitHub (`api.github.com`) when AltHarbor starts and every 6 hours, unless you
  turn the update check off in Settings. When you click Update now, the installer and its `.sig` are downloaded from
  GitHub's own download hosts, and the installer runs only if its ECDSA P-256 signature checks out against the public
  key built into AltHarbor. The signature covers the version too, so the release must be newer than the AltHarbor you
  run. It installs silently, and AltHarbor starts again. Roblox clients keep running through it.
- **Multi-instance** works by creating one named Windows object before Roblox starts. AltHarbor also holds Roblox's shared
  sign-in files while its clients run, so clients can't sign each other out.
- **Limits** go through Windows itself (job objects, priority, affinity). AltHarbor only ever opens a client with the
  narrow rights a change needs, never to read its memory.
- **Take over (on request)** closes the one "Roblox is already running" lock inside an open Roblox, so AltHarbor's clients
  can run next to it. It needs to copy that one handle (`PROCESS_DUP_HANDLE`) and never reads or writes the client's memory.
- **Anti-AFK (opt-in)** briefly brings a client to the front and presses F13 the way a keyboard does.
- **Window tools** (previews, hide, micro, tile) use ordinary Windows calls: Windows.Graphics.Capture for previews, and
  `ShowWindow`, `SetWindowPos`, `SetWindowLongPtr` and `SetLayeredWindowAttributes` for the rest.
- **Free resizing and hidden clients** use a low-level mouse hook and window-event hooks in AltHarbor's own process. They see
  where the mouse is and which window changes across the PC, and store and send nothing. A press only acts on the edge or
  title bar of a client AltHarbor started.
- **Bandwidth limit (opt-in)** adds a Windows QoS policy through an admin prompt, only when you click Apply. Windows drops it
  on restart. It is the only change AltHarbor makes to Windows.
- **Limiteds** are counted only when you press Count (or Count all on Overview): AltHarbor reads that account's inventory on
  `inventory.roblox.com` with the account's own cookie, one page a second, up to 5,000 items. What it holds is kept in
  the encrypted database until you count again.
- **Rolimons values (opt-in, off by default).** While counting, AltHarbor downloads Rolimons' public item list from
  `api.rolimons.com` (at most every 30 minutes) and keeps it in the database. Nothing about you or your accounts is
  sent. Rolimons isn't part of Roblox, and its terms don't allow automated access without its permission: turning this
  on is your call.

</details>

> [!IMPORTANT]
> Your `.ROBLOSECURITY` cookie is the key to your account. AltHarbor keeps it encrypted, but never share a cookie,
> a backup file or its password with anyone, including people who say they are helping you.

<br>

## ❓ FAQ

<details>
<summary><b>Is AltHarbor safe to use with my account?</b></summary>
<br>

AltHarbor signs in the same way the Roblox website does and never touches the Roblox client. Roblox has said that
multi-instance methods which don't modify the client are not affected by its modified-client enforcement, but it
doesn't officially support running several clients at once. Use AltHarbor only with accounts you own.

</details>

<details>
<summary><b>Multi-instance says Roblox is already running.</b></summary>
<br>

Roblox's tray app or an open client already holds the lock AltHarbor needs. Click **Close Roblox** when AltHarbor offers it, then
launch from AltHarbor. To keep that client open, click **Take over** instead.

</details>

<details>
<summary><b>An account shows "Cookie expired" or needs verification.</b></summary>
<br>

Roblox ended that sign-in, or wants a human check. Open the account on roblox.com from its menu and complete the
check, or remove it and add it again.

</details>

<details>
<summary><b>I forgot my master password.</b></summary>
<br>

If you made a **recovery code**, press **Forgot password?** on the unlock screen, enter the code and choose a new
password. The code works once and you get a new one. It's optional: make one when you set the password, or later in
**Settings**.

- A code file on the same PC opens the vault for anyone who finds it, so keep it on a USB stick, a phone or paper.
- It works only for the same Windows user on the same PC. After a Windows reinstall or on a new PC it won't help; an
  encrypted backup does.

Without a code the password can't be recovered: that is what makes it safe. Remove the data folder
(`%LOCALAPPDATA%\AltHarbor`) and add your accounts again, or import a backup whose password you know.

</details>

<details>
<summary><b>Does it work with Bloxstrap?</b></summary>
<br>

Yes. AltHarbor launches through the registered bootstrapper and follows its clients. It won't install Roblox updates over a
bootstrapper, since the bootstrapper keeps Roblox up to date itself. AltHarbor's graphics flags are skipped there, because a
bootstrapper writes its own.

</details>

<br>

---

<div align="center">

# 🔧 For developers

</div>

## 🧭 Architecture

AltHarbor is a [Tauri 2](https://tauri.app) app: a Rust backend that owns every secret, process and network call, and a
React UI that talks to it over typed IPC. The UI never sees a cookie unless you reveal one.

```mermaid
flowchart LR
    UI["React UI<br/>src/features/*"] -- "invoke / events<br/>(src/api.ts, ts-rs types)" --> CMD["commands/"]
    CMD --> VAULT["vault<br/>DPAPI · Argon2id · AES-GCM"]
    CMD --> API["roblox_api<br/>CSRF · rate limits · cookie rotation"]
    CMD --> LAUNCH["launcher<br/>target · uri · bulk · update"]
    CMD --> INST["instances<br/>tracker · limits · rejoin · metrics"]
    CMD --> DISC["discord<br/>webhook alerts"]
    VAULT --> DB[("SQLite")]
    LAUNCH --> API
    LAUNCH --> RBX["RobloxPlayerBeta.exe"]
    INST -- "PID + log file" --> RBX
    INST --> DISC
    API --> NET(("*.roblox.com"))
```

| Module | Role |
|---|---|
| [`vault/`](src-tauri/src/vault) | Envelope encryption: one random data key encrypts every secret (AES-256-GCM, row-bound AAD). The key is wrapped with DPAPI, or with an Argon2id key from the master password and then DPAPI. Windows Hello re-auth, password-protected backups. |
| [`roblox_api/`](src-tauri/src/roblox_api) | The one typed Roblox client. Every URL in `endpoints.rs`. CSRF from the real request's 403, per-route queues driven by `x-ratelimit-*`, rotated `.ROBLOSECURITY` saved atomically, three error-body shapes parsed. |
| [`launcher/`](src-tauri/src/launcher) | `target.rs` parses any pasted link locally; `uri.rs` builds the `roblox-player:` URI exactly like the website; `bulk/` runs batches and same-server; `client_settings.rs` the FPS cap and lowest graphics; `flags.rs` the rendering flags; `update.rs` + `authenticode.rs` install Roblox updates after `WinVerifyTrust`. |
| [`instances/`](src-tauri/src/instances) | `tracker` ties each client to its account by PID, start time and log file; `logwatch.rs` reads job IDs and disconnects; `rejoin.rs` and the crash breaker; `limits.rs` CPU caps, affinity, efficiency mode, trims; `metrics.rs`; `multi.rs` the singleton lock and take-over; `capture.rs` live previews; `window.rs` hidden clients, micro and tile; `resize.rs` free resizing; `qos.rs`; `afk/`. |
| [`discord.rs`](src-tauri/src/discord.rs) | Webhook alerts: host-checked URL, events coalesced every 2 s, `retry_after` honoured. |
| [`webview.rs`](src-tauri/src/webview.rs) | The sign-in window and the hardening every Roblox page gets: kept WebView2 profiles with the cookie put in before the first load and deleted after, navigation kept on Roblox. |
| [`browse.rs`](src-tauri/src/browse.rs) | Browse: roblox.com as a child webview inside the AltHarbor window, one account at a time; Play links handed to the launcher, the purchase lock, rotated cookies kept. |
| [`storage/`](src-tauri/src/storage) | SQLite through `rusqlite` with numbered migrations. Running clients live in memory only. |

<details>
<summary><b>How a launch works</b></summary>
<br>

1. Validate the account, then resolve a share link or universe with **that account's** cookie.
2. `GET auth.roblox.com/v1/client-assertion/`, then POST `authentication-ticket` with it, as the website does.
3. Build the `roblox-player:` URI with a fresh `browsertrackerid`, then start the client from the path in
   `HKCU\Software\ROBLOX Corporation\Environments\roblox-player`.
4. Record the PID and creation time and close the process handle at once.
5. Bind the client's `_Player_` log by that tracker ID, then read its job ID, user ID and disconnects. If Roblox
   relaunches itself during an update, the tracker re-binds through the log's `userid:`.

</details>

<details>
<summary><b>Process-handle rules</b></summary>
<br>

Every sample or change opens a short-lived handle checked against the client's start time, with only the right it
needs: `PROCESS_QUERY_LIMITED_INFORMATION` for metrics, `PROCESS_SET_QUOTA` for trims, `PROCESS_SET_INFORMATION` for
affinity and efficiency mode. Never `PROCESS_VM_READ`; `PROCESS_DUP_HANDLE` only for a take-over you start. Only the
CPU-cap job handle is kept.

</details>

<br>

## 🧱 Tech stack

| Layer | Tools |
|---|---|
| Shell | Tauri 2, WebView2 |
| Backend | Rust (edition 2024), tokio, reqwest (rustls), rusqlite + rusqlite_migration, `windows` |
| Crypto | aes-gcm, argon2, zeroize, Windows DPAPI and Windows Hello |
| Frontend | React 19, TypeScript, Vite, Tailwind CSS 4, TanStack Query 5 |
| IPC types | [ts-rs](https://github.com/Aleph-Alpha/ts-rs): Rust types exported to `src/bindings/` |

<br>

## 🔨 Build from source

**Needs:** Node.js 24 and Rust (stable, with the Visual Studio Build Tools' C++ workload). [BUILD.md](BUILD.md) has the
full steps, including building on GitHub Actions.

```powershell
git clone https://github.com/Yuno123alt/altharbor.git
cd altharbor
npm ci
npm run tauri dev        # run the app with hot reload
```

| Command | What it does |
|---|---|
| `npm run tauri dev` | Runs the full app. |
| `npm run dev` | Runs the UI alone in a browser, against a built-in mock of the backend (`src/dev/mockIpc.ts`). |
| `npm run build` | Type-checks and builds the UI into `dist/`. |
| `npm run bindings` | Regenerates the TypeScript types in `src/bindings/` from the Rust types. Run it after changing a `#[ts(export)]` type. |

> [!TIP]
> To run a build without touching your real accounts, point the test-run data folder override at a scratch folder
> (the variable is documented in `src-tauri/src/main.rs`).

<br>

## 📁 Project layout

```text
├─ src/                    React UI
│  ├─ App.tsx              root: vault, title bar, events
│  ├─ app/                 shell, navigation, theme, live activities, app menu
│  ├─ api.ts               one typed wrapper per backend command
│  ├─ bindings/            ts-rs generated types (committed)
│  ├─ dev/                 mock backend for `npm run dev`, and the ?gallery of every primitive
│  ├─ styles/              tokens and layered CSS
│  ├─ ui/                  shared components and motion
│  └─ features/            dashboard · news · accounts · launch · servers · performance · monitor · discord · debug · settings · splash · vault
├─ src-tauri/              Rust backend
│  ├─ src/                 main.rs, commands/, model/, vault/, roblox_api/, launcher/, instances/, storage/,
│  │                       discord.rs, webview.rs, tray.rs, error.rs
│  └─ tauri.conf.json
├─ scripts/                build, i18n check, release tooling
├─ docs/                   images/ · research/fixtures/ (recorded Roblox responses the tests read, no real cookies)
└─ .github/workflows/      build.yml
```

<br>

## 🧪 Testing

```powershell
npm run typecheck                              # TypeScript
cd src-tauri
cargo test --locked                            # Rust unit tests
cargo clippy --all-targets --locked -- -D warnings
```

The Rust tests cover link parsing, URI building (byte-for-byte against the website's output), vault and backup
round-trips, and response parsing from recorded fixtures. They never use real cookies.

<br>

## 🤝 Contributing

Bug reports, ideas and pull requests are welcome.

1. Open an [issue](https://github.com/Yuno123alt/altharbor/issues) first for anything big.
2. Keep changes small and focused, and match the surrounding code.
3. Run the [tests](#-testing) and `npm run bindings` if you changed a shared type.
4. Never commit a real cookie, ticket or webhook, including in fixtures or screenshots.

<br>

## ⚖️ License

[MIT](LICENSE). See [NOTICE](NOTICE.md) before you fork or reuse it.

<br>

## 📜 Disclaimer

AltHarbor is an independent project, not affiliated with or endorsed by Roblox Corporation. Use it only
with accounts you own. Roblox doesn't officially support running several clients at once and may
change how its client behaves at any time.
