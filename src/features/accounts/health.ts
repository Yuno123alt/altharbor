// What the health scan found about an account: a running ban and an old cookie. Pure.

/** A cookie this many days old gets a warning. Roblox doesn't document its lifetime, so this is a
 *  cautious guess: re-checking costs nothing and a stale cookie is better caught early. */
export const COOKIE_OLD_DAYS = 30;
const DAY = 86_400_000;

/** A good check this recent proves an old cookie still works. */
const FRESH_CHECK = 7 * DAY;

type Health = { ban: { reason: string; endsAt: number | null } | null; cookieAt: number; status?: string; statusCheckedAt?: number | null };

export function healthNotes(a: Health, now = Date.now()) {
  const running = a.ban && (a.ban.endsAt === null || a.ban.endsAt > now);
  const days = Math.floor((now - a.cookieAt) / DAY);
  const worksNow = a.status === "valid" && a.statusCheckedAt != null && now - a.statusCheckedAt < FRESH_CHECK;
  return {
    ban: running ? { reason: a.ban!.reason, endsAt: a.ban!.endsAt, permanent: a.ban!.endsAt === null } : null,
    oldCookieDays: days >= COOKIE_OLD_DAYS && !worksNow ? days : null,
  };
}
