// Launch profiles: the saved favourites (a destination and the accounts it picks) as cards. Choosing one
// opens Play with it filled in for review; nothing here launches, moves a client or skips Play's checks.
import type { AccountSummary, Favourite, Instance, LaunchTarget } from "../../api";
import { useEffect, useId } from "react";
import { useFavourites } from "../../data";
import { t } from "../../i18n";
import { Button, IconButton } from "../../ui/Button";
import { Icon } from "../../ui/Icon";
import { readStored, useStored, writeStored } from "../../ui/stored";
import { livePins, parsePins, PINS_KEY, togglePin } from "../dashboard/shortcuts";
import { accountName } from "../accounts/shared";
import { LoadError } from "../dashboard/DashboardView";
import { profileReview } from "./plan";
import { describeTarget } from "./target";
import "./launch.css";

/** The profiles pinned to Home (their ids, on this PC), with stale ones pruned once the list is read. */
export function usePins(favs: Favourite[] | undefined): [number[], (id: number) => void] {
  const [pins, setPins] = useStored(PINS_KEY, parsePins, (p: number[]) => JSON.stringify(p));
  const live = favs ? livePins(pins, favs) : pins;
  const stale = live.length !== pins.length;
  useEffect(() => {
    if (stale) setPins(live);
  }, [stale]); // eslint-disable-line react-hooks/exhaustive-deps
  return [live, (id) => setPins(togglePin(live, id))];
}

/** A deleted profile's pin goes with it: its id may be given to the next new profile. */
export const unpinDeleted = (id: number) => writeStored(PINS_KEY, JSON.stringify(parsePins(readStored(PINS_KEY)).filter((x) => x !== id)));

/** Who a profile (or Home's last launch) would pick: ready, needing attention, no longer stored. */
export function ProfileTags({ rv, missing = 0, id }: { rv: ReturnType<typeof profileReview>; missing?: number; id?: string }) {
  const ready = rv.launch.length + rv.already.length + rv.elsewhere.length;
  const gone = rv.missing + missing;
  return (
    <span className="profile-card-tags" id={id}>
      {rv.destinationOnly && !gone ? (
        <span className="tag">{t("profiles.destOnly")}</span>
      ) : (
        <>
          {ready > 0 && <span className="tag" data-tone="ok"><Icon name="check" size={12} />{t("accounts.status.valid")} {ready}</span>}
          {rv.attention.length > 0 && <span className="tag" data-tone="attention"><Icon name="alert" size={12} />{t("profiles.attention")} {rv.attention.length}</span>}
          {gone > 0 && <span className="tag">{t("review.missing", { n: gone })}</span>}
        </>
      )}
    </span>
  );
}

/** A profile as a card: its name, the destination's kind and place (never a private server's link or
 * code), and who is ready or needs attention. Choosing it opens Play for review. `pinned`: its Show on
 * Home switch, beside the card (a button can't hold another). */
export function ProfileCard({ f, accounts, instances, onReview, pinned, onPin }: {
  f: Favourite;
  accounts: AccountSummary[];
  instances: Instance[];
  onReview: (f: Favourite) => void;
  pinned: boolean;
  onPin: (id: number) => void;
}) {
  const look = describeTarget(f.target);
  const rv = profileReview(accounts, f.accountIds, instances, f.target);
  // The short name says what the button does; the description reads the destination and who is ready.
  const id = useId();
  return (
    <div className="profile-cell">
      <button type="button" className="btn preset profile-card" aria-label={t("profiles.open", { name: f.name })} aria-describedby={`${id}dest ${id}tags`} onClick={() => onReview(f)}>
        <span className="profile-card-name">{f.name}</span>
        <span className="profile-card-dest">
          <Icon name="globe" size={14} />
          <span className="truncate" id={`${id}dest`}>{look.kind} · {look.detail}</span>
        </span>
        <ProfileTags rv={rv} id={`${id}tags`} />
      </button>
      <IconButton icon="home" size="sm" className="profile-pin" data-pin={f.id} pressed={pinned} label={t(pinned ? "profiles.unpin" : "profiles.pin", { name: f.name })} onClick={() => onPin(f.id)} />
    </div>
  );
}

