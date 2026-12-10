// What's New: AltHarbor's release notes, bundled with the app (nothing is fetched), and which of them
// this PC has yet to see. Kept free of React and the DOM so scripts/test-whatsnew.mjs can run it.
// The notes are English, like a changelog; the panel's own labels are translated (whatsNew.*).

/** How a change reads in the panel: its own heading, icon and order (added first). */
export const CHANGE_KINDS = ["added", "improved", "fixed", "removed"] as const;
export type ChangeKind = (typeof CHANGE_KINDS)[number];
export type ReleaseNote = { version: string; date: string; changes: { kind: ChangeKind; text: string }[] };

/** The bugs a release fixes: from 0.2.3 on, each Fixed entry is one confirmed bug (the panel's count). */
export const fixedCount = (n: ReleaseNote) => n.changes.filter((c) => c.kind === "fixed").length;

/** Newest first. Every change describes something this version actually does. */
export const NOTES: ReleaseNote[] = [
  {
    version: "0.2.11",
    date: "2026-12-09",
    changes: [
      { kind: "added", text: "Quick tour: four short steps for a new install (add an account, pick a game, press Play, watch your clients). Skip it any time; open it again from the AltHarbor menu." },
      { kind: "improved", text: "Backups are saved as .altharbor files. Backups saved as .roalt still open." },
      { kind: "improved", text: "Settings > About shows the releases page button together with the license line." },
    ],
  },
  {
    version: "0.2.10",
    date: "2026-12-09",
    changes: [
      { kind: "improved", text: "Updates no longer need a token. AltHarbor checks the releases page directly; a token you saved earlier still works." },
      { kind: "removed", text: "The Join Discord button on the Discord activity (rich presence) was removed. It linked to another project's server." },
    ],
  },
  {
    version: "0.2.9",
    date: "2026-12-08",
    changes: [
      { kind: "improved", text: "Truncated account names, group chips and menu items show their full text on hover." },
      { kind: "improved", text: "When both resource pressure and the Startup delay hold an auto-rejoin, it names the resource pressure first, like Play, batches and moves do." },
      { kind: "fixed", text: "Moving a running account to another game no longer closes its client while Roblox's installer or an AltHarbor update is running. The move is refused first and the client stays open." },
      { kind: "fixed", text: "A queue of launches (Play, Play with N) no longer stops at the first bad input, dead share link or busy account: only that launch fails and the rest go on. It still stops when AltHarbor itself refuses to launch, such as for Stop all, a batch or rejoin under way, an install or update hold, or resource pressure." },
      { kind: "fixed", text: "The place field no longer reads a game link from another site, such as notroblox.com/games/5. It takes digits or a game link on roblox.com." },
      { kind: "fixed", text: "In a narrow window the status bar wraps instead of cutting off Available and the version." },
    ],
  },
  {
    version: "0.2.8",
    date: "2026-12-07",
    changes: [
      { kind: "improved", text: "The settings and messages added in the last releases (automatic update installs, Hide usernames, Startup delay, Roblox status, Pin to top, account checks) are now translated into every language." },
      { kind: "fixed", text: "Hide usernames no longer shows or copies a real username in an account's details or in the \"added\" message." },
      { kind: "fixed", text: "A backup now keeps which accounts are pinned, and a restore brings the pins back." },
      { kind: "fixed", text: "Signing an account in again restarts its cookie's age. A cookie that passed a check in the last 7 days is no longer flagged as old, and a ban end date with a timezone or odd text is read correctly." },
      { kind: "fixed", text: "One account whose cookie can't be read no longer stops the others from being checked. Dragging an account can no longer pass pinned accounts." },
    ],
  },
  {
    version: "0.2.7",
    date: "2026-12-07",
    changes: [
      { kind: "added", text: "Hide usernames (Settings > Appearance) shows Alt 1, Alt 2 and so on instead of usernames and display names, for streams and screenshots. Aliases you set stay." },
      { kind: "added", text: "Startup delay (Settings > Launching) holds AltHarbor's own launches (batches, auto-rejoin, auto-restart) for 2 to 30 minutes after Windows starts. A launch you start yourself is never held." },
      { kind: "added", text: "Pin to top in an account's menu lists it after MAIN and before the rest of its group." },
      { kind: "added", text: "Check Roblox status in Settings > About shows whether Roblox is up and which parts have problems." },
      { kind: "added", text: "Checking an account now also looks for a ban and shows its reason and end date, and warns when a cookie is 30 days old. Automatic account check (Settings > Launching, off by default) repeats this every 6 to 48 hours." },
    ],
  },
  {
    version: "0.2.6",
    date: "2026-12-07",
    changes: [
      { kind: "added", text: "AltHarbor can install its own updates. With Check for AltHarbor updates and Install AltHarbor updates automatically on (the default for new profiles), a verified download waits as Update ready, and your next Quit installs it. Nothing installs while Roblox, a launch or a sign-up is running." },
    ],
  },
  {
    version: "0.2.5",
    date: "2026-12-06",
    changes: [
      { kind: "fixed", text: "The updater leaves old update files alone when it can't verify the cleanup folder." },
    ],
  },
  {
    version: "0.2.4",
    date: "2026-11-28",
    changes: [
      { kind: "fixed", text: "Saving a backup, diagnostics or a recovery code no longer deletes another file in that folder whose name is the saved file's name plus .tmp, and saving over an existing file keeps that file's permissions." },
      { kind: "fixed", text: "Play no longer lists an account as already in a private server after its client has teleported to another place. It shows as running elsewhere." },
      { kind: "fixed", text: "When launch profiles can't be read, Launch profiles shows the error and Try again instead of saying you have none. If a later refresh fails, the profiles already shown stay on screen." },
      { kind: "fixed", text: "The copied launch report no longer counts an account that disconnected with permission as in game. It is counted on its own." },
    ],
  },
  {
    version: "0.2.3",
    date: "2026-11-27",
    changes: [
      { kind: "fixed", text: "A background picture chosen under Appearance now shows behind the window, in Harbor and in Clear Glass. Before, the window stayed plain." },
      { kind: "fixed", text: "Copy diagnostics stays readable when an account has a short name or alias. Before, the masking hid those letters inside every word." },
      { kind: "fixed", text: "After an update, AltHarbor deletes update downloads it can no longer install, instead of keeping them on disk." },
      { kind: "fixed", text: "Accounts restored from a backup are checked the next time you open Accounts, so they can launch again without restarting AltHarbor." },
      { kind: "fixed", text: "Restoring a backup from another PC no longer moves MAIN away from this PC's MAIN account." },
      { kind: "fixed", text: "A launch batch you cancel while it waits for resources no longer keeps saying that launches are paused, in Sessions or in the copied report." },
      { kind: "fixed", text: "After you delete a launch profile, a Home account tab that used it no longer marks a newly saved profile as its own." },
    ],
  },
  {
    version: "0.2.2",
    date: "2026-11-26",
    changes: [
      { kind: "added", text: "In Play’s review, a signed-out account has Sign in again, which opens that account in Accounts. Accounts that are not checked yet or need a check keep their status. Nothing launches." },
      { kind: "improved", text: "Performance names the limit that is holding launches, with its current reading and the limit you set, and a link to change it. When launches can go on, it says so." },
      { kind: "improved", text: "Removing an account lists the launch profiles that lose it, and which of them keep only their destination." },
      { kind: "improved", text: "Play now says launch profile when you save or edit one, matching the Launch profiles page." },
      { kind: "fixed", text: "Clear Glass panels no longer flicker or jump as you move the pointer, and clicking near either edge of the Menu button opens the menu reliably." },
      { kind: "removed", text: "The staged benchmark card on Performance. The benchmark is still in Lab." },
    ],
  },
  {
    version: "0.2.1",
    date: "2026-11-24",
    changes: [
      { kind: "fixed", text: "What’s New now shows November 24, 2026 as the release date for AltHarbor 0.2.0." },
    ],
  },
  {
    version: "0.2.0",
    date: "2026-11-24",
    changes: [
      { kind: "added", text: "Clear Glass: an optional translucent look with clear, rimmed panels and controls that tilt gently under the pointer. Choose Harbor or Clear Glass under Appearance in the menu. With reduced motion, nothing tilts; with reduced transparency or a high-contrast theme, surfaces stay solid." },
      { kind: "added", text: "Launch profiles: your favourites, each with its destination and the accounts it picks, in one list. Choosing a profile opens Play for review, showing which accounts will launch, which are already there and which need attention. Nothing launches until you press Play." },
      { kind: "added", text: "Home shortcuts: pin launch profiles to Home, review your last launch, or go to a batch that is still running. Shortcuts open Play or Sessions for review and never start, move or cancel a launch." },
      { kind: "improved", text: "Sessions recovery: after a launch, each failed account shows one next step. Review failed accounts opens Play with only those accounts, and Copy diagnostic report shows the masked text before anything is copied." },
      { kind: "improved", text: "Diagnostic reports and copied Debug text also hide any line that mentions a token." },
    ],
  },
  {
    version: "0.1.6",
    date: "2026-11-19",
    changes: [
      { kind: "added", text: "Before a launch, Play shows which of the selected accounts will launch, which are already there, and why any others are skipped, with the fix for each. Sessions shows the launch's progress and its queue, and keeps failed accounts there with the reason." },
      { kind: "improved", text: "Safer backups: AltHarbor refuses a backup file that asks for far more decryption work than it ever writes, and stops an export, naming the account, if a saved sign-in can't be read on this PC, instead of writing an incomplete file." },
      { kind: "improved", text: "The Sessions activity log separates timestamps from messages in the text exposed to screen readers." },
      { kind: "fixed", text: "Add account keeps a new sign-in you paste while the previous account is still being added." },
      { kind: "fixed", text: "Sessions no longer repeats the same launch pause on every memory reading: one entry when launches pause, another only if the reason changes, and one when they resume." },
      { kind: "fixed", text: "After a display scaling change, AltHarbor's window opens fully on the screen, with its title bar in reach." },
    ],
  },
  {
    version: "0.1.5",
    date: "2026-11-18",
    changes: [
      { kind: "improved", text: "Privacy in logs and reports: logs, copied Debug text, crash notes and diagnostic reports now hide GitHub tokens, recovery codes, email addresses, your Windows user folder, Roblox user IDs and your account names (in any capitalisation) before anything is saved, shown or copied." },
      { kind: "improved", text: "Safer cookie export: a clearer warning, in every language, that anyone with the file can sign in as those accounts, and that copies, backups or synced versions can outlive AltHarbor's 10-minute clean-up." },
      { kind: "improved", text: "Cookie export file protection: the file is readable only by your Windows account from the moment it's created. AltHarbor won't write it to a drive that can't restrict access, and never overwrites an existing export with the same name." },
      { kind: "fixed", text: "The AltHarbor program file no longer contains the Windows user name and folder of the PC it was built on." },
      { kind: "fixed", text: "Error and crash messages no longer save sensitive text unmasked, including fatal errors, crash handling and Debug's Copy shown." },
    ],
  },
  {
    version: "0.1.4",
    date: "2026-11-17",
    changes: [
      { kind: "added", text: "Accounts: a Need attention filter for accounts that are signed out or asked to verify. Where Play can't run, the row offers the fix: Sign in again, or Check sign-in." },
      { kind: "improved", text: "A quieter look across Accounts, Settings, the Menu, Sessions, Performance, AFK, Signup and the update dialog. Settings lists its areas at the side and shows an available update at the top." },
      { kind: "improved", text: "Sessions says when it is loading, when it couldn't read the running clients (with Try again), and when a refresh failed. It keeps the last list, but blanks usage and turns off its actions until a refresh works." },
      { kind: "improved", text: "A client that Stop all or Close Roblox couldn't close is reported as an error and stays followed, but is not auto-rejoined for that stop. Your auto-rejoin setting is unchanged." },
      { kind: "fixed", text: "Cancel works on a stalled update download, and a download that receives nothing for 60 seconds is given up." },
      { kind: "fixed", text: "Closing the window or quitting no longer drops an open or unsaved signup." },
      { kind: "fixed", text: "Launches: a launch through a bootstrapper holds off installing an update and moving the data folder; Stop all ends a launch's waits at once; auto-rejoin waits behind a launch you started; Close also reaches a client Roblox is restarting for its own update." },
      { kind: "fixed", text: "A backup import adds a favourite named twice only once; resource limits come off clients that have closed; Delete now reports a cookie export Windows refused to delete; the recovery code leaves the screen as soon as the vault locks." },
      { kind: "fixed", text: "A test copy started with its own data folder keeps its update files there too, and never uses an installed copy's update token or files." },
    ],
  },
  {
    version: "0.1.3",
    date: "2026-11-15",
    changes: [
      { kind: "improved", text: "After an update has finished and AltHarbor has started properly, older update recovery files are removed. The most recent recovery copy is kept, and nothing is removed while an update is unfinished or has failed." },
    ],
  },
  {
    version: "0.1.2",
    date: "2026-11-15",
    changes: [
      { kind: "improved", text: "Check now opens the update dialog straight away when a newer version is available, and says so when AltHarbor is up to date or the check fails." },
      { kind: "improved", text: "When AltHarbor's own check finds a new version, it offers it in the update dialog once you're signed in, never over another window or while you're typing. Later keeps that version from being offered again for 24 hours; the status bar still shows it." },
      { kind: "improved", text: "A release without notes says so in the update dialog." },
      { kind: "fixed", text: "A background check no longer resets an update you've already downloaded, or replaces the offer you're reading with a checking or error message." },
      { kind: "fixed", text: "Check now no longer fails when AltHarbor is already checking; it waits for that check's result." },
      { kind: "fixed", text: "The update dialog's buttons wrap in very narrow windows." },
    ],
  },
  {
    version: "0.1.1",
    date: "2026-11-15",
    changes: [
      { kind: "added", text: "Private updates: AltHarbor checks its own private release channel and verifies each release's signature. Nothing downloads or installs until you click, and it waits for you to close Roblox clients instead of closing them." },
      { kind: "added", text: "If an updated version doesn't start properly, AltHarbor puts the previous version and its database back and starts it again." },
      { kind: "improved", text: "The update dialog reads download progress out to screen readers and works with the keyboard alone." },
      { kind: "removed", text: "The inherited update channel: its releases never install over AltHarbor." },
    ],
  },
  {
    version: "0.1.0",
    date: "2026-11-10",
    changes: [
      { kind: "added", text: "Resources in Tools → Lab: available memory, commit charge against the commit limit, CPU, hard page-ins, and AltHarbor's own and its WebView2 usage, each shown separately from Roblox." },
      { kind: "added", text: "Launch pause: batch launches and auto-rejoins wait while memory, commit charge, CPU or paging stays over your limits, say why, and resume once readings are back under them." },
      { kind: "added", text: "Capacity estimate from the clients you actually run. It is an estimate, not a guarantee, and needs at least one running client." },
      { kind: "added", text: "Signup assistant: opens Roblox's own signup page with a suggested username and a generated password. You complete the captcha and any verification; nothing is saved until you confirm the account Roblox signed in." },
      { kind: "added", text: "Staged benchmark with real clients (1, 2, 4, 8, 12, 16, 20). It runs only with your go-ahead and makes no capacity claim it hasn't measured." },
      { kind: "added", text: "These release notes: shown once after an update, and again on request." },
      { kind: "improved", text: "Stored passwords are encrypted in the vault, need the same re-authentication as a cookie to reveal or copy, and travel in encrypted backups." },
      { kind: "improved", text: "Privacy: AltHarbor never contacts the upstream usage counter or update channel. Discord presence is off by default." },
      { kind: "improved", text: "Motion follows Windows' animation setting by default (Settings → Appearance → Motion)." },
      { kind: "fixed", text: "A launch pause is logged when it starts and when it ends, not every 2 seconds while it lasts." },
      { kind: "fixed", text: "The start-up screen shows AltHarbor's name and logo." },
      { kind: "removed", text: "The fixed 5-second start-up wait: the start-up screen leaves as soon as AltHarbor has loaded." },
    ],
  },
];

