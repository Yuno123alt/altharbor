// Home's shortcuts (src/features/dashboard/shortcuts.ts): pinned profiles by id, the last launch to
// review, and whether a batch is active. Pure: no React, no storage.
import assert from "node:assert/strict";
import { allSignedOut, batchActive, focusAfterUnpin, lastLaunch, livePins, parsePins, pinnedProfiles, togglePin } from "../src/features/dashboard/shortcuts.ts";

// Pins: what storage holds is checked, not trusted.
assert.deepEqual(parsePins(null), [], "nothing stored: no pins");
assert.deepEqual(parsePins("not json"), [], "unreadable: no pins");
assert.deepEqual(parsePins('{"a":1}'), [], "not a list: no pins");
assert.deepEqual(parsePins("[3, 3, -1, 0, 2.5, \"7\", 12]"), [3, 12], "only positive whole ids, each once, in order");
assert.deepEqual(togglePin([3, 12], 5), [3, 12, 5], "pinning adds at the end");
assert.deepEqual(togglePin([3, 12, 5], 12), [3, 5], "pinning again unpins");

const fav = (id, name) => ({ id, name, target: { kind: "place", placeId: 1818, launchData: null }, accountIds: [], inTray: false, sortOrder: id, lastUsedAt: null });
const favs = [fav(3, "Lantern Reef"), fav(5, "Night watch"), fav(12, "Gullwing Run")];
// A rename keeps the id, so the pin holds; the card shows the new name.
const renamed = favs.map((f) => (f.id === 5 ? { ...f, name: "Night watch (renamed)" } : f));
assert.deepEqual(pinnedProfiles([5, 3], renamed).map((f) => f.name), ["Night watch (renamed)", "Lantern Reef"], "pins by id, in pin order, under the new name");
// A deleted profile drops out, and its stale pin is pruned (ids are reused by storage, so it must not come back).
const deleted = favs.filter((f) => f.id !== 12);
assert.deepEqual(pinnedProfiles([12, 3], deleted).map((f) => f.id), [3], "a deleted profile's shortcut goes");
assert.deepEqual(livePins([12, 3], deleted), [3], "and its pin is pruned");
assert.deepEqual(livePins([3, 5], favs), [3, 5], "live pins stay as they are");

// The last launch: the launch on show (destination and every account), else the last account launched.
const acct = (id, status = "valid") => ({ id, userId: 9000 + id, username: `u${id}`, displayName: `U ${id}`, alias: "", status });
const accounts = [acct(1), acct(2, "invalid"), acct(4)];
const PLACE = { kind: "place", placeId: 1818, launchData: null };
const row = (accountId, account) => ({ accountId, account, stage: { kind: "inGame" } });
assert.deepEqual(
  lastLaunch({ target: PLACE, rows: [row(1, accounts[0]), row(2, accounts[1]), row(9, undefined)] }, 4, accounts),
  { target: PLACE, accountIds: [1, 2], missing: 1 },
  "the launch on show: its destination, its stored accounts (signed-out ones kept to show), the missing counted",
);
assert.deepEqual(lastLaunch({ target: null, rows: [row(1, accounts[0])] }, 4, accounts), { target: null, accountIds: [1], missing: 0 }, "a launch whose destination wasn't kept");
assert.deepEqual(lastLaunch(null, 4, accounts), { target: null, accountIds: [4], missing: 0 }, "after a restart only the last account is remembered: re-enter the destination");
assert.equal(lastLaunch(null, 77, accounts), null, "the last account is gone: no usable history, no shortcut");
assert.equal(lastLaunch(null, null, accounts), null, "never launched: no shortcut");
assert.equal(lastLaunch({ target: PLACE, rows: [row(9, undefined)] }, null, accounts), null, "every account of it gone and no account to fall back on: no shortcut");

// View active batch: only while a batch runs, paused or not; gone once it finishes or is cancelled.
assert.equal(batchActive(null), false);
assert.equal(batchActive({ kind: "batch", done: false }), true, "running or paused with accounts waiting");
assert.equal(batchActive({ kind: "batch", done: true }), false, "finished or cancelled");
assert.equal(batchActive({ kind: "local", done: false }), false, "a launch from this PC isn't a batch");

// Focus after unpinning on Home (the card goes): the next card's switch, else the previous one's, else the heading.
assert.equal(focusAfterUnpin([1, 12, 11], 12), 11, "a middle card: the next one");
assert.equal(focusAfterUnpin([1, 12, 11], 11), 12, "the last of several: the previous one");
assert.equal(focusAfterUnpin([1, 12, 11], 1), 12, "the first: the next one");
assert.equal(focusAfterUnpin([1], 1), "heading", "the only one: the heading");
assert.equal(focusAfterUnpin([1, 12], 7), "heading", "not among the pins: the heading");

// Home's "sign in again" only for accounts confirmed signed out: restored (not checked) accounts are not.
const st = (...xs) => xs.map((status) => ({ status }));
assert.equal(allSignedOut(st("unknown", "unknown")), false, "not checked only (a restore): not signed out");
assert.equal(allSignedOut(st("invalid", "challenged")), true, "signed out or needing a check: sign in again");
assert.equal(allSignedOut(st("invalid", "unknown")), false, "mixed signed out and not checked: not all signed out");
assert.equal(allSignedOut(st("invalid", "valid")), false, "one ready: not signed out");
assert.equal(allSignedOut([]), false, "no accounts: not signed out");

console.log("Home shortcut checks passed: pins by id, rename, delete and prune, last launch fallbacks, active batch, focus after unpin, signed-out wording.");
