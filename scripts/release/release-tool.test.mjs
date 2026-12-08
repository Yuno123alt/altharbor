// Tests for release-tool.mjs with disposable test keys and synthetic exes only, all in a temp
// folder that is removed afterwards. Nothing here calls gh, GitHub or the network.
import { test, after, mock } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync, readdirSync, copyFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash, createPublicKey, randomBytes } from "node:crypto";
import { spawnSync } from "node:child_process";
import * as R from "./release-tool.mjs";
import { syntheticExe, readVersionInfo, identityCases, identityProblems } from "./pe-version.mjs";

const TMP = mkdtempSync(join(tmpdir(), "altharbor-release-test-"));
after(() => rmSync(TMP, { recursive: true, force: true }));
const PASS = "disposable test passphrase";
const REAL = join(R.REPO_ROOT, "src-tauri", "target", "release", "altharbor.exe");
const NOTES = { added: ["Synthetic test note."], fixed: ["Another synthetic note."] };
let n = 0;
const fresh = (name) => join(TMP, `${name}-${++n}`);

function testKey() {
  const k = R.keygen({ out: fresh("key") + ".json", passphrase: PASS, purpose: "test" });
  return { ...k, ...R.unlockKey(k.path, PASS) };
}
const ID = (v) => ({ fixedFile: `${v}.0`, strings: { ProductName: "AltHarbor", FileDescription: "AltHarbor", ProductVersion: v, FileVersion: v } });
/** A synthetic exe (not runnable) whose version resource says AltHarbor `version` unless `opts` override it. */
function fakeExe(version = "0.2.0", opts = {}) {
  const p = fresh("synthetic") + ".exe";
  writeFileSync(p, Buffer.concat([syntheticExe({ ...ID(version), ...opts }), randomBytes(4096)]));
  return p;
}
function signed(k, extra = {}) {
  const out = fresh("release");
  const r = R.signRelease({ exe: fakeExe(), version: "0.2.0", schema: 9, notes: NOTES, key: k.key, keyPurpose: k.purpose, keyIdValue: k.key_id, publicHex: k.public, out, ...extra });
  return { ...r, out };
}
const K = testKey();

test("a test key is marked, encrypted, and only opens with its passphrase", () => {
  assert.match(K.key_id, /^test-[0-9a-f]{16}$/);
  const file = readFileSync(K.path, "utf8");
  assert.equal(JSON.parse(file).purpose, "test");
  assert.ok(!file.includes("PRIVATE KEY"), "no plaintext PEM in the key file");
  assert.throws(() => R.unlockKey(K.path, "wrong passphrase!!"), /wrong passphrase/);
  // Flipping the stored purpose breaks the authenticated encryption, so a test key can't be relabelled.
  const f = JSON.parse(file);
  const relabelled = fresh("relabel") + ".json";
  writeFileSync(relabelled, JSON.stringify({ ...f, purpose: "release", key_id: R.keyId(f.public, "release") }));
  assert.throws(() => R.unlockKey(relabelled, PASS), /wrong passphrase, or the key file was changed/);
});

test("keygen refuses short passphrases, overwrites, and the repository folder", () => {
  assert.throws(() => R.keygen({ out: fresh("k"), passphrase: "short", purpose: "test" }), /at least 12/);
  assert.throws(() => R.keygen({ out: K.path, passphrase: PASS, purpose: "test" }), /overwrite/);
  assert.throws(() => R.keygen({ out: join(R.REPO_ROOT, "signing.json"), passphrase: PASS, purpose: "test" }), /inside the AltHarbor repository/);
});

test("a signed synthetic release verifies, and the folder holds exactly three files", () => {
  const r = signed(K);
  assert.equal(r.version, "0.2.0");
  assert.equal(r.key_purpose, "test");
  assert.deepEqual(readdirSync(r.out).sort(), [R.MANIFEST, R.SIGNATURE, "altharbor-0.2.0-windows-x64.exe"].sort());
  const exe = readFileSync(join(r.out, r.file.name));
  assert.equal(r.file.sha256, createHash("sha256").update(exe).digest("hex"));
  const sig = Buffer.from(readFileSync(join(r.out, R.SIGNATURE), "utf8").trim(), "base64");
  assert.equal(sig.length, 64, "P1363 r‖s, as Windows CNG verifies it");
});