export function ProfilesView({ accounts, instances, onReview, onPlay }: {
  accounts: AccountSummary[];
  instances: Instance[];
  onReview: (f: Favourite) => void;
  onPlay: () => void;
}) {
  const favs = useFavourites();
  const list = favs.data ?? [];
  const [pins, pin] = usePins(favs.data);
  const retry = () => void favs.refetch();
  // As Sessions: a failed first read is an error with Try again, never "no profiles"; a failed refresh
  // keeps the profiles last read on screen, marked as not current.
  const failed = favs.isError && !favs.data;
  return (
    <main className="@container scroll flex-1 min-w-0 page hb-page">
      <header className="hb-head">
        <div>
          <h1 className="page-title">{t("harbor.nav.profiles")}</h1>
          <p className="page-sub">{t("profiles.sub")}</p>
        </div>
      </header>
      {favs.isError && favs.data && (
        <div role="alert" className="notice" data-tone="attention">
          <p className="alert flex-[1_1_240px] min-w-0">{t("profiles.stale")}</p>
          <Button size="md" icon="refresh" busy={favs.isFetching} onClick={retry}>
            {t("common.tryAgain")}
          </Button>
        </div>
      )}
      {failed ? (
        <LoadError error={favs.error} busy={favs.isFetching} onRetry={retry} />
      ) : favs.isPending ? (
        <p className="hb-empty" role="status">{t("common.loading")}</p>
      ) : list.length === 0 ? (
        <div className="empty max-w-md">
          <span className="num w-12 h-12 text-fg-2"><Icon name="star" size={20} /></span>
          <h2 className="section-title text-fg">{t("profiles.emptyTitle")}</h2>
          <p className="text-pretty">{t("profiles.emptyText")}</p>
          <Button icon="play" onClick={onPlay}>{t("harbor.sessions.openPlay")}</Button>
        </div>
      ) : (
        <ul className="profile-grid" aria-label={t("harbor.nav.profiles")}>
          {list.map((f) => (
            <li key={f.id}>
              <ProfileCard f={f} accounts={accounts} instances={instances} onReview={onReview} pinned={pins.includes(f.id)} onPin={pin} />
            </li>
          ))}
        </ul>
      )}
    </main>
  );
}

/** In Play, under the favourites: what the chosen profile (or a launch's failed accounts, from Sessions)
 * holds that Play's own launch summary doesn't show (accounts that can't be picked, ids no longer
 * stored, a destination-only profile, a destination that wasn't kept). */
export function ProfileReview({ title, saved, target, note, missing = 0, accounts, instances, onAccounts, onAccount }: {
  title: string;
  saved: readonly number[];
  /** Null: the destination wasn't kept; the user enters it again. */
  target: LaunchTarget | null;
  /** In place of the profile wording. */
  note?: string;
  /** Accounts known to be gone beyond `saved` (a failed launch's rows no longer stored). */
  missing?: number;
  accounts: AccountSummary[];
  instances: Instance[];
  onAccounts: () => void;
  /** Opens one account in Accounts, as Sessions' "Check account" does. Starts nothing. */
  onAccount: (id: number) => void;
}) {
  const rv = profileReview(accounts, saved, instances, target);
  const gone = rv.missing + missing;
  return (
    <section id="play-review" tabIndex={-1} aria-labelledby="play-review-title" className="hb-note profile-review flex-col">
      <h3 id="play-review-title" className="font-semibold">{title}</h3>
      <p className="text-fg-2">{note ?? (rv.destinationOnly ? t("review.destOnly") : t("review.note"))}</p>
      {!target && <p className="alert" role="alert">{t("review.noTarget")}</p>}
      {rv.attention.length > 0 && (
        <div className="flex flex-col gap-1.5" data-tone="attention">
          <span className="font-medium text-attention flex items-center gap-1.5"><Icon name="alert" size={14} />{t("profiles.attention")}</span>
          <ul className="flex flex-col gap-1">
            {rv.attention.map(({ account, status }) => (
              <li key={account.id}>
                <span className="font-medium">{accountName(account)}</span>
                <span className="text-fg-2"> · {t(`accounts.status.${status}`)} · {t("review.notPicked")}</span>
                {/* Confirmed signed out only: an unchecked or challenged account keeps its own status. */}
                {status === "invalid" && (
                  <>
                    {" "}
                    <Button size="sm" variant="ghost" aria-label={`${t("accounts.detail.signInAgain")}: ${accountName(account)}`} onClick={() => onAccount(account.id)}>
                      {t("accounts.detail.signInAgain")}
                    </Button>
                  </>
                )}
              </li>
            ))}
          </ul>
          <span><Button size="sm" icon="accounts" onClick={onAccounts}>{t("review.openAccounts")}</Button></span>
        </div>
      )}
      {gone > 0 && <p className="text-fg-2">{t("review.missing", { n: gone })}</p>}
    </section>
  );
}
