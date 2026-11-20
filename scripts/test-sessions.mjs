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

console.log("Sessions state checks passed: loading, first-read failure, empty, list, failed refresh, gate activity.");
