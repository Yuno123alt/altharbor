// Account health notes (src/features/accounts/health.ts): an active ban and an old cookie.
// Pure: no React. A ban that has ended is not shown; a permanent ban has no end date.
import assert from "node:assert/strict";
import { healthNotes, COOKIE_OLD_DAYS } from "../src/features/accounts/health.ts";

const DAY = 86_400_000;
const now = 1_800_000_000_000;
const acct = (over = {}) => ({ ban: null, cookieAt: now - DAY, ...over });

assert.deepEqual(healthNotes(acct(), now), { ban: null, oldCookieDays: null }, "healthy: nothing to say");
assert.deepEqual(
  healthNotes(acct({ ban: { reason: "Spam", endsAt: now + 3 * DAY } }), now).ban,
  { reason: "Spam", endsAt: now + 3 * DAY, permanent: false },
  "a running ban keeps its reason and end",
);
assert.deepEqual(
  healthNotes(acct({ ban: { reason: "Scam", endsAt: null } }), now).ban,
  { reason: "Scam", endsAt: null, permanent: true },
  "no end date: permanent",
);
assert.equal(healthNotes(acct({ ban: { reason: "Old", endsAt: now - 1 } }), now).ban, null, "an ended ban is not shown");
assert.equal(healthNotes(acct({ cookieAt: now - (COOKIE_OLD_DAYS - 1) * DAY }), now).oldCookieDays, null, "just under the limit");
assert.equal(healthNotes(acct({ cookieAt: now - COOKIE_OLD_DAYS * DAY }), now).oldCookieDays, COOKIE_OLD_DAYS, "at the limit");
assert.equal(healthNotes(acct({ cookieAt: now - 90.6 * DAY }), now).oldCookieDays, 90, "whole days");
console.log("Account health checks passed: ban shown while it runs, permanent, ended hidden, cookie age.");

// A cookie that is old but just checked and working needs no warning; one never or long unchecked, or failing, does.
const old = { cookieAt: now - 60 * DAY };
assert.equal(healthNotes(acct({ ...old, status: "valid", statusCheckedAt: now - DAY }), now).oldCookieDays, null, "old, but valid and checked yesterday");
assert.equal(healthNotes(acct({ ...old, status: "valid", statusCheckedAt: now - 8 * DAY }), now).oldCookieDays, 60, "checked over a week ago");
assert.equal(healthNotes(acct({ ...old, status: "valid", statusCheckedAt: null }), now).oldCookieDays, 60, "never checked");
assert.equal(healthNotes(acct({ ...old, status: "invalid", statusCheckedAt: now - DAY }), now).oldCookieDays, 60, "failing");
console.log("Cookie age checks passed: a recent good check clears the warning.");
