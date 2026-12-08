import assert from "node:assert/strict";
import test from "node:test";
import { profileReview } from "../src/features/launch/plan.ts";

for (const target of [
  { kind: "privateLink", placeId: 1818, linkCode: "fictional-link" },
  { kind: "privateAccess", placeId: 1818, accessCode: "fictional-access" },
]) {
  test(target.kind + " profile review after teleporting to another place", () => {
    const account = { id: 1, username: "FixtureReef", status: "valid" };
    const client = { accountId: 1, state: "inGame", placeId: 2727, jobId: "fixture-job", target };
    const review = profileReview([account], [1], [client], target);
    assert.deepEqual({ already: review.already.length, elsewhere: review.elsewhere.length }, { already: 0, elsewhere: 1 });
  });
}
