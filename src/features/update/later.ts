import { readStored, writeStored } from "../../ui/stored";
import { LATER_KEY, laterFor, parseLater, type Later } from "./offer";

/** Later for `version`: AltHarbor doesn't offer it by itself again for 24 hours (Check now still does). */
export function rememberLater(version: string) {
  writeStored(LATER_KEY, JSON.stringify(laterFor(version, Date.now())));
}

export const readLater = (): Later | null => parseLater(readStored(LATER_KEY));