test("verify refuses every tampering", () => {
  const cases = {
    "a changed exe": (d, m) => { const p = join(d, m.file.name); const b = readFileSync(p); b[100] ^= 1; writeFileSync(p, b); },
    "a changed manifest": (d) => { const p = join(d, R.MANIFEST); writeFileSync(p, readFileSync(p, "utf8").replace('"0.2.0"', '"9.9.9"')); },
    "a swapped signature": (d) => { const other = signed(K); copyFileSync(join(other.out, R.SIGNATURE), join(d, R.SIGNATURE)); },
    "an extra file": (d) => writeFileSync(join(d, "extra.txt"), "x"),
    "a truncated exe": (d, m) => { const p = join(d, m.file.name); writeFileSync(p, readFileSync(p).subarray(0, 100)); },
  };
  const want = { "a changed exe": /SHA-256/, "a changed manifest": /signature/, "a swapped signature": /signature/, "an extra file": /exactly/, "a truncated exe": /size/ };
  for (const [what, tamper] of Object.entries(cases)) {
    const r = signed(K);
    tamper(r.out, r);
    assert.throws(() => R.verifyRelease({ dir: r.out, publicHex: K.public }), want[what], what);
  }
  const r = signed(K);
  assert.throws(() => R.verifyRelease({ dir: r.out, publicHex: testKey().public }), /signature/, "another key");
});

