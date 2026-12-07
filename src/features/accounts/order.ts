// The order accounts are listed in: MAIN first, then pinned, then the user's own order (as the backend
// lists them). Kept free of React so scripts/test-account-order.mjs can run it.
export function orderAccounts<T extends { sortOrder: number; main: boolean; pinned: boolean }>(list: T[]): T[] {
  return [...list].sort((a, b) => Number(b.main) - Number(a.main) || Number(b.pinned) - Number(a.pinned) || a.sortOrder - b.sortOrder);
}
