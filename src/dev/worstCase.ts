// Dev-only stress data for the fake backend: `?data=worst` (the longest values the app accepts, one-letter
// names, a ban, an old cookie, emoji), `?data=empty`, `?data=one`, `?data=huge` (500 accounts).
// Limits: alias 64, group name 40, Roblox username 20, display name 20. Every name is invented.
import type { AccountStatus, AccountSummary, Group } from "../api";
import type { AccountBan } from "../bindings/AccountBan";

export type Mode = "demo" | "worst" | "empty" | "one" | "huge";
type Row = [alias: string, displayName: string, username: string, userId: number, color: string | null, status: AccountStatus, groupIds: number[], favourite: boolean];

const asked = new URLSearchParams(location.search).get("data");
export const mode: Mode = asked === "worst" || asked === "empty" || asked === "one" || asked === "huge" ? asked : "demo";

const longGroup = "The extremely long group name — exactly 40";
export const worstGroups: Group[] = [{ id: 90, name: longGroup.slice(0, 40), color: "#FF8FC7", sortOrder: 90 }];

const WORST: Row[] = [
  ["The Quarterly Reconciliation Account For The Northwind Holdings Co", "Aleksandra Wiśniews", "bartholomew_fitz_gld", 6200000001, "#C6F432", "valid", [90], true],
  ["J", "Jo", "jo_", 6200000002, null, "valid", [], false],
  ["", "", "xX_d4rk_Xx", 6200000003, "#7AB0FF", "valid", [90], false],
  ["🎮 Ünïcödé 日本語アカウント", "مرحبا بالعالم", "uni_code_alt_01", 6200000004, "#FFA05C", "challenged", [], false],
  ["Banned for a very long and detailed reason", "Banned Alt", "banned_alt_01", 6200000005, "#B49CFF", "invalid", [], false],
  ["Old cookie", "Old Cookie", "old_cookie_alt_1", 6200000006, null, "valid", [], false],
];

const NOTE = "Main account. ".repeat(140).slice(0, 2000);

export function seedRows(demo: Row[]): Row[] {
  if (mode === "empty") return [];
  if (mode === "one") return demo.slice(0, 1);
  if (mode === "huge") return Array.from({ length: 500 }, (_, i) => [i % 7 ? `Alt ${i + 1}` : "", `Display ${i + 1}`, `huge_alt_${String(i + 1).padStart(4, "0")}`, 6300000000 + i, null, i % 11 ? "valid" : "invalid", [], false]);
  if (mode === "worst") return [...WORST, ...demo];
  return demo;
}

/** The accounts that carry a ban, notes or an old cookie in worst mode. */
export function decorate(a: AccountSummary, now: number): AccountSummary {
  if (mode !== "worst") return a;
  const DAY = 86_400_000;
  const ban = (reason: string, endsAt: number | null): AccountBan => ({ reason, endsAt });
  if (a.username === "banned_alt_01") return { ...a, ban: ban("Your account was reported for violating the Community Standards on harassment and scams. This decision was reviewed; contact support with your appeal.", now + 6 * DAY) };
  if (a.username === "old_cookie_alt_1") return { ...a, cookieAt: now - 200 * DAY };
  if (a.username === "bartholomew_fitz_gld") return { ...a, notes: NOTE, pinned: true };
  return a;
}
