// Harbor › Signup assistant: one account at a time, on Roblox's own signup page. Four steps:
// Account details → Continue in Roblox → Complete verification → Review and save. The backend
// (`signup.rs`) holds the whole state in memory: the draft (name, date of birth, password), the
// open window, a captured account. This page only shows it, so leaving and coming back resumes it;
// quitting AltHarbor discards it. Passwords reach the page only when the user asks to see one.
import "./pages.css";
import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { api, asError, type Birthday, type FillReport, type NameCheck, type SignupStatus } from "../../api";
import { qk, useSignup } from "../../data";
import { getLang, t, type Key } from "../../i18n";
import { Button } from "../../ui/Button";
import { Checkbox } from "../../ui/Field";
import { Icon, type IconName } from "../../ui/Icon";
import { toast } from "../../ui/Toast";
import { useNow } from "../launch/Running";

const STEPS: Key[] = ["harbor.signup.step1", "harbor.signup.step2", "harbor.signup.step3", "harbor.signup.step4"];
/** Roblox's rule, as the backend checks it: 3–20 letters or digits, one underscore at most, not at either end. */
const VALID = /^(?=.{3,20}$)[A-Za-z0-9]+(_[A-Za-z0-9]+)?$/;
const HIDDEN = "••••••••••••••••••••";

/** Step index (0-based) per phase; Roblox's window covers steps 2 and 3 together. */
const STEP_OF = { details: 0, waiting: 1, interrupted: 1, review: 3, saved: 4 } as const;

/** The backend's latest state; every action answers with it, events keep it current. */
function useApply() {
  const qc = useQueryClient();
  return (s: SignupStatus) => qc.setQueryData(qk.signup, s);
}

export function SignupView({ onSaved }: { onSaved: (accountId: number) => void }) {
  const status = useSignup().data;
  const [error, setError] = useState<string | null>(null);
  if (!status) return <main className="scroll flex-1 min-w-0 page hb-page" />;
  const step = STEP_OF[status.phase];
  return (
    <main className="@container scroll flex-1 min-w-0 page hb-page">
      <header className="hb-head">
        <div>
          <h1 className="page-title">{t("harbor.nav.signup")}</h1>
          <p className="page-sub">{t("harbor.signup.sub")}</p>
        </div>
      </header>
      <ol className="hb-steps" aria-label={t("harbor.signup.progress")}>
        {STEPS.map((k, n) => (
          <li key={k} aria-current={n === step || (step === 1 && n === 2) ? "step" : undefined} data-done={n < step && !(step === 1 && n === 2) ? "" : undefined}>
            {t(k)}
          </li>
        ))}
      </ol>
      {status.phase === "details" && <Details status={status} error={error} setError={setError} />}
      {status.phase === "waiting" && <Waiting status={status} error={error} setError={setError} />}
      {status.phase === "interrupted" && <Interrupted status={status} error={error} setError={setError} />}
      {status.phase === "review" && <Review status={status} error={error} setError={setError} />}
      {status.phase === "saved" && <Saved status={status} onSaved={onSaved} setError={setError} />}
    </main>
  );
}

type StepProps = { status: SignupStatus; error: string | null; setError: (e: string | null) => void };

/** A step's footer: where it is, and its actions (the main one last). Stays in view. */
function Foot({ left, children }: { left: string; children: React.ReactNode }) {
  return (
    <footer className="hb-foot hb-su-foot">
      <span className="hb-muted">{left}</span>
      <div className="flex flex-wrap gap-2">{children}</div>
    </footer>
  );
}

function Alert({ tone, icon = "alert", children }: { tone: "err" | "warn" | "ok"; icon?: IconName; children: React.ReactNode }) {
  return (
    <div className="hb-su-alert" data-tone={tone} role={tone === "ok" ? "status" : "alert"}>
      <Icon name={icon} size={16} />
      <div>{children}</div>
    </div>
  );
}

