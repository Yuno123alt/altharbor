// Hide usernames (src/features/accounts/hideNames.ts): what the account list shows when the switch is on.
// Pure: no React. Only display fields change; ids and everything an action needs stay.
import assert from "node:assert/strict";
import { maskAccounts } from "../src/features/accounts/hideNames.ts";

const acct = (id, over = {}) => ({ id, userId: 9000 + id, username: `real_user_${id}`, displayName: `Real Name ${id}`, alias: "", status: "valid", main: false, ...over });
const list = [acct(7), acct(3, { alias: "my alt" }), acct(5)];

assert.equal(maskAccounts(list, false), list, "off: the very same list, untouched");

const m = maskAccounts(list, true);
assert.deepEqual(m.map((a) => a.id), [7, 3, 5], "same accounts, same order");
assert.deepEqual(m.map((a) => a.userId), [9007, 9003, 9005], "ids stay (actions use them)");
assert.deepEqual(m.map((a) => a.alias), ["Alt 3", "my alt", "Alt 2"], "no alias: Alt n by account id; an alias the user chose stays");
assert.deepEqual(m.map((a) => a.username), ["alt3", "alt1", "alt2"], "the @handle hides too");
assert.deepEqual(m.map((a) => a.displayName), ["", "", ""], "display names hide");
for (const a of m) assert.ok(!JSON.stringify(a).match(/real_user|Real Name/i), "no real name is left in the masked account");

// The number follows the account, not its place in the list: re-sorting keeps Alt 3 the same account.
const reordered = maskAccounts([acct(5), acct(7), acct(3)], true);
assert.deepEqual(reordered.map((a) => [a.id, a.username]), [[5, "alt2"], [7, "alt3"], [3, "alt1"]], "numbers follow the account id order");
assert.equal(list[0].username, "real_user_7", "the input is not changed");
console.log("Hide usernames checks passed: off is untouched, names and handles hide, aliases stay, ids stay, stable numbers.");