test("signing refuses bad input", () => {
  const base = { schema: 9, notes: NOTES, key: K.key, keyPurpose: "test", keyIdValue: K.key_id, publicHex: K.public };
  assert.throws(() => R.signRelease({ ...base, exe: fakeExe(), version: "v0.2", out: fresh("o") }), /X\.Y\.Z/);
  const notExe = fresh("plain") + ".exe";
  writeFileSync(notExe, "hello");
  assert.throws(() => R.signRelease({ ...base, exe: notExe, version: "0.2.0", out: fresh("o") }), /not a Windows executable/);
  assert.throws(() => R.signRelease({ ...base, exe: fakeExe(), version: "0.2.0", notes: {}, out: fresh("o") }), /empty/);
  assert.throws(() => R.signRelease({ ...base, exe: fakeExe(), version: "0.2.0", notes: { secret: ["x"] }, out: fresh("o") }), /unknown section/);
  const used = signed(K).out;
  assert.throws(() => R.signRelease({ ...base, exe: fakeExe(), version: "0.2.0", out: used }), /isn't empty/);
});

test("signing refuses an exe whose embedded identity or version doesn't match", () => {
  const base = { version: "0.2.0", schema: 9, notes: NOTES, key: K.key, keyPurpose: "test", keyIdValue: K.key_id, publicHex: K.public };
  const cases = {
    "another version everywhere": [fakeExe("0.1.0"), /product version is "0\.1\.0"/],
    "another product": [fakeExe("0.2.0", { strings: { ...ID("0.2.0").strings, ProductName: "RoALT" } }), /product name is "RoALT"/],
    "no product name": [fakeExe("0.2.0", { strings: { ProductVersion: "0.2.0", FileVersion: "0.2.0" } }), /product name is null/],
    "text right, numeric wrong": [fakeExe("0.2.0", { fixedFile: "0.1.9.0" }), /numeric file version is 0\.1\.9\.0/],
    "numeric product wrong": [fakeExe("0.2.0", { fixedProduct: "1.0.0.0" }), /numeric product version is 1\.0\.0\.0/],
    "no version resource": [fakeExe("0.2.0", { noVersion: true }), /no readable version information/],
  };
  for (const [what, [exe, why]] of Object.entries(cases)) {
    const out = fresh("o");
    assert.throws(() => R.signRelease({ ...base, exe, out }), why, what);
    assert.ok(!readdirSync(TMP).includes(out) || readdirSync(out).length === 0, `${what}: nothing written`);
  }
  // Truncated in the middle of the headers: refused, not crashed.
  const cut = fresh("cut") + ".exe";
  writeFileSync(cut, readFileSync(fakeExe()).subarray(0, 300));
  assert.throws(() => R.signRelease({ ...base, exe: cut, out: fresh("o") }), /no readable version information/);
  // Positive control: the matching identity signs.
  assert.equal(R.signRelease({ ...base, exe: fakeExe("0.2.0"), out: fresh("o") }).version, "0.2.0");
});

test("verify refuses a correctly signed manifest whose exe is another version", () => {
  // As if signed by a tool without the identity check: hash and signature are right, the exe says 0.1.0.
  const dir = fresh("hand");
  mkdirSync(dir);
  const exe = readFileSync(fakeExe("0.1.0"));
  const name = R.exeName("0.2.0");
  writeFileSync(join(dir, name), exe);
  const m = Buffer.from(JSON.stringify({ format: R.MANIFEST_FORMAT, product: R.PRODUCT, channel: R.CHANNEL, platform: R.PLATFORM, version: "0.2.0", schema: 9, released: "2026-11-14", notes: { ...NOTES, improved: [], removed: [] }, file: { name, size: exe.length, sha256: createHash("sha256").update(exe).digest("hex") }, key_id: K.key_id, key_purpose: "test" }, null, 2) + "\n");
  writeFileSync(join(dir, R.MANIFEST), m);
  writeFileSync(join(dir, R.SIGNATURE), R.signManifest(m, K.key).toString("base64") + "\n");
  assert.throws(() => R.verifyRelease({ dir, publicHex: K.public }), /isn't AltHarbor 0\.2\.0/);
});

test("the version reader reads the real build's identity when one exists", { skip: !existsSync(REAL) }, () => {
  const info = readVersionInfo(readFileSync(REAL));
  assert.equal(info.strings.ProductName, "AltHarbor");
  assert.equal(info.strings.ProductVersion, R.sourceVersion());
  assert.equal(info.fileVersion, `${R.sourceVersion()}.0`);
});

test("the manifest signature is domain-separated", () => {
  const r = signed(K);
  const m = readFileSync(join(r.out, R.MANIFEST));
  const sig = Buffer.from(readFileSync(join(r.out, R.SIGNATURE), "utf8").trim(), "base64");
  assert.ok(R.checkSignature(m, sig, K.public));
  // The same bytes without the domain prefix don't verify, so the signature can't be replayed elsewhere.
  const bare = R.signManifest(Buffer.alloc(0), K.key);
  assert.ok(!R.checkSignature(Buffer.from(R.DOMAIN), bare, K.public));
});

test("publish is a dry run by default and never publishes a test-key release", () => {
  const r = signed(K);
  const calls = [];
  const run = (a) => { calls.push(a); return { status: 0, stdout: "PRIVATE\n" }; };
  const dry = R.publish({ dir: r.out, publicHex: K.public, repo: "owner/releases", allowTestKey: true, run });
  assert.equal(dry.published, false);
  assert.equal(calls.length, 0, "a dry run calls nothing");
  assert.throws(() => R.publish({ dir: r.out, publicHex: K.public, repo: "owner/releases", yes: true, run }), /test key/);
  assert.equal(calls.length, 0);
  assert.throws(() => R.publish({ dir: r.out, publicHex: K.public, repo: "not a repo", yes: true, allowTestKey: true, run }), /owner\/name/);
});

test("publish checks the repository is private before creating the release", () => {
  const r = signed(K);
  const pub = [];
  const publicRepo = (a) => { pub.push(a); return { status: 0, stdout: "PUBLIC\n" }; };
  assert.throws(() => R.publish({ dir: r.out, publicHex: K.public, repo: "owner/releases", yes: true, allowTestKey: true, run: publicRepo }), /not a private repository/);
  assert.equal(pub.length, 1, "only the visibility check ran");
  // Positive control: a private repository gets exactly the three verified files.
  const calls = [];
  const priv = (a) => { calls.push(a); return { status: 0, stdout: "PRIVATE\n" }; };
  const ok = R.publish({ dir: r.out, publicHex: K.public, repo: "owner/releases", yes: true, allowTestKey: true, run: priv });
  assert.equal(ok.published, true);
  assert.deepEqual(calls[0].slice(0, 3), ["repo", "view", "owner/releases"]);
  const create = calls[1];
  assert.deepEqual(create.slice(0, 3), ["release", "create", "v0.2.0"]);
  assert.equal(create.filter((x) => x.startsWith(r.out)).length, 3);
  assert.ok(!create.some((x) => x.includes(K.path)), "the key file is never uploaded");
});

test("the source version, schema and What's New notes are read from the repository", async () => {
  const v = R.sourceVersion();
  assert.match(v, /^\d+\.\d+\.\d+$/);
  assert.ok(R.sourceSchema() >= 9);
  const notes = await R.sourceNotes(v);
  assert.ok(R.KINDS.some((k) => notes[k].length));
  await assert.rejects(R.sourceNotes("99.0.0"), /no What's New entry/);
});

/** A throwaway source tree holding only what `signFromSource` reads: the version files, the migrations and one
 * What's New entry for `version`. */
function sourceTree(version, entry) {
  const root = fresh("source");
  mkdirSync(join(root, "src-tauri", "src", "storage"), { recursive: true });
  mkdirSync(join(root, "src", "features", "whatsnew"), { recursive: true });
  writeFileSync(join(root, "package.json"), JSON.stringify({ version }));
  writeFileSync(join(root, "src-tauri", "tauri.conf.json"), JSON.stringify({ version }));
  writeFileSync(join(root, "src-tauri", "Cargo.toml"), `[package]\nversion = "${version}"\n`);
  writeFileSync(join(root, "src-tauri", "src", "storage", "mod.rs"), `M::up("a"), M::up("b")`);
  writeFileSync(join(root, "src", "features", "whatsnew", "notes.ts"), `export const NOTES = ${JSON.stringify([{ version, ...entry }])};\n`);
  return root;
}

test("sign stamps the What's New date, not the UTC date it runs on (7 pm Eastern is already tomorrow in UTC)", async () => {
  const root = sourceTree("0.2.2", { date: "2026-11-26", changes: [{ kind: "fixed", text: "Synthetic rollover note." }] });
  mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-11-27T00:28:00Z") });
  try {
    assert.equal(new Date().toISOString().slice(0, 10), "2026-11-27", "the clock is past the UTC rollover");
    const r = await R.signFromSource({ exe: fakeExe("0.2.2"), keyPath: K.path, out: fresh("rollover"), passphrase: async () => PASS, root });
    assert.equal(r.released, "2026-11-26");
    assert.equal(JSON.parse(readFileSync(join(r.dir, R.MANIFEST), "utf8")).released, "2026-11-26");
    assert.deepEqual(r.notes.fixed, ["Synthetic rollover note."]);
  } finally {
    mock.timers.reset();
  }
});

test("sign stops before the key file when the version's What's New entry has no valid date", async () => {
  for (const date of [undefined, "", "Nov 26, 2026", "2026-11-31", "2026-2-1"]) {
    const root = sourceTree("0.2.2", { date, changes: [{ kind: "fixed", text: "Synthetic." }] });
    const out = fresh("no-date");
    let asked = false;
    // The key path doesn't exist: reaching it would fail differently (ENOENT), so the date is checked first.
    await assert.rejects(R.signFromSource({ exe: fakeExe("0.2.2"), keyPath: join(TMP, "no-such-key.json"), out, passphrase: async () => ((asked = true), PASS), root }), /has no valid date \(YYYY-MM-DD\)/);
    assert.ok(!asked && !existsSync(out), `nothing asked or written for ${JSON.stringify(date)}`);
  }
});

test("the command line never prints the private key or passphrase", () => {
  const out = fresh("cli-key") + ".json";
  const env = { ...process.env, ALTHARBOR_SIGNING_PASSPHRASE: PASS };
  const p = spawnSync(process.execPath, [join(import.meta.dirname, "release-tool.mjs"), "keygen", "--out", out, "--test"], { env, encoding: "utf8" });
  assert.equal(p.status, 0, p.stderr);
  const f = JSON.parse(readFileSync(out, "utf8"));
  const printed = p.stdout + p.stderr;
  assert.ok(printed.includes(f.public) && printed.includes("Purpose: test"));
  assert.ok(!printed.includes(PASS) && !printed.includes(f.private) && !printed.includes("PRIVATE KEY"));
  const bad = spawnSync(process.execPath, [join(import.meta.dirname, "release-tool.mjs"), "verify", "--dir", TMP, "--public", f.public], { encoding: "utf8" });
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /^Refused:/);
});

test("a release key's passphrase is only ever typed at a masked prompt in a real terminal", () => {
  const ENV = { ALTHARBOR_SIGNING_PASSPHRASE: PASS };
  assert.throws(() => R.passphraseSource({ env: ENV, tty: true, test: false }), /only for test keys/);
  assert.throws(() => R.passphraseSource({ env: {}, tty: false, test: false }), /needs a terminal/);
  assert.throws(() => R.passphraseSource({ env: {}, tty: false, test: true }), /needs a terminal/);
  assert.equal(R.passphraseSource({ env: {}, tty: true, test: false }), "prompt");
  assert.equal(R.passphraseSource({ env: ENV, tty: false, test: true }), "env", "automated tests keep using test keys");
  // The command line: a release key with the variable set is refused before any file is written.
  const out = fresh("cli-release-key") + ".json";
  const p = spawnSync(process.execPath, [join(import.meta.dirname, "release-tool.mjs"), "keygen", "--out", out], { env: { ...process.env, ...ENV }, encoding: "utf8" });
  assert.equal(p.status, 1);
  assert.match(p.stderr, /only for test keys/);
  assert.ok(!existsSync(out));
  // Piped input (no terminal) is refused too.
  const piped = spawnSync(process.execPath, [join(import.meta.dirname, "release-tool.mjs"), "keygen", "--out", out], { input: `${PASS}\n${PASS}\n`, env: { ...process.env, ALTHARBOR_SIGNING_PASSPHRASE: "" }, encoding: "utf8" });
  assert.equal(piped.status, 1);
  assert.match(piped.stderr, /needs a terminal/);
  assert.ok(!existsSync(out));
});

// A fixed off-curve key in the tool's 128-hex X‖Y form: P-256's base point G with y + 1. For G's x only
// y and p − y are on the curve, so this never is. (Changing a random key's first digit to "6" left the
// key valid whenever that digit was already 6, about one run in 16.)
const P256_G_X = "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";
const P256_G_PUBLIC_HEX = P256_G_X + "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";
const OFF_CURVE_PUBLIC_HEX = P256_G_X + "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f6";

test("the off-curve fixture has the public-key form but is not a point on P-256", () => {
  assert.match(OFF_CURVE_PUBLIC_HEX, /^[0-9a-f]{128}$/);
  // The curve equation, independently of node and of release-tool: y² = x³ − 3x + b (mod p).
  const p = 0xffffffff00000001000000000000000000000000ffffffffffffffffffffffffn;
  const b = 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604bn;
  const onCurve = (h) => {
    const [x, y] = [BigInt("0x" + h.slice(0, 64)), BigInt("0x" + h.slice(64))];
    return (y * y - (x * x * x - 3n * x + b)) % p === 0n;
  };
  assert.ok(onCurve(P256_G_PUBLIC_HEX), "control: G is on the curve");
  assert.ok(!onCurve(OFF_CURVE_PUBLIC_HEX), "the fixture is off the curve");
  // And node's own point validation agrees (G accepted, the fixture refused).
  const asJwk = (h) => ({ key: { kty: "EC", crv: "P-256", x: Buffer.from(h.slice(0, 64), "hex").toString("base64url"), y: Buffer.from(h.slice(64), "hex").toString("base64url") }, format: "jwk" });
  assert.doesNotThrow(() => createPublicKey(asJwk(P256_G_PUBLIC_HEX)));
  assert.throws(() => createPublicKey(asJwk(OFF_CURVE_PUBLIC_HEX)));
});

test("a public key that isn't a point on P-256 is refused cleanly", () => {
  assert.throws(() => R.verifyRelease({ dir: signed(K).out, publicHex: OFF_CURVE_PUBLIC_HEX }), (e) => e instanceof R.ReleaseError && /not a valid P-256 public key/.test(e.message));
});

test("the masked prompt shows one * per character and never the characters", () => {
  let st = { text: "", done: false, cancelled: false };
  const feed = (chunk) => {
    const r = R.maskedKeys(st, chunk);
    st = r.state;
    return r.echo;
  };
  assert.equal(feed("ab"), "**");
  assert.equal(feed("\x7f"), "\b \b", "Backspace removes one");
  assert.equal(feed("\x1b[200~xyz\x1b[201~"), "***", "a bracketed paste counts its characters only");
  assert.equal(feed("\x1b[A"), "", "arrow keys are ignored");
  assert.equal(feed("\r"), "");
  assert.deepEqual(st, { text: "axyz", done: true, cancelled: false });
  st = { text: "", done: false, cancelled: false };
  feed("secret\x03");
  assert.equal(st.cancelled, true, "Ctrl+C cancels");
});

test("writes an interop vector the Rust verifier checks (self_update::tests)", { skip: !process.env.ALTHARBOR_WRITE_VECTOR }, () => {
  const r = signed(K);
  const m = readFileSync(join(r.out, R.MANIFEST));
  const sig = readFileSync(join(r.out, R.SIGNATURE), "utf8").trim();
  writeFileSync(process.env.ALTHARBOR_WRITE_VECTOR, JSON.stringify({ note: "Synthetic: disposable test key, synthetic exe. Written by scripts/release/release-tool.test.mjs.", public: K.public, key_id: K.key_id, domain: R.DOMAIN, manifest: m.toString("base64"), sig }, null, 2) + "\n");
});

// ---- Audit 2026-11-16 ----------------------------------------------------------------------

/** A hand-made release folder (valid unless `change` edits the manifest) signed with `k`. */
function handMade(k, change = () => {}) {
  const dir = fresh("hand");
  mkdirSync(dir);
  const exe = readFileSync(fakeExe("0.2.0"));
  const name = R.exeName("0.2.0");
  writeFileSync(join(dir, name), exe);
  const manifest = { format: R.MANIFEST_FORMAT, product: R.PRODUCT, channel: R.CHANNEL, platform: R.PLATFORM, version: "0.2.0", schema: 9, released: "2026-11-14", notes: { added: ["Synthetic."], improved: [], fixed: [], removed: [] }, file: { name, size: exe.length, sha256: createHash("sha256").update(exe).digest("hex") }, key_id: k.key_id, key_purpose: k.purpose };
  change(manifest);
  const m = Buffer.from(JSON.stringify(manifest, null, 2) + "\n");
  writeFileSync(join(dir, R.MANIFEST), m);
  writeFileSync(join(dir, R.SIGNATURE), R.signManifest(m, k.key).toString("base64") + "\n");
  return dir;
}

test("audit: verify refuses every signed manifest the app's own verifier would refuse", () => {
  assert.equal(R.verifyRelease({ dir: handMade(K), publicHex: K.public }).version, "0.2.0", "positive control");
  const cases = {
    "unknown key purpose": (m) => { m.key_purpose = "nightly"; },
    "release purpose with a test key id": (m) => { m.key_purpose = "release"; },
    "schema as text": (m) => { m.schema = "9"; },
    "schema not whole": (m) => { m.schema = 9.5; },
    "release date": (m) => { m.released = "yesterday"; },
    "unknown field": (m) => { m.extra = true; },
    "unknown file field": (m) => { m.file.url = "https://example.invalid/x"; },
    "a notes section missing": (m) => { delete m.notes.removed; },
    "too many notes": (m) => { m.notes.fixed = Array.from({ length: 201 }, (_, i) => `Note ${i}`); },
    "hash not hex": (m) => { m.file.sha256 = "z".repeat(64); },
    "product not text": (m) => { m.product = ["AltHarbor"]; },
  };
  for (const [what, change] of Object.entries(cases)) {
    assert.throws(() => R.verifyRelease({ dir: handMade(K, change), publicHex: K.public }), R.ReleaseError, what);
  }
});

test("audit: the app's channel is read from its source", () => {
  const ch = R.sourceChannel();
  assert.match(ch.public, /^[0-9a-f]{128}$/);
  assert.equal(ch.key_id, R.keyId(ch.public, "release"), "the key id is that public key's");
  assert.match(ch.repo, /^[\w.-]+\/[\w.-]+$/);
});

test("audit: publishing checks the key the app trusts, not just the one typed", () => {
  // A release key that is not AltHarbor's: validly signed, but no installed app would accept it.
  const made = R.keygen({ out: fresh("other-release-key") + ".json", passphrase: PASS, purpose: "release" });
  const other = { ...made, ...R.unlockKey(made.path, PASS) };
  const dir = handMade(other);
  assert.equal(R.verifyRelease({ dir, publicHex: other.public }).key_purpose, "release", "it verifies with its own key");
  const calls = [];
  const run = (a) => { calls.push(a); return { status: 0, stdout: "PRIVATE\n" }; };
  for (const yes of [false, true]) {
    assert.throws(() => R.publish({ dir, publicHex: other.public, repo: "owner/releases", yes, run }), /isn't the key AltHarbor trusts/, `yes=${yes}`);
  }
  assert.equal(calls.length, 0, "nothing was asked of gh");
  // Positive control: with that key as the app's channel key, the same folder publishes.
  const ok = R.publish({ dir, publicHex: other.public, repo: "owner/releases", yes: true, run, channel: { public: other.public, key_id: other.key_id, repo: "owner/releases" } });
  assert.equal(ok.published, true);
  // Another repository than the channel's: refused before anything is asked of gh, dry run included.
  const before = calls.length;
  for (const yes of [false, true]) {
    assert.throws(() => R.publish({ dir, repo: "owner/somewhere-else", yes, run, channel: { public: other.public, key_id: other.key_id, repo: "owner/releases" } }), /isn't AltHarbor's release repository/, `yes=${yes}`);
  }
  assert.equal(calls.length, before, "nothing was asked of gh");
  // No key typed: the channel's is used.
  assert.equal(R.publish({ dir, repo: "owner/releases", run, channel: { public: other.public, key_id: other.key_id, repo: "owner/releases" } }).published, false);
});

test("audit: this reader and the app's reader judge the shared crafted exes alike", () => {
  const file = join(R.REPO_ROOT, "docs", "research", "fixtures", "pe-identity-cases.json");
  const cases = JSON.parse(readFileSync(file, "utf8"));
  assert.deepEqual(cases, identityCases(), "the fixture file is what identityCases() makes (regenerate it when a case changes)");
  assert.ok(cases.length >= 10);
  for (const c of cases) {
    const verdict = identityProblems(Buffer.from(c.exe, "base64"), R.PRODUCT, c.version).length === 0 ? "ok" : "refuse";
    assert.equal(verdict, c.expect, c.name);
  }
});

const MANIFEST_CASES = join(R.REPO_ROOT, "docs", "research", "fixtures", "manifest-cases.json");

/** Signed manifests (throwaway test key) with the verdict both verifiers must give. Written once with
 * ALTHARBOR_WRITE_FIXTURES=1; the app's test (manifest.rs) reads the same file. */
function manifestCases() {
  const k = testKey();
  const base = () => ({ format: R.MANIFEST_FORMAT, product: R.PRODUCT, channel: R.CHANNEL, platform: R.PLATFORM, version: "0.2.0", schema: 9, released: "2026-11-14", notes: { added: ["Synthetic."], improved: [], fixed: [], removed: [] }, file: { name: R.exeName("0.2.0"), size: 4096, sha256: "ab".repeat(32) }, key_id: k.key_id, key_purpose: "test" });
  const changes = {
    "valid": [() => {}, "ok"],
    "upper-case hash": [(m) => { m.file.sha256 = "AB".repeat(32); }, "ok"],
    "no notes at all": [(m) => { m.notes.added = []; }, "tool-only-refuse"],
    "unknown key purpose": [(m) => { m.key_purpose = "nightly"; }, "refuse"],
    "release purpose with a test key id": [(m) => { m.key_purpose = "release"; }, "refuse"],
    "another product": [(m) => { m.product = "RoALT"; }, "refuse"],
    "another channel": [(m) => { m.channel = "beta"; }, "refuse"],
    "another platform": [(m) => { m.platform = "windows-arm64"; }, "refuse"],
    "version with a v": [(m) => { m.version = "v0.2.0"; m.file.name = R.exeName("v0.2.0"); }, "refuse"],
    "schema as text": [(m) => { m.schema = "9"; }, "refuse"],
    "schema not whole": [(m) => { m.schema = 9.5; }, "refuse"],
    "release date": [(m) => { m.released = "yesterday"; }, "refuse"],
    "unknown field": [(m) => { m.extra = true; }, "refuse"],
    "unknown file field": [(m) => { m.file.url = "https://example.invalid/x"; }, "refuse"],
    "a notes section missing": [(m) => { delete m.notes.removed; }, "refuse"],
    "an empty note": [(m) => { m.notes.fixed = [" "]; }, "refuse"],
    "a note of 601 characters": [(m) => { m.notes.fixed = ["x".repeat(601)]; }, "refuse"],
    "201 notes": [(m) => { m.notes.fixed = Array.from({ length: 201 }, (_, i) => `Note ${i}`); }, "refuse"],
    "another file name": [(m) => { m.file.name = "altharbor.exe"; }, "refuse"],
    "size 0": [(m) => { m.file.size = 0; }, "refuse"],
    "size over the cap": [(m) => { m.file.size = R.MAX_EXE + 1; }, "refuse"],
    "hash not hex": [(m) => { m.file.sha256 = "z".repeat(64); }, "refuse"],
    "hash too short": [(m) => { m.file.sha256 = "ab".repeat(31); }, "refuse"],
  };
  const cases = Object.entries(changes).map(([name, [change, expect]]) => {
    const m = base();
    change(m);
    const bytes = Buffer.from(JSON.stringify(m, null, 2) + "\n");
    return { name, expect, manifest: bytes.toString("base64"), sig: R.signManifest(bytes, k.key).toString("base64") };
  });
  return { public: k.public, key_id: k.key_id, note: "tool-only-refuse: the app accepts it (a release may carry no notes), the release tool refuses to sign or publish it", cases };
}

test("audit: this verifier and the app's give the shared signed manifests the same verdicts", () => {
  if (process.env.ALTHARBOR_WRITE_FIXTURES === "1") writeFileSync(MANIFEST_CASES, JSON.stringify(manifestCases(), null, 1) + "\n");
  const f = JSON.parse(readFileSync(MANIFEST_CASES, "utf8"));
  assert.ok(f.cases.length >= 20);
  for (const c of f.cases) {
    let verdict = "ok";
    try {
      R.verifyManifest(Buffer.from(c.manifest, "base64"), Buffer.from(c.sig), f.public);
    } catch (e) {
      if (!(e instanceof R.ReleaseError)) throw e;
      verdict = "refuse";
    }
    assert.equal(verdict, c.expect === "ok" ? "ok" : "refuse", c.name);
  }
});
test("sign refuses embedded build identities before creating output", () => {
  const identity = process.env.USERPROFILE || process.env.HOME;
  for (const encoding of ["utf8", "utf16le"]) {
    for (const value of [identity.replaceAll("\\", "/"), identity.split(/[\\/]/).at(-1).toUpperCase()]) {
      const exe = fakeExe();
      writeFileSync(exe, Buffer.from(value, encoding), { flag: "a" });
      assert.throws(() => signed(K, { exe }), /build identity/);
    }
  }
});