/** Where the acknowledged version is kept (this PC's WebView profile, so it outlives restarts). */
export const SEEN_KEY = "altharbor.whatsNew.seen";

/** Compares dotted versions numerically ("0.10.0" > "0.9.1"); a pre-release tag sorts before its release. */
export function compareVersions(a: string, b: string): number {
  const split = (v: string) => {
    const [core, pre = ""] = v.trim().replace(/^v/, "").split("-", 2);
    return { nums: core.split(".").map((n) => Number.parseInt(n, 10) || 0), pre };
  };
  const x = split(a);
  const y = split(b);
  for (let i = 0; i < Math.max(x.nums.length, y.nums.length); i++) {
    const d = (x.nums[i] ?? 0) - (y.nums[i] ?? 0);
    if (d) return Math.sign(d);
  }
  if (x.pre === y.pre) return 0;
  if (!x.pre) return 1;
  if (!y.pre) return -1;
  return x.pre < y.pre ? -1 : 1;
}

/** The notes to show now, newest first. First installation (nothing seen): only the running version's.
 * After an update: every version newer than the one acknowledged, up to the running one. Already
 * acknowledged (or seen newer, after a downgrade): none. */
export function pendingNotes(notes: ReleaseNote[], seen: string | null, current: string): ReleaseNote[] {
  if (seen === null) return notes.filter((n) => compareVersions(n.version, current) === 0);
  if (compareVersions(seen, current) >= 0) return [];
  return notes.filter((n) => compareVersions(n.version, seen) > 0 && compareVersions(n.version, current) <= 0);
}

/** The notes for the running version (and older), for reopening from Settings. */
export const notesUpTo = (notes: ReleaseNote[], current: string) => notes.filter((n) => compareVersions(n.version, current) <= 0);

/** Minimal storage, so tests can pass a Map-backed one. Any failure reads as "nothing seen". */
export type Store = { getItem(k: string): string | null; setItem(k: string, v: string): void };
export function readSeen(store: Store | undefined): string | null {
  try {
    return store?.getItem(SEEN_KEY) ?? null;
  } catch {
    return null;
  }
}
export function acknowledge(store: Store | undefined, version: string) {
  try {
    store?.setItem(SEEN_KEY, version);
  } catch {
    // No storage: the notes show again next start, which is the safe side.
  }
}