/** "What happens if I quit / close the window?": progress is in memory only. */
function KeptWhile({ open }: { open?: boolean }) {
  return (
    <details className="hb-su-more" open={open}>
      <summary>{t("harbor.signup.keptTitle")}</summary>
      <p>{t("harbor.signup.keptNav")}</p>
      <p>{t("harbor.signup.keptQuit")}</p>
    </details>
  );
}

/** A password shown on request only: masked until Show, fetched from the backend then, and
 * forgotten again on Hide or when the step goes away. */
function PasswordReveal({ id, label, hint, extra }: { id: string; label: string; hint: string; extra?: React.ReactNode }) {
  const [shown, setShown] = useState<string | null>(null);
  useEffect(() => () => setShown(null), []);
  const toggle = () =>
    shown !== null ? setShown(null) : api.signupPassword().then(setShown, (e) => toast(asError(e).message, "error"));
  return (
    <div>
      <label className="hb-label" htmlFor={id}>{label}</label>
      <div className="hb-row">
        <input id={id} className="field mono" readOnly value={shown ?? HIDDEN} aria-describedby={`${id}-hint`} autoComplete="off" spellCheck={false} />
        <Button size="md" icon={shown !== null ? "eyeOff" : "eye"} aria-pressed={shown !== null} onClick={toggle}>
          {t(shown !== null ? "harbor.signup.hide" : "harbor.signup.show")}
        </Button>
        {extra}
      </div>
      <p className="hb-faint mt-2" id={`${id}-hint`}>{hint}</p>
    </div>
  );
}

const CHECK_TEXT: Record<NameCheck["kind"], Key> = {
  invalid: "harbor.signup.usernameRule",
  taken: "harbor.signup.checkTaken",
  notFound: "harbor.signup.checkNotFound",
  rateLimited: "harbor.signup.checkLimited",
  failed: "harbor.signup.checkFailed",
};

