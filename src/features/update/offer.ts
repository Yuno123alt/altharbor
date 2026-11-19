// When AltHarbor offers its own update in the update dialog. Kept free of React and the DOM so
// scripts/test-update-offer.mjs can run it.

/** Where Later is kept (this PC's WebView profile, so it outlives restarts). */
export const LATER_KEY = "altharbor.update.later";
/** How long Later keeps a version from being offered by itself again. */
export const LATER_MS = 24 * 60 * 60 * 1000;

/** The version Later hid and until when (ms since the epoch). */
export type Later = { version: string; until: number };

export const laterFor = (version: string, now: number): Later => ({ version, until: now + LATER_MS });

/** The stored record, or null when there is none or it is damaged. */
export function parseLater(raw: string | null): Later | null {
  if (!raw) return null;
  try {
    const v: unknown = JSON.parse(raw);
    if (v && typeof v === "object" && typeof (v as Later).version === "string" && typeof (v as Later).until === "number") return { version: (v as Later).version, until: (v as Later).until };
  } catch {
    // Damaged: as if there were no Later.
  }
  return null;
}

export type OfferInput = {
  /** The verified newer version on offer (`self_update` state "available"), or null. */
  version: string | null;
  /** A check AltHarbor ran by itself (start-up or every 6 hours), or Check now. */
  source: "auto" | "manual";
  now: number;
  later: Later | null;
  /** Versions already offered by themselves since AltHarbor started. */
  offered: ReadonlySet<string>;
  /** The update dialog is already showing. */
  dialogOpen: boolean;
  /** Another dialog is open: never stacked over it. */
  blocked: boolean;
};

/** "open" the update dialog now, "wait" until nothing blocks it, or "skip". */
export function decideOffer(i: OfferInput): "open" | "wait" | "skip" {
  if (!i.version || i.dialogOpen) return "skip";
  if (i.source === "auto") {
    if (i.offered.has(i.version)) return "skip";
    if (i.later && i.later.version === i.version && i.now < i.later.until) return "skip";
  }
  return i.blocked ? "wait" : "open";
}
