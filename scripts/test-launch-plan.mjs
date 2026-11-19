// Who a launch would start (src/features/launch/plan.ts), with fictional accounts and clients.
import assert from "node:assert/strict";
import { isThere, planKey, planLaunch } from "../src/features/launch/plan.ts";

const acc = (id, status = "valid") => ({ id, status, alias: `acc${id}`, username: `fixture_${id}`, displayName: `Fixture ${id}` });
const inst = (accountId, placeId, jobId, state = "inGame", target = { kind: "place", placeId, launchData: null }) => ({ id: `i${accountId}`, accountId, placeId, jobId, state, target });
const REEF = 6201457734;
const RUN = 6388120915;
const accounts = [acc(1), acc(2), acc(3), acc(4, "invalid"), acc(5, "challenged"), acc(6, "unknown"), acc(7)];
const live = [inst(1, REEF, "job-a"), inst(3, RUN, "job-c"), inst(7, REEF, "job-b", "exited")];
const ids = (list) => list.map((x) => (x.account ?? x).id);

// A place: anyone live in it is already there; live elsewhere is running; not signed in is skipped.
const place = { kind: "place", placeId: REEF, launchData: null };
let p = planLaunch(accounts, [1, 2, 3, 4, 5, 6, 7], live, place);
assert.deepEqual(ids(p.selected), [1, 2, 3, 4, 5, 6, 7]);
assert.deepEqual(ids(p.eligible), [2, 7], "an exited client is not live");
assert.deepEqual(ids(p.already), [1]);
assert.deepEqual(ids(p.running), [3]);
assert.equal(p.running[0].placeId, RUN);
assert.deepEqual(p.skipped.map((s) => [s.account.id, s.status]), [[4, "invalid"], [5, "challenged"], [6, "unknown"]]);
// The counts always add up.
assert.equal(p.selected.length, p.eligible.length + p.already.length + p.running.length + p.skipped.length);

// A named server must match exactly: the same game on another server is "running", not "already there".
const server = { kind: "server", placeId: REEF, jobId: "job-a" };
p = planLaunch(accounts, [1, 2], [inst(1, REEF, "job-a"), inst(2, REEF, "job-z")], server);
assert.deepEqual(ids(p.already), [1]);
assert.deepEqual(ids(p.running), [2]);
assert.deepEqual(ids(p.eligible), []);

// Private servers match their own code only; looked-up targets never count as already there.
const link = { kind: "privateLink", placeId: REEF, linkCode: "111" };
assert.equal(isThere(inst(1, REEF, "j", "inGame", link), link), true);
assert.equal(isThere(inst(1, REEF, "j", "inGame", { ...link, linkCode: "222" }), link), false);
assert.equal(isThere(inst(1, REEF, "j"), { kind: "followUser", userId: 9 }), false);
assert.equal(isThere(inst(1, REEF, "j"), null), false, "no destination yet: nobody is already there");
// A client still starting (no place yet) is live but not anywhere: it is running, not eligible.
p = planLaunch(accounts, [2], [inst(2, null, null, "starting")], place);
assert.deepEqual(ids(p.running), [2]);

// Picks keep list order and ignore ids that no longer exist.
p = planLaunch(accounts, [7, 2, 99], [], place);
assert.deepEqual(ids(p.selected), [2, 7]);

// The key changes when what Launch would do changes (the recheck on press relies on it), and not otherwise.
const before = planKey(planLaunch(accounts, [1, 2], live, place));
assert.equal(planKey(planLaunch(accounts, [1, 2], live, place)), before);
assert.notEqual(planKey(planLaunch(accounts, [1, 2], [inst(2, RUN, "x")], place)), before, "a client started meanwhile");
assert.notEqual(planKey(planLaunch(accounts.map((a) => (a.id === 2 ? { ...a, status: "invalid" } : a)), [1, 2], live, place)), before, "signed out meanwhile");

console.log("Launch plan checks passed: eligible, already there (place, exact server, private), running elsewhere, skipped, counts, order, recheck key.");
