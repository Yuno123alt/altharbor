// What Sessions shows about the running clients (src/features/harbor/sessionsState.ts).
import assert from "node:assert/strict";
import { countShown, sessionsState } from "../src/features/harbor/sessionsState.ts";
import { gateActivity } from "../src/features/harbor/activity.ts";

const s = (hasData, isError, running = 0) => sessionsState({ hasData, isError, running });

// Nothing read yet: loading, never "No clients running", and no count.
assert.equal(s(false, false), "loading");
assert.equal(countShown("loading", 0), null, "no 0 before the list is known");

// The first read failed: an error with Try again, still no count.
assert.equal(s(false, true), "failed");
assert.equal(countShown("failed", 0), null);

// Read and empty: "No clients running", count 0.
assert.equal(s(true, false, 0), "empty");
assert.equal(countShown("empty", 0), 0);

// Read with clients: the list and its count.
assert.equal(s(true, false, 3), "list");
assert.equal(countShown("list", 3), 3);

// A refresh failed after a read: the last list stays (stale), whether it had clients or none.
assert.equal(s(true, true, 2), "stale");
assert.equal(s(true, true, 0), "stale", "an earlier empty read that can't refresh is not reported as empty");
assert.equal(countShown("stale", 2), 2, "the last known count, shown with the stale notice");

// The activity log's launch-gate entries (src/features/harbor/activity.ts): one per pause, not one per reading.
const COMMIT = (pct, used) => `Commit charge at ${pct} % of the limit (${used} of 34393 MB; launches wait above 90 %).`;
const RAM = (mb) => `Only ${mb} MB of memory available (launches wait below 3072 MB).`;
assert.deepEqual(gateActivity(null, COMMIT(96, 33012)), { kind: "paused", detail: COMMIT(96, 33012) }, "a pause starts");
assert.equal(gateActivity(COMMIT(96, 33012), COMMIT(96, 33047)), null, "the same reason with new figures is the same pause");
assert.equal(gateActivity(COMMIT(96, 33047), COMMIT(97, 33390)), null, "a moving percentage is the same pause too");
assert.deepEqual(gateActivity(COMMIT(97, 33390), RAM(2900)), { kind: "paused", detail: RAM(2900) }, "a different reason is logged");
assert.deepEqual(gateActivity(RAM(2900), null), { kind: "resumed" }, "the pause clearing is logged");
assert.equal(gateActivity(null, null), null, "no pause, nothing to log");
// A whole episode of readings two seconds apart adds three entries: paused, reason changed, resumed.
const readings = [null, COMMIT(96, 33012), COMMIT(96, 33047), COMMIT(97, 33390), COMMIT(96, 33101), RAM(2900), RAM(2850), null, null];
const logged = readings.slice(1).map((g, i) => gateActivity(readings[i], g)).filter(Boolean).map((e) => e.kind);
assert.deepEqual(logged, ["paused", "paused", "resumed"]);

// Sessions recovery (src/features/harbor/recovery.ts): one next action per failure, the failed-only review, the report.
const { nextAction, failedReview, diagnosticReport } = await import("../src/features/harbor/recovery.ts");
const acct = (id, status = "valid") => ({ id, userId: 9100 + id, username: `planted_user${id}`, displayName: `Planted Display ${id}`, alias: `Planted Alias ${id}`, status });
const row = (accountId, stage, account) => ({ accountId, userId: 9100 + accountId, account, stage, instanceId: null, job: null });
const FAILED = (message) => ({ kind: "failed", message });
assert.deepEqual(nextAction(row(1, FAILED("x"), acct(1, "invalid"))), { kind: "account", accountId: 1 }, "signed out: check that account");
assert.deepEqual(nextAction(row(2, FAILED("x"), acct(2, "challenged"))), { kind: "account", accountId: 2 }, "asked to verify: check that account");
assert.deepEqual(nextAction(row(3, FAILED("x"), acct(3, "unknown"))), { kind: "account", accountId: 3 }, "never checked: check that account");
assert.deepEqual(nextAction(row(4, FAILED("x"), undefined)), { kind: "missing" }, "no longer stored (or its id reused)");
assert.deepEqual(nextAction(row(5, FAILED("x"), acct(5))), { kind: "diagnostic" }, "an unknown failure: the reason and a diagnostic report");
for (const kind of ["queued", "ticket", "starting", "joining", "inGame", "done", "cancelled"]) assert.equal(nextAction(row(6, { kind }, acct(6))), null, `${kind}: no recovery action`);

