import { useEffect, useState } from "react";
import { fmtDate, t } from "../../i18n";
import { harborSkin } from "../../app/Harbor";
import { Icon, type IconName } from "../../ui/Icon";
import { overlayOpen } from "../../ui/a11y";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import { Step } from "../accounts/AddAccountDialog";
import "./whatsnew.css";
import { signal } from "../../ui/signal";
import { acknowledge, CHANGE_KINDS, fixedCount, NOTES, notesUpTo, pendingNotes, readSeen, type ChangeKind, type ReleaseNote } from "./notes";

const KIND_ICON: Record<ChangeKind, IconName> = { added: "plus", improved: "sparkle", fixed: "tools", removed: "minus" };

const VERSION = import.meta.env.APP_VERSION;
const store = () => {
  try {
    return window.localStorage;
  } catch {
    return undefined;
  }
};

// Settings → What's new asks for the panel through this, wherever the shell is.
let asked = false;
const { subscribe, notify } = signal();
export function showWhatsNew() {
  asked = true;
  notify();
}

/** "What's new in AltHarbor": once on first installation, once after each update, and on request
 * from Settings. Mounted by the shell, so it never shows over the unlock screen; it waits for the
 * splash and for any other dialog (a new recovery code first) before it opens. */
export function WhatsNew({ ready, onGetStarted }: { ready: boolean; onGetStarted: () => void }) {
  const [notes, setNotes] = useState<ReleaseNote[] | null>(null);

  // Automatic: what this PC hasn't acknowledged yet, once the window is ready and nothing else is open.
  useEffect(() => {
    if (!ready) return;
    const pending = pendingNotes(NOTES, readSeen(store()), VERSION);
    if (!pending.length) return;
    let timer = 0;
    const tryOpen = () => {
      if (overlayOpen()) timer = window.setTimeout(tryOpen, 800);
      else setNotes(pending);
    };
    timer = window.setTimeout(tryOpen, 300);
    return () => clearTimeout(timer);
  }, [ready]);

  // On request: this version's notes and older.
  useEffect(
    () =>
      subscribe(() => {
        if (!asked) return;
        asked = false;
        setNotes(notesUpTo(NOTES, VERSION));
      }),
    [],
  );

  const close = () => {
    acknowledge(store(), VERSION);
    setNotes(null);
  };
  const shown = notes ?? [];
  return (
    <Dialog open={notes !== null} onClose={close} title={t("whatsNew.title")} kicker={t("whatsNew.kicker")} className="whatsnew" width={640}>
      <Step className="gap-4">
        <div className="whatsnew-body">
          {shown.map((n) => (
            <section key={n.version} aria-labelledby={`whatsnew-${n.version}`} className="flex flex-col">
              <h3 id={`whatsnew-${n.version}`} className="whatsnew-version">
                {t("whatsNew.version", { version: n.version })}
                <time dateTime={n.date}>{fmtDate(new Date(`${n.date}T12:00:00`), { dateStyle: "medium" })}</time>
              </h3>
              {/* This version's count: one Fixed entry per confirmed bug, so the number is the list's. */}
              {n.version === VERSION && fixedCount(n) > 0 && <p className="whatsnew-summary">{t("whatsNew.fixedCount", { count: fixedCount(n) })}</p>}
              {CHANGE_KINDS.map((kind) => {
                const items = n.changes.filter((c) => c.kind === kind);
                return (
                  items.length > 0 && (
                    <div key={kind} className="whatsnew-group" data-kind={kind}>
                      <Icon name={KIND_ICON[kind]} size={18} />
                      <div className="min-w-0">
                        <h4>{t(`whatsNew.kind.${kind}`)}</h4>
                        <ul className="whatsnew-list">
                          {items.map((c) => (
                            <li key={c.text}>{c.text}</li>
                          ))}
                        </ul>
                      </div>
                    </div>
                  )
                );
              })}
            </section>
          ))}
        </div>
        <p className="whatsnew-note">
          <Icon name="info" size={16} />
          {harborSkin() ? t("whatsNew.reopenMenu") : t("whatsNew.reopenSettings")}
        </p>
        <div className="whatsnew-foot">
          <span className="text-fg-2">{t("whatsNew.stays")}</span>
          <span className="flex gap-2">
          <Button onClick={close}>{t("whatsNew.close")}</Button>
          <Button
            data-first
            variant="primary"
            onClick={() => {
              close();
              onGetStarted();
            }}
          >
            {t("whatsNew.getStarted")}
          </Button>
          </span>
        </div>
      </Step>
    </Dialog>
  );
}
