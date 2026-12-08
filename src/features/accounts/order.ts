// The order accounts are listed in: MAIN first, then pinned, then the user's own order (as the backend
// lists them). Kept free of React so scripts/test-account-order.mjs can run it.
export function orderAccounts<T extends { sortOrder: number; main: boolean; pinned: boolean }>(list: T[]): T[] {
  return [...list].sort((a, b) => Number(b.main) - Number(a.main) || Number(b.pinned) - Number(a.pinned) || a.sortOrder - b.sortOrder);
}

/** MAIN, then pinned, then the rest: a row only moves within its own kind. */
const kind = (a: { main: boolean; pinned: boolean }) => (a.main ? 2 : a.pinned ? 1 : 0);

/** Whether dragging `rows[from]` to sit before `rows[over]` (`over` = rows.length: the end) changes the list. */
export function canDrop(rows: { main: boolean; pinned: boolean }[], from: number, over: number): boolean {
  if (from < 0 || from >= rows.length || over < 0 || over > rows.length || over === from || over === from + 1) return false;
  const k = kind(rows[from]);
  if (k === 2) return false;
  const [prev, next] = [rows[over - 1], rows[over]];
  return (!prev || kind(prev) >= k) && (!next || kind(next) <= k);
}
