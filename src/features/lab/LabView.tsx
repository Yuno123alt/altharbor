// AltHarbor's Lab: resource pressure and capacity, the signup assistant, and the staged
// real-client benchmark. English only for now (not in the translation catalogs).
import "./lab.css";
import { useEffect, useState } from "react";
import {
  api,
  asError,
  type AccountSummary,
  type BenchReport,
  type PressurePolicy,
  type PressureStatus,
  type ProcessGroup,
  type SignupIdentity,
  type StageResult,
} from "../../api";
import { Button } from "../../ui/Button";

const mb = (n: number) => `${Math.round(n).toLocaleString()} MB`;
const pct = (n: number | null | undefined) => (n === null || n === undefined ? "—" : `${n.toFixed(1)} %`);
const err = (e: unknown) => asError(e).message;

/** Polls while the page is visible only; nothing runs in the background for decoration. */
function usePoll<T>(load: () => Promise<T>, everyMs: number, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const tick = () => {
      if (document.visibilityState !== "visible") return;
      load().then(
        (d) => live && (setData(d), setError(null)),
        (e) => live && setError(err(e)),
      );
    };
    tick();
    const id = window.setInterval(tick, everyMs);
    return () => {
      live = false;
      window.clearInterval(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return { data, error, setData };
}

export function LabView({ accounts }: { accounts?: AccountSummary[] }) {
  return (
    <div className="lab">
      <Resources />
      <Signup />
      <Bench accounts={accounts ?? []} />
    </div>
  );
}

function Group({ name, g }: { name: string; g: ProcessGroup }) {
  return (
    <tr>
      <th scope="row">{name}</th>
      <td>{g.processes}</td>
      <td>{mb(g.privateWorkingSetMb)}</td>
      <td>{mb(g.workingSetMb)}</td>
      <td>{mb(g.privateBytesMb)}</td>
      <td>{pct(g.cpuPct)}</td>
    </tr>
  );
}

function Resources() {
  const { data, error, setData } = usePoll<PressureStatus>(api.resourcesStatus, 2000);
  const [draft, setDraft] = useState<PressurePolicy | null>(null);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const policy = draft ?? data?.policy ?? null;
  const l = data?.latest;
  const peak = (f: (s: PressureStatus["history"][number]) => number) => (data && data.history.length ? Math.max(...data.history.map(f)) : 0);

  const field = (key: keyof PressurePolicy, label: string, unit: string) =>
    policy && (
      <label className="lab-num">
        <span>{label}</span>
        <input
          className="field"
          type="number"
          value={policy[key]}
          onChange={(e) => setDraft({ ...policy, [key]: Number(e.target.value) })}
          aria-label={`${label} (${unit})`}
        />
        <small>{unit}</small>
      </label>
    );

  return (
    <section className="panel lab-card" aria-labelledby="lab-res">
      <h2 id="lab-res">Resources</h2>
      {error && <p className="alert">{error}</p>}
      {data?.gate ? (
        <p className="alert" role="status">Launches paused: {data.gate}</p>
      ) : (
        <p className="lab-muted" role="status">{l ? "Launches allowed." : "Collecting the first readings…"}</p>
      )}
      {l && (
        <>
          <dl className="lab-grid">
            <div><dt>Available RAM</dt><dd>{mb(l.system.availableMb)} of {mb(l.system.totalMb)}</dd></div>
            <div><dt>Commit charge</dt><dd>{mb(l.system.commitUsedMb)} of {mb(l.system.commitLimitMb)} ({pct((l.system.commitUsedMb / Math.max(1, l.system.commitLimitMb)) * 100)})</dd></div>
            <div><dt>CPU (all logical processors)</dt><dd>{pct(l.system.cpuPct)}</dd></div>
            <div><dt>Hard page-ins</dt><dd>{l.system.pagesInPerS === null ? "—" : `${Math.round(l.system.pagesInPerS)}/s`}</dd></div>
            <div><dt>Manager loop lag</dt><dd>{l.loopLagMs} ms</dd></div>
            <div><dt>Roblox clients</dt><dd>{l.clients.clients} · {mb(l.clients.workingSetMb)} WS · {mb(l.clients.privateBytesMb)} commit · {pct(l.clients.cpuPct)}</dd></div>
          </dl>
          <table className="lab-table">
            <caption>Manager overhead (separate from Roblox). CPU is a share of all logical processors.</caption>
            <thead>
              <tr><th scope="col">Process group</th><th scope="col">Count</th><th scope="col">Private WS</th><th scope="col">Working set</th><th scope="col">Private bytes</th><th scope="col">CPU</th></tr>
            </thead>
            <tbody>
              <Group name="Manager" g={l.manager.main} />
              <Group name="WebView2" g={l.manager.webview} />
            </tbody>
          </table>
          <p className="lab-muted">
            History: {data!.history.length} samples (max 900 = 30 min). Peak commit {pct(peak((s) => (s.system.commitUsedMb / Math.max(1, s.system.commitLimitMb)) * 100))}, peak loop lag {peak((s) => s.loopLagMs)} ms.
            GPU use per client is on the Monitor page (Windows GPU counters). An integrated GPU uses shared system memory, so its dedicated-memory figure is not a full picture.
          </p>
        </>
      )}
      <h3>Capacity estimate</h3>
      {data?.advice ? (
        <p>
          About <b>{data.advice.suggestedTotal}</b> clients in total (now {data.advice.running}; limited by {data.advice.limitedBy}). Per client: {mb(data.advice.perClientWorkingSetMb)} working set, {mb(data.advice.perClientPrivateBytesMb)} commit, {pct(data.advice.perClientCpuPct)} CPU.
          Room by memory {data.advice.moreByMemory}, by commit {data.advice.moreByCommit}, by CPU {data.advice.moreByCpu ?? "—"}.{" "}
          <span className="lab-muted">An estimate from current measurements and the headroom below, not a guarantee. Trimmed working sets are not counted as freed memory.</span>
        </p>
      ) : (
        <p className="lab-muted">Run at least one client to measure a per-client footprint.</p>
      )}
      <h3>Launch gate</h3>
      <div className="lab-form">
        {field("minAvailableMb", "Min available RAM", "MB")}
        {field("maxCommitPct", "Max commit", "%")}
        {field("maxCpuPct", "Max CPU", "%")}
        {field("maxPagesInPerS", "Max page-ins", "/s (0 = off)")}
        {field("sustainSamples", "Pause after", "readings")}
        {field("clearSamples", "Resume after", "readings")}
        {field("headroomMb", "Advice headroom", "MB")}
      </div>
      <div className="lab-actions">
        <Button
          size="md"
          variant="primary"
          disabled={!draft}
          onClick={() =>
            draft &&
            api.resourcesPolicySet(draft).then(
              (s) => (setData(s), setDraft(null), setSaveMsg("Saved.")),
              (e) => setSaveMsg(err(e)),
            )
          }
        >
          Save gate
        </Button>
        {draft && <Button size="md" variant="ghost" onClick={() => setDraft(null)}>Discard</Button>}
        {saveMsg && <span role="status">{saveMsg}</span>}
      </div>
    </section>
  );
}

function Signup() {
  const [base, setBase] = useState("");
  const [names, setNames] = useState<string[]>([]);
  const [username, setUsername] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [id, setId] = useState<SignupIdentity | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [password, setPassword] = useState("");

  const reset = () => (setId(null), setConfirmed(false), setPassword(""));
  const start = async () => {
    setBusy(true);
    setMsg("Complete the form on Roblox's page: enter your accurate birthday and other details and do every check yourself. Close that window to cancel.");
    reset();
    try {
      const got = await api.signupStart(username);
      setId(got);
      setMsg(null);
    } catch (e) {
      setMsg(err(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel lab-card" aria-labelledby="lab-signup">
      <h2 id="lab-signup">Signup assistant</h2>
      <p className="lab-muted">
        Opens Roblox's official signup page with a suggested username and a generated password filled into empty fields. You complete the
        form, captcha and any email or phone verification. Nothing is saved until you confirm the account Roblox signed in.
      </p>
      <div className="lab-form">
        <label className="lab-num">
          <span>Name idea</span>
          <input className="field" value={base} onChange={(e) => setBase(e.target.value)} maxLength={40} />
        </label>
        <Button size="md" onClick={() => api.signupSuggest(base).then(setNames, (e) => setMsg(err(e)))}>Suggest</Button>
      </div>
      {names.length > 0 && (
        <div className="lab-chips" role="list">
          {names.map((n) => (
            <button key={n} role="listitem" className={`chip ${n === username ? "lab-picked" : ""}`} onClick={() => setUsername(n)}>{n}</button>
          ))}
        </div>
      )}
      <div className="lab-form">
        <label className="lab-num">
          <span>Username</span>
          <input className="field" value={username} onChange={(e) => setUsername(e.target.value)} maxLength={20} />
        </label>
        <Button size="md" variant="primary" busy={busy} disabled={busy || !username} onClick={start}>Open signup page</Button>
        {busy && <Button size="md" variant="ghost" onClick={() => api.signupCancel()}>Cancel</Button>}
      </div>
      {msg && <p role="status">{msg}</p>}
      {id && (
        <div className="well lab-confirm">
          <p>
            Roblox signed in <b>{id.username}</b> ({id.displayName}), user id {id.userId}.
            {!id.matchesRequested && <> This is not the name suggested ({username}): check it is the account you just created.</>}
          </p>
          {id.alreadyStored ? (
            <p className="alert">This account is already stored. It will not be overwritten.</p>
          ) : (
            <>
              <label className="lab-check">
                <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} /> This is the account I just created.
              </label>
              <label className="lab-num lab-wide">
                <span>Password you used</span>
                <input className="field" type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
              </label>
              <div className="lab-actions">
                <Button size="sm" onClick={() => api.signupGeneratedPassword(id.token).then(setPassword, (e) => setMsg(err(e)))}>Use generated password</Button>
                <Button
                  size="md"
                  variant="primary"
                  disabled={!confirmed || !password}
                  onClick={() =>
                    api.signupCommit({ token: id.token, userId: id.userId, password }).then(
                      (a) => (reset(), setMsg(`Saved ${a.username}.`)),
                      (e) => setMsg(err(e)),
                    )
                  }
                >
                  Save account
                </Button>
                <Button size="md" variant="ghost" onClick={() => api.signupCancel().then(() => (reset(), setMsg("Discarded; nothing was saved.")))}>Discard</Button>
              </div>
              <p className="lab-muted">If you changed the password on Roblox's page, type the one you actually used.</p>
            </>
          )}
        </div>
      )}
    </section>
  );
}

function StageRow({ r, label }: { r: StageResult; label?: string }) {
  const m = r.measure;
  return (
    <tr>
      <th scope="row">{label ?? r.clients}</th>
      <td>{r.healthy ? "healthy" : "unhealthy"}</td>
      <td>{m.inGame}/{m.clients}</td>
      <td>{mb(m.startupMinAvailableMb)} / {pct(m.startupPeakCommitPct)} / {pct(m.startupMaxCpuPct)}</td>
      <td>{mb(m.minAvailableMb)} / {pct(m.maxCommitPct)} / {pct(m.avgCpuPct)}</td>
      <td>{Math.round(m.avgPagesInPerS)}/s</td>
      <td>{mb(m.managerPrivateWorkingSetMb)} · {pct(m.managerCpuPct)}</td>
      <td>{m.maxLoopLagMs} ms</td>
      <td>{r.reasons.join(" ")}</td>
    </tr>
  );
}

function Bench({ accounts }: { accounts: AccountSummary[] }) {
  const { data: report, setData } = usePoll<BenchReport | null>(api.benchStatus, 3000);
  const [ids, setIds] = useState<number[]>([]);
  const [target, setTarget] = useState("");
  const [authorized, setAuthorized] = useState(false);
  const [settle, setSettle] = useState(60);
  const [measure, setMeasure] = useState(120);
  const [soak, setSoak] = useState(30);
  const [msg, setMsg] = useState<string | null>(null);
  const running = report?.status === "running";

  const start = async () => {
    setMsg(null);
    try {
      const parsed = await api.targetParse(target);
      if (parsed.kind !== "target") return setMsg("Paste a game link, place id, server or private server link.");
      const r = await api.benchStart({
        accountIds: ids,
        target: parsed.target,
        sameServer: "off",
        stages: [],
        delayMs: 8000,
        settleS: settle,
        measureS: measure,
        soakMin: soak,
        authorized,
      });
      setData(r);
    } catch (e) {
      setMsg(err(e));
    }
  };

  return (
    <section className="panel lab-card" aria-labelledby="lab-bench">
      <h2 id="lab-bench">Benchmark (real clients)</h2>
      <p className="lab-muted">
        Launches real clients in stages of 1, 2, 4, 8, 12, 16 and 20 (up to the accounts picked), measures each, and stops escalating at the first
        unhealthy stage, closing only the clients that stage started. Then soaks the highest healthy count. Clients are left running at the end.
      </p>
      <fieldset className="lab-accounts" disabled={running}>
        <legend>Accounts, in launch order ({ids.length} picked)</legend>
        {accounts.map((a) => (
          <label key={a.id} className="lab-check">
            <input
              type="checkbox"
              checked={ids.includes(a.id)}
              onChange={(e) => setIds(e.target.checked ? [...ids, a.id] : ids.filter((x) => x !== a.id))}
            />
            {a.alias || a.username}
          </label>
        ))}
        {accounts.length === 0 && <p className="lab-muted">No accounts stored yet.</p>}
      </fieldset>
      <div className="lab-form">
        <label className="lab-num lab-wide"><span>Target</span><input className="field" value={target} onChange={(e) => setTarget(e.target.value)} placeholder="Place link, id or private server link" /></label>
        <label className="lab-num"><span>Settle</span><input className="field" type="number" value={settle} onChange={(e) => setSettle(Number(e.target.value))} /><small>s</small></label>
        <label className="lab-num"><span>Measure</span><input className="field" type="number" value={measure} onChange={(e) => setMeasure(Number(e.target.value))} /><small>s</small></label>
        <label className="lab-num"><span>Soak</span><input className="field" type="number" value={soak} onChange={(e) => setSoak(Number(e.target.value))} /><small>min</small></label>
      </div>
      <label className="lab-check">
        <input type="checkbox" checked={authorized} onChange={(e) => setAuthorized(e.target.checked)} disabled={running} /> I authorize launching real Roblox clients on these accounts.
      </label>
      <div className="lab-actions">
        <Button size="md" variant="primary" disabled={running || !authorized || ids.length === 0 || !target} onClick={start}>Start benchmark</Button>
        {running && <Button size="md" variant="danger" onClick={() => api.benchCancel()}>Stop</Button>}
      </div>
      {msg && <p className="alert">{msg}</p>}
      {report && (
        <>
          <p role="status">
            Status: {report.status}. Planned {report.stagesPlanned.join(", ")}. Highest healthy: {report.highestStable ?? "none yet"}.
            {report.message && <> {report.message}</>}
            {report.file && <> Report: <code>{report.file}</code></>}
          </p>
          {(report.stages.length > 0 || report.soak) && (
            <div className="lab-scroll">
              <table className="lab-table">
                <thead>
                  <tr>
                    <th scope="col">Clients</th><th scope="col">Result</th><th scope="col">In game</th><th scope="col">Startup min RAM / peak commit / peak CPU</th>
                    <th scope="col">Sustained min RAM / max commit / avg CPU</th><th scope="col">Page-ins</th><th scope="col">Manager</th><th scope="col">Lag</th><th scope="col">Why</th>
                  </tr>
                </thead>
                <tbody>
                  {report.stages.map((r) => <StageRow key={r.clients} r={r} />)}
                  {report.soak && <StageRow r={report.soak} label={`soak ${report.soak.clients}`} />}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </section>
  );
}
