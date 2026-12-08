// Backup import refresh: a profile restored from a backup shows in the already-open Launch profiles
// list (and Home shortcuts) without a restart. Real TanStack Query, configured like src/data.ts
// (nothing goes stale by itself), and fictional data only.
import assert from "node:assert/strict";
import { QueryClient, QueryObserver } from "@tanstack/react-query";
import { refreshAfterAccountsChanged } from "../src/app/accountsChanged.ts";

const qk = { accounts: ["accounts"], groups: ["groups"], vault: ["vault"], favourites: ["favourites"] };
const backend = { favourites: [] };
const qc = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false, refetchOnWindowFocus: false } } });

// The Shell reads favourites at start-up and keeps the list mounted.
let reads = 0;
const list = new QueryObserver(qc, { queryKey: qk.favourites, queryFn: async () => (reads++, structuredClone(backend.favourites)) });
const unsubscribe = list.subscribe(() => {});
await list.refetch();
assert.deepEqual(list.getCurrentResult().data, [], "starts with an empty Launch profiles list");

// backup_import writes the restored profile, then emits accounts://changed, which App.tsx hands here.
backend.favourites = [{ id: 1, name: "Fictional backup crew", target: { kind: "place", placeId: 99000000123 }, accountIds: [1, 2] }];
await refreshAfterAccountsChanged(qc, qk);
await new Promise((r) => setTimeout(r, 0));

const names = (list.getCurrentResult().data ?? []).map((f) => f.name);
assert.deepEqual(names, ["Fictional backup crew"], "the restored profile shows without a restart or manual refresh");
assert.equal(reads, 2, "read at start-up, then once more because of the import's own event");
unsubscribe();
qc.clear();
console.log("Import refresh checks passed: empty list at start, restored profile shown after the import's event, no restart.");
