// Account order (src/features/accounts/order.ts): MAIN first, then pinned, then the user's order.
// Pure: no React. Pinned accounts stay at the top of whichever group they are listed in.
import assert from "node:assert/strict";
import { orderAccounts } from "../src/features/accounts/order.ts";

const a = (id, sortOrder, over = {}) => ({ id, sortOrder, main: false, pinned: false, ...over });
const ids = (l) => l.map((x) => x.id);

const list = [a(1, 10), a(2, 20, { pinned: true }), a(3, 30), a(4, 5, { pinned: true }), a(5, 40, { main: true })];
assert.deepEqual(ids(orderAccounts(list)), [5, 4, 2, 1, 3], "MAIN, then pinned in the user's order, then the rest in the user's order");
assert.deepEqual(ids(orderAccounts([a(1, 3), a(2, 1), a(3, 2)])), [2, 3, 1], "nothing pinned: the user's order");
assert.deepEqual(ids(orderAccounts([a(1, 1, { pinned: true, main: true }), a(2, 0, { pinned: true })])), [1, 2], "a pinned MAIN is still first");
const input = [a(2, 2), a(1, 1, { pinned: true })];
orderAccounts(input);
assert.deepEqual(ids(input), [2, 1], "the input is not reordered in place");
// Within one group the table filters this list, so pinned stay on top of that group too.
const inGroup = orderAccounts(list).filter((x) => [1, 2, 3].includes(x.id));
assert.deepEqual(ids(inGroup), [2, 1, 3], "a group's own accounts: pinned first");
console.log("Account order checks passed: MAIN, pinned, user order, no in-place sort, groups.");