function Details({ status, error, setError }: StepProps) {
  const apply = useApply();
  const [name, setName] = useState(status.username);
  const [bday, setBday] = useState<{ y: string; m: string; d: string }>(() => ({
    y: status.birthday ? String(status.birthday.year) : "",
    m: status.birthday ? String(status.birthday.month) : "",
    d: status.birthday ? String(status.birthday.day) : "",
  }));
  const [names, setNames] = useState<string[]>([]);
  const [check, setCheck] = useState<NameCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [starting, setStarting] = useState(false);
  const birthday: Birthday | null = bday.y && bday.m && bday.d ? { year: +bday.y, month: +bday.m, day: +bday.d } : null;
  const dayOk = birthday ? birthday.day <= new Date(birthday.year, birthday.month, 0).getDate() : false;
  const valid = VALID.test(name.trim());

  // The draft lives in the backend: every change goes there (after a short pause while typing).
  const first = useRef(true);
  useEffect(() => {
    if (first.current && status.hasPassword) {
      first.current = false;
      return;
    }
    first.current = false;
    const id = setTimeout(() => void api.signupDraft(name, birthday && dayOk ? birthday : null).then(apply, (e) => setError(asError(e).message)), 250);
    return () => clearTimeout(id);
  }, [name, bday.y, bday.m, bday.d]);

  const year = new Date().getFullYear();
  const months = Array.from({ length: 12 }, (_, i) => new Date(2000, i, 1).toLocaleString(getLang(), { month: "long" }));
  const suggest = () => api.signupSuggest(name.trim()).then(setNames, (e) => setError(asError(e).message));
  const lookUp = () => {
    setChecking(true);
    api.signupCheckName(name.trim()).then(setCheck, (e) => setError(asError(e).message)).finally(() => setChecking(false));
  };
  const start = async () => {
    setError(null);
    setStarting(true);
    try {
      // Flush the latest typing first, then open Roblox's page; its outcome arrives as status.
      apply(await api.signupDraft(name, birthday));
      void api.signupStart().then(apply, (e) => setError(asError(e).message));
    } catch (e) {
      setError(asError(e).message);
    } finally {
      setStarting(false);
    }
  };
  const ready = valid && !!birthday && dayOk && status.hasPassword;
  const tone = check?.kind === "notFound" ? "ok" : check?.kind === "rateLimited" || check?.kind === "failed" ? "warn" : "err";

  return (
    <div className="hb-two">
      <section className="hb-panel hb-panel-pad" aria-labelledby="hb-su-main">
        <div className="hb-form">
          <div>
            <h2 id="hb-su-main" className="hb-h2 mb-1">{t("harbor.signup.step1")}</h2>
            <p className="hb-muted">{t("harbor.signup.detailsSub")}</p>
          </div>
          <div>
            <label className="hb-label" htmlFor="hb-su-name">{t("harbor.signup.username")}</label>
            <div className="hb-row">
              <input
                id="hb-su-name"
                className="field mono"
                value={name}
                maxLength={20}
                autoComplete="off"
                spellCheck={false}
                aria-describedby="hb-su-name-hint"
                aria-invalid={name !== "" && !valid}
                onChange={(e) => (setName(e.target.value), setCheck(null))}
              />
              <Button size="md" onClick={suggest}>{t("harbor.signup.suggest")}</Button>
              <Button size="md" busy={checking} disabled={!valid} onClick={lookUp}>{t("harbor.signup.check")}</Button>
            </div>
            {names.length > 0 && (
              <div className="hb-chips" role="group" aria-label={t("harbor.signup.suggestions")}>
                {names.map((n) => (
                  <button key={n} type="button" className="chip mono" aria-pressed={n === name} onClick={() => (setName(n), setCheck(null))}>{n}</button>
                ))}
              </div>
            )}
            <p className="hb-su-check mt-2" id="hb-su-name-hint" data-tone={check ? tone : undefined} role={check ? "status" : undefined}>
              {check ? t(CHECK_TEXT[check.kind], { seconds: check.kind === "rateLimited" ? check.seconds : 0 }) : t("harbor.signup.usernameRule")}
            </p>
          </div>
          <PasswordReveal
            id="hb-su-pw"
            label={t("harbor.signup.password")}
            hint={t("harbor.signup.passwordNote")}
            extra={<Button size="md" icon="refresh" onClick={() => api.signupNewPassword().then(apply, (e) => setError(asError(e).message))}>{t("harbor.signup.newPassword")}</Button>}
          />
          <fieldset className="hb-su-date">
            <legend className="hb-label">{t("harbor.signup.birthday")}</legend>
            <div className="hb-row">
              <select className="field" aria-label={t("harbor.signup.month")} value={bday.m} onChange={(e) => setBday({ ...bday, m: e.target.value })}>
                <option value="">{t("harbor.signup.month")}</option>
                {months.map((m, i) => <option key={m} value={i + 1}>{m}</option>)}
              </select>
              <select className="field" aria-label={t("harbor.signup.day")} value={bday.d} onChange={(e) => setBday({ ...bday, d: e.target.value })}>
                <option value="">{t("harbor.signup.day")}</option>
                {Array.from({ length: 31 }, (_, i) => <option key={i} value={i + 1}>{i + 1}</option>)}
              </select>
              <select className="field" aria-label={t("harbor.signup.year")} value={bday.y} onChange={(e) => setBday({ ...bday, y: e.target.value })}>
                <option value="">{t("harbor.signup.year")}</option>
                {Array.from({ length: year - 1899 }, (_, i) => year - i).map((y) => <option key={y} value={y}>{y}</option>)}
              </select>
            </div>
            <p className={`mt-2 ${birthday && !dayOk ? "hb-alert" : "hb-faint"}`}>{t(birthday && !dayOk ? "harbor.signup.badDate" : "harbor.signup.birthdayNote")}</p>
          </fieldset>
          <KeptWhile />
          {error && <p className="hb-alert" role="alert">{error}</p>}
          <Foot left={t("harbor.signup.footer", { n: 1 })}>
            <Button size="md" variant="primary" busy={starting} aria-disabled={!ready || starting || undefined} onClick={() => ready && !starting && void start()}>
              {t("harbor.signup.continue")}
            </Button>
          </Foot>
        </div>
      </section>
      <aside className="flex flex-col gap-3" aria-label={t("harbor.signup.about")}>
        <div className="hb-note"><Icon name="window" size={16} /><p className="hb-muted"><b className="text-fg">{t("harbor.signup.noteWindow")}</b>{t("harbor.signup.noteWindowSub")}</p></div>
        <div className="hb-note"><Icon name="shield" size={16} /><p className="hb-muted"><b className="text-fg">{t("harbor.signup.noteVerify")}</b>{t("harbor.signup.noteVerifySub")}</p></div>
        <div className="hb-note"><Icon name="lock" size={16} /><p className="hb-muted"><b className="text-fg">{t("harbor.signup.noteSave")}</b>{t("harbor.signup.noteSaveSub")}</p></div>
      </aside>
    </div>
  );
}