const PLACE = { kind: "place", placeId: 1818, launchData: null };
const mixed = [row(1, { kind: "inGame" }, acct(1)), row(2, { kind: "queued" }, acct(2)), row(3, { kind: "cancelled" }, acct(3)), row(4, FAILED("Signed out"), acct(4, "invalid")), row(5, FAILED("Gone"), undefined), row(6, FAILED("Odd"), acct(6))];
assert.deepEqual(failedReview(PLACE, mixed), { target: PLACE, accountIds: [4, 6], missing: 1 }, "only failed accounts; a missing one counted, never picked by id");
assert.deepEqual(failedReview(null, mixed), { target: null, accountIds: [4, 6], missing: 1 }, "no destination kept: said so, not guessed");

const LINK = { kind: "privateLink", placeId: 6201457734, linkCode: "48213977405126993018241" };
const report = diagnosticReport({ kind: "batch", target: LINK, rows: mixed, done: false, stopped: "Stopped early", note: "Launches paused before Planted Display 2", gate: "CPU at 97 % (launches wait above 90 %)." });
for (const secret of ["planted_user", "Planted Display", "Planted Alias", "48213977405126993018241", "9104", "9106"]) {
  // The note is the backend's own text and goes through the same masking as everything else; it alone may name someone.
  const outsideNote = report.split("\n").filter((l) => !l.startsWith("Note:")).join("\n");
  assert.ok(!outsideNote.includes(secret), `the report itself never adds ${secret}`);
}
assert.match(report, /private server in place 6201457734 \(link withheld\)/, "the destination kind and place, never its code");
assert.match(report, /^Paused: CPU at 97 %/m, "a pause says what holds the queue");
const lines = report.split("\n");
const at = (n) => lines.find((l) => l.startsWith(`Account ${n}:`));
assert.equal(at(1), "Account 1: in game");
assert.equal(at(2), "Account 2: waiting (queued)");
assert.equal(at(3), "Account 3: cancelled, never started");
assert.equal(at(4), "Account 4: failed, account status invalid");
assert.equal(at(5), "Account 5: failed, account no longer stored");
assert.equal(at(6), "Account 6: failed, account status valid");
assert.ok(lines.includes("  Reason: Odd") && lines.includes("  Reason: Signed out"), "each failure keeps its reason, on its own line");
assert.match(report, /^Accounts: 6 \(in game 1, waiting 1, cancelled 1, failed 3\)$/m);
assert.match(diagnosticReport({ kind: "local", target: null, rows: [], done: true, stopped: null, note: null, gate: null }), /^Destination: not kept$/m);
assert.match(diagnosticReport({ kind: "local", target: { kind: "followUser", userId: 424242 }, rows: [], done: true, stopped: null, note: null, gate: null }), /^Destination: following a player$/m);
assert.ok(!diagnosticReport({ kind: "local", target: { kind: "followUser", userId: 424242 }, rows: [], done: true, stopped: null, note: null, gate: null }).includes("424242"), "a followed player's id is left out");
assert.ok(!diagnosticReport({ kind: "local", target: { kind: "shareLinkV2", code: "PLANTEDshare" }, rows: [], done: true, stopped: null, note: null, gate: null }).includes("PLANTEDshare"));
assert.ok(!diagnosticReport({ kind: "local", target: { kind: "privateAccess", placeId: 5, accessCode: "3f2a9c1e-7b4d-4e8a-9c21-5d6e7f8a9b0c" }, rows: [], done: true, stopped: null, note: null, gate: null }).includes("3f2a9c1e"));

console.log("Sessions state checks passed: loading, first-read failure, empty, list, failed refresh, gate activity, recovery actions, failed review, report.");
