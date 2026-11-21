// Home's shortcuts: the active batch (to Sessions), the last launch and the pinned launch profiles (to
// Play's review). None of them launches, moves a client or cancels anything: Play rechecks who can
// launch and waits for its own Play button.
import { useLayoutEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, type AccountSummary, type Favourite } from "../../api";
import { useFavourites, useInstances } from "../../data";
import { t } from "../../i18n";
import { Icon } from "../../ui/Icon";
import { lastLaunchAccount, useLaunchActivity } from "../launch/launchQueue";
import { profileReview } from "../launch/plan";
import { ProfileCard, ProfileTags, usePins } from "../launch/ProfilesView";
import { describeTarget } from "../launch/target";
import "../launch/launch.css";
import { batchActive, focusAfterUnpin, lastLaunch, pinnedProfiles, type LastLaunch } from "./shortcuts";

const WAITING = new Set(["queued", "ticket", "starting", "joining"]);

export function HomeShortcuts({ accounts, onReviewProfile, onReviewLast, onSessions }: {
  accounts: AccountSummary[];
  onReviewProfile: (f: Favourite) => void;
  onReviewLast: (r: LastLaunch) => void;
  onSessions: () => void;
}) {
  const favs = useFavourites();
  const instances = useInstances().data ?? [];
  const [pins, pin] = usePins(favs.data);
  const a = useLaunchActivity();
  const active = batchActive(a);
  // Read only while a batch runs (Sessions reads the same): "paused" comes from the gate, not the note.
  const gate = useQuery({ queryKey: ["resources-status"], queryFn: api.resourcesStatus, refetchInterval: 2000, enabled: active }).data?.gate ?? null;
  const last = lastLaunch(a, lastLaunchAccount(), accounts);
  const pinned = pinnedProfiles(pins, favs.data ?? []);
  // Unpinning here takes the card away: if its switch had the focus, hand it on (next card's switch,
  // else the previous one's, else the Shortcuts heading or, with no shortcuts left, the page's).
  const handoff = useRef<number | "heading" | null>(null);
  const unpin = (id: number) => {
    const had = (document.activeElement as HTMLElement | null)?.dataset.pin === String(id);
    handoff.current = had ? focusAfterUnpin(pinned.map((f) => f.id), id) : null;
    pin(id);
  };
  useLayoutEffect(() => {
    const to = handoff.current;
    if (to === null) return;
    handoff.current = null;
    const el = to === "heading" ? (document.getElementById("home-shortcuts") ?? document.querySelector<HTMLElement>("main h1")) : document.querySelector<HTMLElement>(`[data-pin="${to}"]`);
    if (el && !el.matches("button") && !el.hasAttribute("tabindex")) el.setAttribute("tabindex", "-1");
    el?.focus();
  });
  if (!active && !last && !pinned.length) return null;
  const waiting = a?.rows.filter((r) => WAITING.has(r.stage.kind)).length ?? 0;
  const look = last?.target ? describeTarget(last.target) : null;
  return (
    <section aria-labelledby="home-shortcuts" className="flex flex-col gap-2.5">
      <h2 id="home-shortcuts" className="section-title" tabIndex={-1}>{t("home.shortcuts")}</h2>
      <ul className="profile-grid home-shortcuts">
        {active && a && (
          <li>
            <button type="button" className="btn preset profile-card" data-shortcut="batch" onClick={onSessions}>
              <span className="profile-card-name">{t("home.viewBatch")}</span>
              <span className="profile-card-dest">
                <Icon name="window" size={14} />
                <span className="truncate">{a.summary || a.title}</span>
              </span>
              <span className="profile-card-tags">
                <span className="tag" data-tone="ok"><Icon name="check" size={12} />{t("home.batchIn", { n: a.ok, total: a.rows.length })}</span>
                {waiting > 0 && <span className="tag">{t("home.batchWaiting", { n: waiting })}</span>}
                {gate && <span className="tag" data-tone="attention"><Icon name="alert" size={12} />{t("home.batchPaused")}</span>}
              </span>
            </button>
          </li>
        )}
        {last && (
          <li>
            <button type="button" className="btn preset profile-card" data-shortcut="last" onClick={() => onReviewLast(last)}>
              <span className="profile-card-name">{t("home.reviewLast")}</span>
              <span className="profile-card-dest">
                <Icon name={look ? "globe" : "alert"} size={14} />
                {/* The destination's kind and place only: a private server's link or code never shows. */}
                <span className="truncate">{look ? `${look.kind} · ${look.detail}` : t("home.lastNoDest")}</span>
              </span>
              <ProfileTags rv={profileReview(accounts, last.accountIds, instances, last.target)} missing={last.missing} />
            </button>
          </li>
        )}
        {pinned.map((f) => (
          <li key={f.id}>
            <ProfileCard f={f} accounts={accounts} instances={instances} onReview={onReviewProfile} pinned onPin={unpin} />
          </li>
        ))}
      </ul>
    </section>
  );
}