/** How many of Roblox's fields got filled, read back a few times (about 2 minutes at most):
 * all of them is said once; fewer, after a short wait, says what to type by hand. */
function useFillReport() {
  const [fill, setFill] = useState<FillReport | null>(null);
  const [tries, setTries] = useState(0);
  const complete = !!fill && fill.filled + fill.kept >= fill.total;
  useEffect(() => {
    if (complete || tries >= 40) return;
    const id = setTimeout(() => void api.signupFillReport().then(setFill, () => setFill(null)).finally(() => setTries((n) => n + 1)), tries ? 3000 : 1500);
    return () => clearTimeout(id);
  }, [tries, complete]);
  return { fill, complete, settled: complete || tries >= 6 };
}

function Waiting({ status, error, setError }: StepProps) {
  const apply = useApply();
  const now = useNow(15_000);
  const mins = status.waitingSince ? Math.max(0, Math.floor((now - status.waitingSince) / 60_000)) : 0;
  const { fill, complete, settled } = useFillReport();
  const done = fill ? fill.filled + fill.kept : 0;
  return (
    <section className="hb-panel hb-panel-pad hb-su-narrow" aria-labelledby="hb-su-main">
      <div className="hb-form">
        <div role="status">
          <h2 id="hb-su-main" className="hb-h2 mb-1">{t("harbor.signup.waitingTitle")}</h2>
          <p className="hb-muted">{t("harbor.signup.waiting", { name: status.username })}</p>
          {settled && (
            <p className="hb-su-check mt-2" data-tone={complete ? "ok" : "warn"}>
              {complete ? t("harbor.signup.fillOk") : done > 0 ? t("harbor.signup.fillPartial", { filled: done, total: fill!.total }) : t("harbor.signup.fillNone")}
            </p>
          )}
        </div>
        {settled && !complete && <PasswordReveal id="hb-su-pw-wait" label={t("harbor.signup.password")} hint={t("harbor.signup.passwordSame")} />}
        <ol className="hb-su-todo">
          <li>{t("harbor.signup.todo1")}</li>
          <li>{t("harbor.signup.todo2")}</li>
          <li>{t("harbor.signup.todo3")}</li>
        </ol>
        <details className="hb-su-more">
          <summary>{t("harbor.signup.closeTitle")}</summary>
          <p>{t("harbor.signup.closeBefore")}</p>
          <p>{t("harbor.signup.closeAfter")}</p>
        </details>
        <KeptWhile />
        {error && <p className="hb-alert" role="alert">{error}</p>}
        <Foot left={t("harbor.signup.footerOpen", { n: 2, min: mins })}>
          <Button size="md" variant="ghost" onClick={() => api.signupCancel(true).then(apply, (e) => setError(asError(e).message))}>{t("harbor.signup.cancel")}</Button>
          <Button size="md" variant="primary" icon="window" onClick={() => void api.signupShowWindow()}>{t("harbor.signup.showWindow")}</Button>
        </Foot>
      </div>
    </section>
  );
}

