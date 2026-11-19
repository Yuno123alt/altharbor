// What Sessions shows about the running clients (src/features/harbor/sessionsState.ts).
import assert from "node:assert/strict";
import { countShown, sessionsState } from "../src/features/harbor/sessionsState.ts";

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

console.log("Sessions state checks passed: loading, first-read failure, empty, list, failed refresh.");
