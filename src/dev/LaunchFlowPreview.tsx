// Dev only (?launchflow): a clickable proposal for Play's launch summary and its hand-off to Sessions,
// for review before any of it reaches the real views. Nothing here calls the backend: the accounts,
// games and timings are invented, and the batch runs on local timers. Not in the app's navigation.
import { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "../ui/Button";
import { ConfirmDialog } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { MotionRoot } from "../ui/motion";
import "./launchflow.css";

type Sign = "ready" | "signedOut" | "needsCheck" | "notChecked";
type Acc = { id: number; name: string; user: string; sign: Sign; group: string; playing?: string; server?: string };
type Stage = "queued" | "ticket" | "starting" | "joining" | "inGame" | "failed" | "cancelled";
type Row = { id: number; stage: Stage; why?: string };
type Origin = "play" | "accounts" | "browse" | "servers";
type Scenario = "ready" | "skipped" | "partial" | "paused";

const CAST: Acc[] = [
  { id: 1, name: "Harbor", user: "tidewright_ko", sign: "ready", group: "crew", playing: "Lantern Reef", server: "e5921253…bfab" },
  { id: 2, name: "Deck 1", user: "tidewright_d1", sign: "ready", group: "harvest" },
  { id: 3, name: "Deck 2", user: "tidewright_d2", sign: "ready", group: "harvest", playing: "Gullwing Run" },
  { id: 4, name: "Purser", user: "brinepurse", sign: "needsCheck", group: "market" },
  { id: 5, name: "Watch 1", user: "lantern_watch1", sign: "ready", group: "watch" },
  { id: 6, name: "Watch 2", user: "lantern_watch2", sign: "signedOut", group: "watch" },
  { id: 7, name: "Shipwright", user: "keelsmith_ko", sign: "ready", group: "workshop" },
  { id: 8, name: "spare hand", user: "spare_hand_ko", sign: "ready", group: "workshop" },
  { id: 9, name: "Regatta", user: "regatta_ko", sign: "notChecked", group: "" },
];
const byId = (id: number) => CAST.find((a) => a.id === id)!;

/** What each arrival hands Play: who is picked and where to. The same summary reads all of them. */
const ARRIVALS: Record<Origin, { label: string; picked: number[]; dest: string; server?: string; note: string }> = {
  play: { label: "Play", picked: [], dest: "", note: "Opened from the Menu: nothing picked yet." },
  accounts: { label: "Accounts", picked: [2, 5, 8], dest: "", note: "Three accounts selected in Accounts, then Play…" },
  browse: { label: "Browse", picked: [], dest: "Lantern Reef", note: "Play from a game page in Browse: the game is set, no accounts yet." },
  servers: { label: "Servers", picked: [2, 5], dest: "Lantern Reef", server: "e5921253…bfab", note: "A server picked in Servers, with two accounts." },
};

const SCENARIOS: Record<Scenario, { label: string; picked: number[] }> = {
  ready: { label: "Ready batch", picked: [2, 7, 8] },
  skipped: { label: "Skipped, running and already there", picked: [1, 2, 3, 4, 6, 8, 9] },
  partial: { label: "Partial failure", picked: [2, 5, 8] },
  paused: { label: "Paused for memory", picked: [2, 7, 8] },
};

const SIGN_TEXT: Record<Sign, string> = { ready: "Ready", signedOut: "Signed out", needsCheck: "Needs a check", notChecked: "Not checked" };
const SKIP_WHY: Partial<Record<Sign, { why: string; fix: string }>> = {
  signedOut: { why: "Signed out", fix: "Sign in again" },
  needsCheck: { why: "Roblox asked to verify", fix: "Check sign-in" },
  notChecked: { why: "Sign-in not checked on this PC yet", fix: "Check sign-in" },
};
const STAGES: Stage[] = ["ticket", "starting", "joining", "inGame"];
const STAGE_TEXT: Record<Stage, string> = { queued: "Queued", ticket: "Getting a ticket", starting: "Starting Roblox", joining: "Joining", inGame: "In game", failed: "Failed", cancelled: "Cancelled" };
const PAUSE_WHY = "Only 2.9 GB of memory available; launches wait below 3 GB.";

function Mark({ shape, tone }: { shape: string; tone: string }) {
  return <span aria-hidden="true" className="status-mark" data-shape={shape} style={{ color: `var(--${tone})` }} />;
}

function stageMark(s: Stage) {
  if (s === "inGame") return <Mark shape="dot" tone="ok" />;
  if (s === "failed") return <Mark shape="diamond" tone="err" />;
  if (s === "cancelled") return <Mark shape="dash" tone="fg-3" />;
  if (s === "queued") return <Mark shape="ring" tone="fg-3" />;
  return <Mark shape="ring" tone="info" />;
}

export function LaunchFlowPreview() {
  const [view, setView] = useState<"play" | "sessions">("play");
  const [origin, setOrigin] = useState<Origin>("accounts");
  const [scenario, setScenario] = useState<Scenario>("partial");
  const [picked, setPicked] = useState<number[]>(ARRIVALS.accounts.picked);
  const [dest, setDest] = useState("Lantern Reef");
  const [server, setServer] = useState<string | undefined>();
  const [rows, setRows] = useState<Row[]>([]);
  const [paused, setPaused] = useState(false);
  const [moving, setMoving] = useState<Acc | null>(null);
  const [narrow, setNarrow] = useState(false);
  const timer = useRef<number | null>(null);
  const resumed = useRef(false);

  const arrive = (o: Origin, s: Scenario = scenario) => {
    const a = ARRIVALS[o];
    setOrigin(o);
    setPicked(o === "play" || o === "browse" ? [] : o === "accounts" ? SCENARIOS[s].picked : a.picked);
    setDest(a.dest || (o === "accounts" ? "Lantern Reef" : ""));
    setServer(a.server);
    setRows([]);
    setPaused(false);
    setView("play");
  };
  const pickScenario = (s: Scenario) => {
    setScenario(s);
    arrive("accounts", s);
  };

  const plan = useMemo(() => {
    // The launcher's own rule (bulk.rs start): a batch takes only signed-in accounts with no live
    // client. A playing account is either already where this goes, or skipped and moved on its own.
    const chosen = picked.map(byId);
    const ready = chosen.filter((a) => a.sign === "ready");
    const already = ready.filter((a) => a.playing === dest && (!server || a.server === server));
    const elsewhere = ready.filter((a) => a.playing && !already.includes(a));
    const skipped = [...chosen.filter((a) => a.sign !== "ready"), ...elsewhere];
    return { eligible: ready.filter((a) => !a.playing), skipped, elsewhere, already };
  }, [picked, dest, server]);

  const running = rows.length > 0 && rows.some((r) => r.stage !== "inGame" && r.stage !== "failed" && r.stage !== "cancelled");
  const done = rows.filter((r) => r.stage === "inGame").length;
  const failed = rows.filter((r) => r.stage === "failed");
  const clients = CAST.filter((a) => a.playing && !rows.some((r) => r.id === a.id && r.stage !== "cancelled")).length + done;

  // The batch on timers: one account at a time, a stage every 0.7 s. Watch 1's ticket is refused in
  // "partial"; "paused" holds the queue after the first account until memory frees.
  useEffect(() => {
    if (!running || paused) return;
    timer.current = window.setTimeout(() => {
      setRows((prev) => {
        const i = prev.findIndex((r) => r.stage !== "inGame" && r.stage !== "failed" && r.stage !== "cancelled");
        if (i < 0) return prev;
        const r = prev[i];
        const next = [...prev];
        if (r.stage === "queued" && scenario === "paused" && i === 1 && !resumed.current) {
          setPaused(true);
          return prev;
        }
        if (r.stage === "ticket" && scenario === "partial" && byId(r.id).name === "Watch 1") {
          next[i] = { ...r, stage: "failed", why: "Roblox refused the sign-in: this account's cookie has expired." };
        } else {
          next[i] = { ...r, stage: r.stage === "queued" ? "ticket" : STAGES[STAGES.indexOf(r.stage) + 1] };
        }
        return next;
      });
    }, 700);
    return () => {
      if (timer.current) window.clearTimeout(timer.current);
    };
  }, [rows, running, paused, scenario]);

  const canLaunch = !!dest && plan.eligible.length > 0 && !running;
  const launch = () => {
    if (!canLaunch) return;
    resumed.current = false;
    setPaused(false);
    setRows(plan.eligible.map((a) => ({ id: a.id, stage: "queued" })));
  };
  /** The existing single-account move: after its confirmation, that account launches on its own. */
  const moveOne = (a: Acc) => {
    resumed.current = false;
    setPaused(false);
    setRows([{ id: a.id, stage: "queued" }]);
  };
  const cancel = () => {
    setPaused(false);
    setRows((prev) => prev.map((r) => (r.stage === "inGame" || r.stage === "failed" ? r : { ...r, stage: "cancelled" })));
  };
  const resume = () => {
    resumed.current = true;
    setPaused(false);
  };
  const retry = (id: number) => setRows((prev) => prev.map((r) => (r.id === id ? { id, stage: "queued" } : r)));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (view === "play" && e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        launch();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const toggle = (id: number) => setPicked((p) => (p.includes(id) ? p.filter((x) => x !== id) : [...p, id]));
  const queueWarning = paused ? `Launches paused: ${PAUSE_WHY}` : failed.length && !running ? `Batch finished: ${failed.length} failed` : null;

  return (
    <div className="lf-page">
      <header className="lf-controls" aria-label="Preview controls">
        <strong>Launch flow preview</strong>
        <span className="lf-sep" aria-hidden="true" />
        <label>
          Arrive from
          <select className="field" value={origin} onChange={(e) => arrive(e.target.value as Origin)}>
            {(Object.keys(ARRIVALS) as Origin[]).map((o) => (
              <option key={o} value={o}>
                {ARRIVALS[o].label}
              </option>
            ))}
          </select>
        </label>
        <label>
          Scenario
          <select className="field" value={scenario} onChange={(e) => pickScenario(e.target.value as Scenario)}>
            {(Object.keys(SCENARIOS) as Scenario[]).map((s) => (
              <option key={s} value={s}>
                {SCENARIOS[s].label}
              </option>
            ))}
          </select>
        </label>
        <label className="lf-check">
          <input type="checkbox" checked={narrow} onChange={(e) => setNarrow(e.target.checked)} /> Narrow window (760 px)
        </label>
        <span className="lf-note">{ARRIVALS[origin].note}</span>
      </header>

      <div className={`lf-frame ${narrow ? "is-narrow" : ""}`}>
        <div className="lf-titlebar">
          <span className="lf-brand">AltHarbor</span>
          <nav className="lf-menu" aria-label="Preview views">
            <Icon name="grid" size={15} />
            <span>Menu</span>
            <button type="button" aria-current={view === "play" ? "page" : undefined} onClick={() => setView("play")}>
              Play
            </button>
            <button type="button" aria-current={view === "sessions" ? "page" : undefined} onClick={() => setView("sessions")}>
              Sessions
            </button>
          </nav>
        </div>

        <main className="lf-main">
          {view === "play" ? (
            <section aria-labelledby="lf-play-h" className="lf-play">
              <h1 id="lf-play-h">Play</h1>
              <div className="lf-cols">
                <div className="lf-panel">
                  <h2>Who's playing?</h2>
                  <p className="lf-meta" data-count="selected">{picked.length} selected</p>
                  <ul className="lf-roster">
                    {CAST.map((a) => (
                      <li key={a.id}>
                        <label className={`lf-acc ${a.sign !== "ready" ? "is-dim" : ""}`}>
                          <input type="checkbox" checked={picked.includes(a.id)} onChange={() => toggle(a.id)} />
                          <span className="lf-acc-name">{a.name}</span>
                          <span className="lf-acc-state">
                            {a.playing && dest && plan.already.includes(a) ? (
                              <span data-tile-state="already">
                                <Mark shape="dot" tone="ok" />
                                <span>Already there</span>
                              </span>
                            ) : a.playing && dest && plan.elsewhere.includes(a) ? (
                              <span data-tile-state="running" className="is-skip">
                                <Mark shape="dot" tone="ok" />
                                <span>Skipped · Running in {a.playing}</span>
                              </span>
                            ) : a.playing ? (
                              <>
                                <Mark shape="dot" tone="ok" /> In {a.playing}
                              </>
                            ) : a.sign === "ready" ? (
                              <>
                                <Mark shape="ring" tone="fg-3" /> Offline
                              </>
                            ) : (
                              <>
                                <Mark shape={a.sign === "notChecked" ? "ring" : "diamond"} tone={a.sign === "notChecked" ? "fg-3" : "attention"} /> {SIGN_TEXT[a.sign]}
                              </>
                            )}
                          </span>
                        </label>
                      </li>
                    ))}
                  </ul>
                </div>

                <div className="lf-panel lf-where">
                  <h2>Where to?</h2>
                  <div className="lf-favs" role="group" aria-label="Favourites">
                    {["Lantern Reef", "Gullwing Run"].map((g) => (
                      <button key={g} type="button" className="chip" aria-pressed={dest === g && !server} onClick={() => (setDest(g), setServer(undefined))}>
                        <Icon name="star" size={13} /> {g}
                      </button>
                    ))}
                  </div>
                  {server && (
                    <p className="lf-server">
                      <Icon name="servers" size={14} /> Server <span className="mono">{server}</span> from Servers
                      <button type="button" className="lf-link" onClick={() => setServer(undefined)}>
                        Any server
                      </button>
                    </p>
                  )}

                  {/* The proposal: one summary beside the action, read the same from every arrival. */}
                  <div className="lf-summary" aria-live="polite">
                    {!dest ? (
                      <p className="lf-empty">Pick a favourite or paste a game link to see who would launch.</p>
                    ) : !picked.length ? (
                      <p className="lf-empty">Pick who's playing on the left.</p>
                    ) : (
                      <>
                      <p className="lf-tally" data-selected={picked.length} data-launch={plan.eligible.length} data-stay={plan.already.length} data-skip={plan.skipped.length}>
                        <strong>{picked.length} selected</strong>
                        <span aria-hidden="true">·</span>
                        <span className="is-go">{plan.eligible.length} will launch</span>
                        {plan.already.length > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span>{plan.already.length} already there</span>
                          </>
                        )}
                        {plan.skipped.length > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="is-skip">{plan.skipped.length} skipped</span>
                          </>
                        )}
                      </p>
                      <dl>
                        <div>
                          <dt>To</dt>
                          <dd>
                            {dest}
                            {server ? <span className="mono"> · {server}</span> : " · any server"}
                          </dd>
                        </div>
                        <div>
                          <dt>Will launch</dt>
                          <dd>{plan.eligible.length ? plan.eligible.map((a) => a.name).join(", ") : "Nobody: the selected accounts are skipped or already there"}</dd>
                        </div>
                        {plan.skipped.length > 0 && (
                          <div>
                            <dt>Skipped ({plan.skipped.length})</dt>
                            <dd>
                              <ul className="lf-skips">
                                {plan.skipped.map((a) =>
                                  a.sign === "ready" ? (
                                    <li key={a.id} data-skip="running">
                                      <span>
                                        {a.name}: Running in {a.playing}
                                      </span>
                                      <button type="button" className="lf-link" disabled={running} onClick={() => setMoving(a)}>
                                        Move here on its own…
                                      </button>
                                    </li>
                                  ) : (
                                    <li key={a.id}>
                                      <span>
                                        {a.name}: {SKIP_WHY[a.sign]!.why}
                                      </span>
                                      <button type="button" className="lf-link">
                                        {SKIP_WHY[a.sign]!.fix}
                                      </button>
                                    </li>
                                  ),
                                )}
                              </ul>
                            </dd>
                          </div>
                        )}
                        {plan.already.length > 0 && (
                          <div>
                            <dt>Already there</dt>
                            <dd>
                              {plan.already.map((a) => a.name).join(", ")}: in {dest}
                              {server ? " on this server" : ""}, so not launched again
                            </dd>
                          </div>
                        )}
                      </dl>
                      </>
                    )}
                    <div className="lf-go">
                      <Button variant="primary" icon="play" disabled={!canLaunch} onClick={() => launch()}>
                        {running ? "Launching…" : plan.eligible.length ? `Launch ${plan.eligible.length}` : "Launch"}
                      </Button>
                      <span className="lf-keys">
                        <span className="kbd">Ctrl</span>
                        <span className="kbd">Enter</span>
                      </span>
                    </div>
                  </div>

                  {rows.length > 0 && (
                    <div className="lf-progress" role="status">
                      <div className="lf-progress-head">
                        <strong>
                          {done}/{rows.length} in game
                          {failed.length ? ` · ${failed.length} failed` : ""}
                          {paused ? " · paused" : ""}
                        </strong>
                        <Button size="sm" variant="ghost" icon="monitor" onClick={() => setView("sessions")}>
                          View in Sessions
                        </Button>
                      </div>
                      <div className="lf-bar" aria-hidden="true">
                        <span style={{ width: `${(100 * (done + failed.length)) / rows.length}%` }} />
                      </div>
                      {paused && <p className="lf-warn">Paused: {PAUSE_WHY} It goes on by itself once memory frees.</p>}
                      {failed.map((r) => (
                        <p key={r.id} className="lf-fail">
                          <Mark shape="diamond" tone="err" /> {byId(r.id).name}: {r.why}
                          <button type="button" className="lf-link">
                            Sign in again
                          </button>
                        </p>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            </section>
          ) : (
            <section aria-labelledby="lf-ses-h" className="lf-sessions">
              <h1 id="lf-ses-h">Sessions</h1>
              {paused && (
                <div className="lf-banner" role="alert">
                  <Icon name="alert" size={16} />
                  <div>
                    <strong>Launches paused.</strong> {PAUSE_WHY} Running clients keep running; the queued accounts wait here, or Cancel batch in the launch queue stops them.
                    <div className="lf-banner-acts">
                      <Button size="sm" onClick={resume}>
                        Simulate: memory freed
                      </Button>
                      <Button size="sm" variant="ghost">
                        Open Performance
                      </Button>
                    </div>
                  </div>
                </div>
              )}
              <div className="lf-cols lf-cols-ses">
                <div className="lf-panel">
                  <h2>Running clients · {clients}</h2>
                  <table className="lf-table">
                    <thead>
                      <tr>
                        <th scope="col">Account</th>
                        <th scope="col">Game</th>
                        <th scope="col">State</th>
                      </tr>
                    </thead>
                    <tbody>
                      {CAST.filter((a) => a.playing && !rows.some((r) => r.id === a.id && r.stage !== "cancelled")).map((a) => (
                        <tr key={`base${a.id}`}>
                          <td>{a.name}</td>
                          <td>{a.playing}</td>
                          <td>
                            <Mark shape="dot" tone="ok" /> In game
                          </td>
                        </tr>
                      ))}
                      {rows
                        .filter((r) => r.stage === "inGame")
                        .map((r) => (
                          <tr key={r.id} className="is-new">
                            <td>{byId(r.id).name}</td>
                            <td>{dest}</td>
                            <td>
                              <Mark shape="dot" tone="ok" /> In game
                            </td>
                          </tr>
                        ))}
                    </tbody>
                  </table>
                </div>
                <div className="lf-panel">
                  <div className="lf-queue-head">
                    <h2>Launch queue</h2>
                    {(running || paused) && (
                      <Button size="sm" variant="ghost" onClick={cancel}>
                        Cancel batch
                      </Button>
                    )}
                  </div>
                  {!rows.length ? (
                    <p className="lf-empty">Nothing queued. Launches from Play show here with each account's progress.</p>
                  ) : (
                    <ol className="lf-queue">
                      {rows.map((r) => (
                        <li key={r.id} data-stage={r.stage}>
                          <div className="lf-q-top">
                            <span>{byId(r.id).name}</span>
                            <span className="lf-q-stage">
                              {stageMark(r.stage)} {paused && r.stage === "queued" ? "Waiting for memory" : STAGE_TEXT[r.stage]}
                            </span>
                          </div>
                          {r.why && <p className="lf-q-why">{r.why}</p>}
                          {r.stage === "failed" && (
                            <div className="lf-q-acts">
                              <Button size="sm" onClick={() => retry(r.id)}>
                                Retry
                              </Button>
                              <Button size="sm" variant="ghost">
                                Sign in again
                              </Button>
                            </div>
                          )}
                        </li>
                      ))}
                    </ol>
                  )}
                </div>
              </div>
            </section>
          )}
        </main>

        <footer className="lf-status">
          <span>
            CPU <strong>23%</strong>
          </span>
          <span>
            RAM <strong>13.9 / 31.7 GB</strong>
          </span>
          <button type="button" className="lf-status-link" onClick={() => setView("sessions")}>
            Clients running: {clients}
          </button>
          {running && !paused && (
            <button type="button" className="lf-status-link" onClick={() => setView("sessions")}>
              Launching {done + failed.length + 1}/{rows.length}
            </button>
          )}
          {queueWarning && (
            <button type="button" className="lf-status-link is-warn" onClick={() => setView("sessions")}>
              {queueWarning}
            </button>
          )}
        </footer>
      </div>

      {/* The shipped MoveDialog's own wording (move.title / move.text / move.confirm). */}
      <ConfirmDialog
        open={!!moving}
        safe
        onClose={() => setMoving(null)}
        onConfirm={() => {
          const a = moving;
          setMoving(null);
          if (a) moveOne(a);
        }}
        title={`Move ${moving?.name ?? ""}?`}
        text={`${moving?.name ?? ""} is already playing. AltHarbor closes its client and joins again here. If it's the same game, it goes to the smallest other server.`}
        confirmLabel="Move it"
      />
    </div>
  );
}

/** With what the app root gives a dialog (motion settings), as GalleryRoot does. */
export function LaunchFlowRoot() {
  return (
    <MotionRoot>
      <LaunchFlowPreview />
    </MotionRoot>
  );
}
