import { useEffect, useState } from "react";
import { t, type Key } from "../../i18n";
import { overlayOpen } from "../../ui/a11y";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import { Icon, type IconName } from "../../ui/Icon";
import { signal } from "../../ui/signal";
import { readStored, writeStored } from "../../ui/stored";
import { Step } from "../accounts/AddAccountDialog";
import { readSeen } from "../whatsnew/notes";

const SEEN = "altharbor.tourSeen";
const STEPS: { icon: IconName; title: Key; text: Key }[] = [
  { icon: "userPlus", title: "home.step1", text: "home.step1Text" },
  { icon: "servers", title: "home.step2", text: "home.step2Text" },
  { icon: "play", title: "home.step3", text: "home.step3Text" },
  { icon: "gauge", title: "tour.step4", text: "tour.step4Text" },
];
// Decided when the app loads, before What's new marks this install as seen: only a brand-new install
// gets the tour by itself. Everyone else finds it in the menu.
const firstInstall = (() => {
  try {
    return readSeen(window.localStorage) === null;
  } catch {
    return false;
  }
})();

let asked = false;
const { subscribe, notify } = signal();
/** Opens the tour from the menu. */
export function showTour() {
  asked = true;
  notify();
}

/** A short, skippable tour of the four things that matter. Shown once on a new install (after What's new),
 * and again whenever it is asked for. */
export function Tour({ ready, onGetStarted }: { ready: boolean; onGetStarted: () => void }) {
  const [step, setStep] = useState<number | null>(null);
  useEffect(() => {
    if (!ready || !firstInstall || readStored(SEEN) === "1") return;
    let timer = 0;
    const tryOpen = () => {
      if (overlayOpen()) timer = window.setTimeout(tryOpen, 800);
      else setStep(0);
    };
    timer = window.setTimeout(tryOpen, 600);
    return () => clearTimeout(timer);
  }, [ready]);
  useEffect(
    () =>
      subscribe(() => {
        if (!asked) return;
        asked = false;
        setStep(0);
      }),
    [],
  );
  const close = () => {
    writeStored(SEEN, "1");
    setStep(null);
  };
  const i = step ?? 0;
  const s = STEPS[i];
  const last = i === STEPS.length - 1;
  return (
    <Dialog open={step !== null} onClose={close} title={t(s.title)} kicker={t("tour.title")} width={480}>
      <Step className="gap-4">
        <div className="dlg-body flex items-start gap-3 text-fg-2">
          <Icon name={s.icon} size={22} />
          <p className="min-w-0">{t(s.text)}</p>
        </div>
        <div className="dlg-foot">
          <span aria-hidden="true" className="flex items-center gap-1.5 me-auto">
            {STEPS.map((_, n) => (
              <span key={n} className={`size-1.5 rounded-full ${n === i ? "bg-accent-text" : "bg-fg-3 opacity-40"}`} />
            ))}
          </span>
          {!last && <Button onClick={close}>{t("tour.skip")}</Button>}
          {i > 0 && <Button onClick={() => setStep(i - 1)}>{t("tour.back")}</Button>}
          <Button
            data-autofocus
            variant="primary"
            onClick={() => {
              if (!last) return setStep(i + 1);
              close();
              onGetStarted();
            }}
          >
            {last ? t("whatsNew.getStarted") : t("tour.next")}
          </Button>
        </div>
      </Step>
    </Dialog>
  );
}