function Interrupted({ status, error, setError }: StepProps) {
  const apply = useApply();
  const [busy, setBusy] = useState(false);
  const what: Key = status.stop === "timedOut" ? "harbor.signup.stopTimedOut" : status.stop === "failed" ? "harbor.signup.stopFailed" : "harbor.signup.stopClosed";
  const again = () => {
    setError(null);
    setBusy(true);
    api.signupStart().then(apply, (e) => setError(asError(e).message)).finally(() => setBusy(false));
  };
  return (
    <section className="hb-panel hb-panel-pad hb-su-narrow" aria-labelledby="hb-su-main">
      <div className="hb-form">
        <h2 id="hb-su-main" className="hb-h2">{t("harbor.signup.interruptedTitle")}</h2>
        <Alert tone="warn">
          <p>{t(what)}</p>
          {status.stopDetail && <p className="hb-faint mt-1">{status.stopDetail}</p>}
        </Alert>
        <p className="hb-muted">{t("harbor.signup.recoverNo")}</p>
        <p className="hb-muted">{t("harbor.signup.recoverYes", { name: status.username })}</p>
        <PasswordReveal id="hb-su-pw-again" label={t("harbor.signup.password")} hint={t("harbor.signup.passwordSame")} />
        <KeptWhile />
        {error && <p className="hb-alert" role="alert">{error}</p>}
        <Foot left={t("harbor.signup.footer", { n: 2 })}>
          <Button size="md" variant="ghost" onClick={() => api.signupCancel(true).then(apply, (e) => setError(asError(e).message))}>{t("harbor.signup.back")}</Button>
          <Button size="md" variant="primary" busy={busy} onClick={again}>{t("harbor.signup.openAgain")}</Button>
        </Foot>
      </div>
    </section>
  );
}

