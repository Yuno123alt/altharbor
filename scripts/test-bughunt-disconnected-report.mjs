import assert from "node:assert/strict";
import { diagnosticReport } from "../src/features/harbor/recovery.ts";

const report = diagnosticReport({
  kind: "batch", target: null, done: true, stopped: null, note: null, gate: null,
  rows: [{ accountId: 1, account: { id: 1, username: "FixtureReef" }, stage: { kind: "done" } }],
});
assert.match(report, /^Accounts: 1 \(in game 0\b/m, report);
