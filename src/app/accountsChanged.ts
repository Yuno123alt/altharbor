// What the app reads again when the backend reports `accounts://changed`: an account edit, a sign-in
// or a backup restore. Kept free of React and the API so scripts/test-import-refresh.mjs can run it.

type Keys = { accounts: readonly unknown[]; groups: readonly unknown[]; vault: readonly unknown[]; favourites: readonly unknown[] };
type Invalidates = { invalidateQueries: (filters: { queryKey: readonly unknown[] }) => unknown };

export function refreshAfterAccountsChanged(qc: Invalidates, qk: Keys) {
  // A restore also brings favourites, which the Shell reads at start-up (Launch profiles, Home shortcuts).
  return Promise.all([qk.accounts, qk.groups, qk.vault, qk.favourites].map((queryKey) => qc.invalidateQueries({ queryKey })));
}