function Review({ status, error, setError }: StepProps) {
  const apply = useApply();
  const qc = useQueryClient();
  const id = status.identity!;
  const [confirmed, setConfirmed] = useState(false);
  const [edited, setEdited] = useState<string | null>(null);
  const [shown, setShown] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const mins = Math.ceil((status.keepSecs ?? 0) / 60);
  const toggle = () => (shown !== null ? setShown(null) : api.signupPassword().then(setShown, (e) => setError(asError(e).message)));
  const value = edited ?? shown ?? HIDDEN;
  const save = () => {
    if (status.saving || !confirmed || id.alreadyStored) return;
    setError(null);
    api.signupCommit({ token: id.token, userId: id.userId, password: edited ?? undefined }).then(
      (a) => {
        setEdited(null);
        setShown(null);
        qc.invalidateQueries({ queryKey: qk.accounts });
        toast(t("harbor.signup.savedToast", { name: a.username }));
      },
      (e) => setError(asError(e).message),
    );
  };
  return (
    <section className="hb-panel hb-panel-pad hb-su-narrow" aria-labelledby="hb-su-main">
      <div className="hb-form">
        <div>
          <h2 id="hb-su-main" className="hb-h2 mb-1">{t("harbor.signup.step4")}</h2>
          <p className="hb-muted">{t("harbor.signup.reviewSub")}</p>
        </div>
        <div className="hb-su-ident">
          <span className="hb-su-avatar" aria-hidden="true">{id.username.slice(0, 2).toUpperCase()}</span>
          <dl>
            <dt>{t("harbor.signup.username")}</dt><dd className="mono">{id.username}</dd>
            <dt>{t("harbor.signup.displayName")}</dt><dd>{id.displayName}</dd>
            <dt>{t("harbor.signup.userId")}</dt><dd className="mono">{id.userId}</dd>
          </dl>
        </div>
        {!id.matchesRequested && <Alert tone="warn"><p>{t("harbor.signup.notRequested", { got: id.username, name: status.username })}</p></Alert>}
        {id.storedUnchecked && <Alert tone="warn"><p>{t("harbor.signup.storedUnchecked")}</p></Alert>}
        {id.alreadyStored ? (
          <Alert tone="err"><p>{t("harbor.signup.alreadyStored")}</p></Alert>
        ) : (
          <>
            <div>
              <label className="hb-label" htmlFor="hb-su-used">{t("harbor.signup.passwordUsed")}</label>
              <div className="hb-row">
                <input
                  id="hb-su-used"
                  className="field mono"
                  type={edited !== null && shown === null ? "password" : "text"}
                  value={value}
                  autoComplete="off"
                  spellCheck={false}
                  aria-describedby="hb-su-used-hint"
                  onFocus={() => edited === null && shown === null && setEdited("")}
                  onChange={(e) => setEdited(e.target.value)}
                />
                <Button size="md" icon={shown !== null ? "eyeOff" : "eye"} aria-pressed={shown !== null} onClick={toggle}>
                  {t(shown !== null ? "harbor.signup.hide" : "harbor.signup.show")}
                </Button>
                {edited !== null && <Button size="md" onClick={() => setEdited(null)}>{t("harbor.signup.useGenerated")}</Button>}
              </div>
              <p className="hb-faint mt-2" id="hb-su-used-hint">{t("harbor.signup.passwordChanged")}</p>
            </div>
            <Checkbox checked={confirmed} onChange={setConfirmed} label={t("harbor.signup.confirm")} />
          </>
        )}
        {confirmDiscard && (
          <Alert tone="warn">
            <p>{t("harbor.signup.discardWarn")}</p>
            <div className="mt-2 flex gap-2">
              <Button size="md" onClick={() => setConfirmDiscard(false)}>{t("common.cancel")}</Button>
              <Button size="md" onClick={() => api.signupCancel(true).then(apply, (e) => setError(asError(e).message))}>{t("harbor.signup.discard")}</Button>
            </div>
          </Alert>
        )}
        {error && <p className="hb-alert" role="alert">{error}</p>}
        <Foot left={t("harbor.signup.footerKept", { n: 4, min: mins })}>
          <Button size="md" variant="ghost" disabled={status.saving} onClick={() => setConfirmDiscard(true)}>{t("harbor.signup.discard")}</Button>
          {!id.alreadyStored && (
            <Button size="md" variant="primary" icon="lock" busy={status.saving} aria-disabled={!confirmed || status.saving || (edited !== null && !edited) || undefined} onClick={save}>
              {t("harbor.signup.save")}
            </Button>
          )}
        </Foot>
      </div>
    </section>
  );
}

function Saved({ status, onSaved, setError }: { status: SignupStatus; onSaved: (id: number) => void; setError: (e: string | null) => void }) {
  const apply = useApply();
  const saved = status.saved!;
  return (
    <section className="hb-panel hb-panel-pad hb-su-narrow" aria-labelledby="hb-su-main">
      <div className="hb-form">
        <h2 id="hb-su-main" className="hb-h2">{t("harbor.signup.savedTitle")}</h2>
        <Alert tone="ok" icon="check"><p>{t("harbor.signup.savedBody", { name: saved.username })}</p></Alert>
        <p className="hb-muted">{t("harbor.signup.savedNote")}</p>
        <Foot left={t("harbor.signup.done")}>
          <Button size="md" onClick={() => api.signupCancel(false).then(apply, (e) => setError(asError(e).message))}>{t("harbor.signup.another")}</Button>
          <Button size="md" variant="primary" onClick={() => onSaved(saved.accountId)}>{t("harbor.signup.openAccount")}</Button>
        </Foot>
      </div>
    </section>
  );
}
