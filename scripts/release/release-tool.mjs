#!/usr/bin/env node
// AltHarbor's local release tooling: signing key, signed release manifest, verify, publish.
//
//   node scripts/release/release-tool.mjs keygen  --out <file outside this repo> [--test]
//   node scripts/release/release-tool.mjs sign    --exe <built exe> --key <key file> --out <new folder>
//   node scripts/release/release-tool.mjs verify  --dir <release folder> --public <128 hex digits>
//   node scripts/release/release-tool.mjs publish --dir <release folder> --repo <owner/name> [--public <hex>] [--yes]
//
// Everything runs on this PC. The private key is stored encrypted (scrypt + AES-256-GCM) with a
// passphrase typed at a masked prompt in a real terminal (ALTHARBOR_SIGNING_PASSPHRASE works for
// test keys only, for automated tests); it is never printed, logged or passed on a command line. `publish` is a dry run unless --yes is given, refuses test
// keys, a release not signed with the key compiled into the app (`CHANNEL` in src-tauri/src/self_update/mod.rs),
// and, for a test key, a repository that isn't private. AltHarbor's own release repository is public.
import { createCipheriv, createDecipheriv, createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomBytes, scryptSync, sign, verify } from "node:crypto";
import { closeSync, copyFileSync, existsSync, fsyncSync, mkdirSync, openSync, readdirSync, readFileSync, writeSync } from "node:fs";
import { homedir, userInfo } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { identityProblems } from "./pe-version.mjs";

export const KEY_FORMAT = "altharbor-signing-key-v1";
export const MANIFEST_FORMAT = "altharbor-manifest-v1";
export const MANIFEST = "altharbor-manifest.json";
export const SIGNATURE = "altharbor-manifest.json.sig";
/** Signed before the manifest bytes, so a manifest signature can never pass as any other AltHarbor signature. */
export const DOMAIN = `${MANIFEST_FORMAT}\n`;
export const PRODUCT = "AltHarbor";
export const CHANNEL = "stable";
export const PLATFORM = "windows-x64";
export const MAX_EXE = 200_000_000; // the app's own download cap
export const KINDS = ["added", "improved", "fixed", "removed"];
const MIN_PASSPHRASE = 12;
const SCRYPT = { N: 1 << 17, r: 8, p: 1 };
const HERE = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(HERE, "..", "..");

export class ReleaseError extends Error {}
const fail = (why) => { throw new ReleaseError(why); };

const VERSION = /^(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})$/;
export const exeName = (version) => `altharbor-${version}-windows-x64.exe`;
const hex = (b) => Buffer.from(b).toString("hex");
const sha256 = (b) => createHash("sha256").update(b).digest("hex");

/** The key id a public key is pinned by: `test-…` for a test key, `ah-…` for a release key. */
export function keyId(publicHex, purpose) {
  return `${purpose === "test" ? "test" : "ah"}-${sha256(Buffer.from(publicHex, "hex")).slice(0, 16)}`;
}

function inside(parent, child) {
  const r = relative(parent, child);
  return r === "" || (!r.startsWith("..") && !isAbsolute(r));
}

/** Writes `bytes` to a new file (never over an existing one) and flushes it to disk. */
function writeNew(path, bytes) {
  const fd = openSync(path, "wx");
  try {
    writeSync(fd, bytes);
    fsyncSync(fd);
  } finally {
    closeSync(fd);
  }
}

function aad(rec) {
  return Buffer.from(`${rec.format}\n${rec.purpose}\n${rec.key_id}\n${rec.public}`);
}

/**
 * A new P-256 signing key, encrypted with `passphrase`, written to `out` (a new file outside this
 * repository). Returns only public facts.
 */
export function keygen({ out, passphrase, purpose = "release", repoRoot = REPO_ROOT }) {
  if (purpose !== "release" && purpose !== "test") fail(`unknown key purpose: ${purpose}`);
  if (typeof passphrase !== "string" || passphrase.length < MIN_PASSPHRASE) fail(`the passphrase needs at least ${MIN_PASSPHRASE} characters`);
  const path = resolve(out);
  if (inside(resolve(repoRoot), path)) fail("refusing to write a signing key inside the AltHarbor repository; choose a folder outside it");
  if (existsSync(path)) fail(`refusing to overwrite ${path}`);
  const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
  const jwk = publicKey.export({ format: "jwk" });
  const pub = hex(Buffer.concat([Buffer.from(jwk.x, "base64url"), Buffer.from(jwk.y, "base64url")]));
  if (pub.length !== 128) fail("unexpected public key size");
  const rec = { format: KEY_FORMAT, purpose, key_id: keyId(pub, purpose), public: pub };
  const salt = randomBytes(16);
  const iv = randomBytes(12);
  const k = scryptSync(passphrase, salt, 32, { ...SCRYPT, maxmem: 256 * 1024 * 1024 });
  const c = createCipheriv("aes-256-gcm", k, iv);
  c.setAAD(aad(rec));
  const der = privateKey.export({ format: "der", type: "pkcs8" });
  const ct = Buffer.concat([c.update(der), c.final()]);
  der.fill(0);
  k.fill(0);
  const file = {
    ...rec,
    created: new Date().toISOString().slice(0, 10),
    kdf: { name: "scrypt", ...SCRYPT, salt: salt.toString("base64") },
    cipher: { name: "aes-256-gcm", iv: iv.toString("base64"), tag: c.getAuthTag().toString("base64") },
    private: ct.toString("base64"),
  };
  mkdirSync(dirname(path), { recursive: true });
  writeNew(path, JSON.stringify(file, null, 2) + "\n");
  return { path, purpose, key_id: rec.key_id, public: pub };
}

/** The key file's private key; fails on a wrong passphrase or any edit to the file. */
export function unlockKey(path, passphrase) {
  const f = JSON.parse(readFileSync(path, "utf8"));
  if (f.format !== KEY_FORMAT) fail("not an AltHarbor signing key file");
  if (!/^[0-9a-f]{128}$/.test(f.public ?? "") || f.key_id !== keyId(f.public, f.purpose)) fail("the key file's public key and key id don't match");
  if (f.kdf?.name !== "scrypt" || f.cipher?.name !== "aes-256-gcm") fail("unsupported key file encryption");
  const { N, r, p } = f.kdf;
  if (N > 1 << 20 || r > 16 || p > 4) fail("unsupported key file parameters");
  const k = scryptSync(passphrase, Buffer.from(f.kdf.salt, "base64"), 32, { N, r, p, maxmem: 1024 * 1024 * 1024 });
  const d = createDecipheriv("aes-256-gcm", k, Buffer.from(f.cipher.iv, "base64"));
  d.setAAD(aad(f));
  d.setAuthTag(Buffer.from(f.cipher.tag, "base64"));
  let der;
  try {
    der = Buffer.concat([d.update(Buffer.from(f.private, "base64")), d.final()]);
  } catch {
    fail("wrong passphrase, or the key file was changed");
  } finally {
    k.fill(0);
  }
  const key = createPrivateKey({ key: der, format: "der", type: "pkcs8" });
  der.fill(0);
  // The decrypted key must be the one the file claims.
  const jwk = createPublicKey(key).export({ format: "jwk" });
  const pub = hex(Buffer.concat([Buffer.from(jwk.x, "base64url"), Buffer.from(jwk.y, "base64url")]));
  if (pub !== f.public) fail("the key file's private and public halves don't match");
  return { key, purpose: f.purpose, key_id: f.key_id, public: f.public };
}

function publicKeyObject(publicHex) {
  if (!/^[0-9a-f]{128}$/i.test(publicHex ?? "")) fail("the public key must be 128 hex digits (P-256 X‖Y)");
  const b = Buffer.from(publicHex, "hex");
  try {
    return createPublicKey({ key: { kty: "EC", crv: "P-256", x: b.subarray(0, 32).toString("base64url"), y: b.subarray(32).toString("base64url") }, format: "jwk" });
  } catch {
    fail("that is not a valid P-256 public key");
  }
}

/** The 64-byte P1363 (r‖s) signature the app verifies with Windows CNG: SHA-256 over DOMAIN + manifest. */
export function signManifest(manifestBytes, key) {
  return sign("sha256", Buffer.concat([Buffer.from(DOMAIN), manifestBytes]), { key, dsaEncoding: "ieee-p1363" });
}

export function checkSignature(manifestBytes, sig, publicHex) {
  return sig.length === 64 && verify("sha256", Buffer.concat([Buffer.from(DOMAIN), manifestBytes]), { key: publicKeyObject(publicHex), dsaEncoding: "ieee-p1363" }, sig);
}

function checkNotes(notes) {
  if (!notes || typeof notes !== "object") fail("release notes are missing");
  const out = {};
  for (const k of KINDS) {
    const list = notes[k] ?? [];
    if (!Array.isArray(list) || list.some((t) => typeof t !== "string" || !t.trim() || t.length > 600)) fail(`release notes "${k}" must be a list of short texts`);
    out[k] = list;
  }
  if (Object.keys(notes).some((k) => !KINDS.includes(k))) fail("release notes have an unknown section");
  if (KINDS.every((k) => out[k].length === 0)) fail("release notes are empty");
  return out;
}

const MAX_MANIFEST = 64_000; // the app's caps (src-tauri/src/update/manifest.rs)
const MAX_SIG = 256;
const MAX_NOTES = 200;
const sameKeys = (o, keys) => o && typeof o === "object" && !Array.isArray(o) && Object.keys(o).sort().join() === [...keys].sort().join();

/**
 * The fields of a manifest exactly as the app's verifier (`manifest::verify`) accepts them: the same
 * keys and no others, the same types, key purpose, schema, date, notes and file limits. Keep the two
 * in step: a release this passes must never be one an installed AltHarbor refuses for its shape.
 */
function checkManifestShape(m) {
  const text = (v) => typeof v === "string";
  if (!sameKeys(m, ["format", "product", "channel", "platform", "version", "schema", "released", "notes", "file", "key_id", "key_purpose"])) fail("the manifest's fields aren't exactly the ones the app reads");
  if (![m.format, m.product, m.channel, m.platform, m.version, m.released, m.key_id, m.key_purpose].every(text)) fail("the manifest has a field of the wrong type");
  if (m.format !== MANIFEST_FORMAT || m.product !== PRODUCT || m.channel !== CHANNEL || m.platform !== PLATFORM) fail("the manifest is not for AltHarbor's stable Windows x64 channel");
  const prefix = { release: "ah-", test: "test-" }[m.key_purpose];
  if (!prefix || !m.key_id.startsWith(prefix)) fail("the manifest's key purpose and key id don't go together");
  if (!VERSION.test(m.version)) fail("the manifest's version is malformed");
  if (!Number.isSafeInteger(m.schema) || m.schema < 1) fail("the manifest's database schema must be a positive whole number");
  if (!/^\d{4}-\d{2}-\d{2}$/.test(m.released)) fail("the manifest's release date must be YYYY-MM-DD");
  if (!sameKeys(m.notes, KINDS)) fail("the manifest's notes must have exactly the sections added, improved, fixed, removed");
  const all = KINDS.flatMap((k) => (Array.isArray(m.notes[k]) ? m.notes[k] : fail(`release notes "${k}" must be a list`)));
  if (all.length > MAX_NOTES || all.some((t) => !text(t) || !t.trim() || [...t].length > 600)) fail("the manifest's release notes are too many, empty or too long");
  if (!sameKeys(m.file, ["name", "size", "sha256"]) || !text(m.file.name) || !text(m.file.sha256)) fail("the manifest's file entry is malformed");
  if (m.file.name !== exeName(m.version)) fail("the manifest names a different file");
  if (!Number.isSafeInteger(m.file.size) || m.file.size < 1 || m.file.size > MAX_EXE) fail("the manifest's file size is out of range");
  if (!/^[0-9a-fA-F]{64}$/.test(m.file.sha256)) fail("the manifest's file hash is malformed");
}

/**
 * The release channel compiled into the app (`CHANNEL` in src-tauri/src/self_update/mod.rs): the only
 * key an installed AltHarbor accepts, and the repository it reads.
 */
export function sourceChannel(root = REPO_ROOT) {
  const src = readFileSync(join(root, "src-tauri", "src", "self_update", "mod.rs"), "utf8");
  const block = /const CHANNEL: Option<&Channel> = Some\(&Channel \{([\s\S]*?)\n\}\);/.exec(src)?.[1];
  const get = (re) => re.exec(block ?? "")?.[1];
  const ch = { public: get(/public_key: "([0-9a-f]{128})"/), key_id: get(/key_id: "([^"]+)"/), repo: `${get(/owner: "([^"]+)"/)}/${get(/name: "([^"]+)" \}/)}` };
  if (!ch.public || !ch.key_id || ch.repo.includes("undefined")) fail("no release channel found in src-tauri/src/self_update/mod.rs");
  if (ch.key_id !== keyId(ch.public, "release")) fail("the app's channel key id isn't its public key's");
  return ch;
}

/** The version in Cargo.toml, package.json and tauri.conf.json; they must agree. */
export function sourceVersion(root = REPO_ROOT) {
  const cargo = /^version\s*=\s*"([^"]+)"/m.exec(readFileSync(join(root, "src-tauri", "Cargo.toml"), "utf8"))?.[1];
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
  const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;
  if (!cargo || cargo !== pkg || pkg !== conf) fail(`versions disagree: Cargo.toml ${cargo}, package.json ${pkg}, tauri.conf.json ${conf}`);
  return cargo;
}

/** The database schema the build migrates to: rusqlite_migration sets user_version to the number of migrations. */
export function sourceSchema(root = REPO_ROOT) {
  const src = readFileSync(join(root, "src-tauri", "src", "storage", "mod.rs"), "utf8");
  const n = src.match(/M::up\(/g)?.length ?? 0;
  if (n === 0) fail("no migrations found in storage/mod.rs");
  return n;
}

/** The What's New entry for `version`: its notes, grouped the way the manifest carries them, and its date, which
 * becomes the manifest's release date so the two always agree (a UTC "today" turned 2026-11-26 into -27 at 7 pm EST). */
export async function sourceRelease(version, root = REPO_ROOT) {
  const { NOTES } = await import(pathToFileURL(join(root, "src", "features", "whatsnew", "notes.ts")).href);
  const entry = NOTES.find((n) => n.version === version);
  if (!entry) fail(`no What's New entry for ${version} in src/features/whatsnew/notes.ts`);
  const date = entry.date;
  const real = typeof date === "string" && /^\d{4}-\d{2}-\d{2}$/.test(date) && new Date(`${date}T00:00:00Z`).toISOString().startsWith(date);
  if (!real) fail(`the What's New entry for ${version} has no valid date (YYYY-MM-DD): ${JSON.stringify(date)}`);
  const notes = Object.fromEntries(KINDS.map((k) => [k, []]));
  for (const c of entry.changes) notes[c.kind].push(c.text);
  return { notes, released: date };
}

/** The What's New entry for `version`, grouped the way the manifest carries notes. */
export const sourceNotes = async (version, root = REPO_ROOT) => (await sourceRelease(version, root)).notes;

/** Refuse mixed-case paths and unaligned UTF-16 strings anywhere in the PE. */
export function checkBuildIdentity(bytes) {
  const home = homedir();
  const names = [home, home.replaceAll("\\", "/"), home.split(/[\\/]/).at(-1), userInfo().username];
  // Include an overlap so identities spanning chunks and odd-aligned wide strings are checked.
  const needles = names.filter(Boolean).map((name) => name.toLowerCase());
  const overlap = Math.max(...needles.map((name) => Buffer.byteLength(name) * 2));
  const step = 64 * 1024;
  for (let i = 0; i < bytes.length; i += step) {
    const part = bytes.subarray(i, i + step + overlap);
    for (const text of [part.toString("utf8"), part.toString("utf16le"), part.subarray(1).toString("utf16le")]) {
      const lower = text.toLowerCase();
      if (needles.some((name) => lower.includes(name))) fail("executable contains the current user's build identity");
    }
  }
}

/**
 * Signs a release into the new folder `out`: the exe under its release name, the manifest and its
 * signature. Verifies the result before returning.
 */
export function signRelease({ exe, version, schema, notes, key, keyPurpose, keyIdValue, publicHex, out, released = new Date().toISOString().slice(0, 10) }) {
  if (!VERSION.test(version ?? "")) fail(`not a release version (X.Y.Z): ${version}`);
  if (!Number.isInteger(schema) || schema < 1) fail("the database schema must be a positive whole number");
  const bytes = readFileSync(exe);
  if (bytes.length < 2 || bytes[0] !== 0x4d || bytes[1] !== 0x5a) fail(`${exe} is not a Windows executable`);
  if (bytes.length > MAX_EXE) fail(`${exe} is larger than the app's ${MAX_EXE}-byte download cap`);
  checkBuildIdentity(bytes);
  checkIdentity(bytes, version);
  const dir = resolve(out);
  if (existsSync(dir) && readdirSync(dir).length) fail(`refusing to sign into a folder that isn't empty: ${dir}`);
  mkdirSync(dir, { recursive: true });
  const manifest = {
    format: MANIFEST_FORMAT,
    product: PRODUCT,
    channel: CHANNEL,
    platform: PLATFORM,
    version,
    schema,
    released,
    notes: checkNotes(notes),
    file: { name: exeName(version), size: bytes.length, sha256: sha256(bytes) },
    key_id: keyIdValue,
    key_purpose: keyPurpose,
  };
  const manifestBytes = Buffer.from(JSON.stringify(manifest, null, 2) + "\n");
  const sig = signManifest(manifestBytes, key);
  copyFileSync(exe, join(dir, exeName(version)));
  writeNew(join(dir, MANIFEST), manifestBytes);
  writeNew(join(dir, SIGNATURE), sig.toString("base64") + "\n");
  return verifyRelease({ dir, publicHex });
}

/**
 * `sign`: the exe signed as the source's version, with that version's What's New notes and date. Everything is read
 * from the source before the key file is opened, so a missing entry or date stops before any passphrase is asked.
 * `passphrase(test)` returns the key's passphrase; `test` is the key file's stated purpose.
 */
export async function signFromSource({ exe, keyPath, out, passphrase, root = REPO_ROOT }) {
  const version = sourceVersion(root);
  const { notes, released } = await sourceRelease(version, root);
  const schema = sourceSchema(root);
  // The file's stated purpose decides the prompt; unlockKey then proves it (it's bound into the encryption).
  const stated = JSON.parse(readFileSync(resolve(keyPath), "utf8")).purpose;
  const k = unlockKey(keyPath, await passphrase(stated === "test"));
  return signRelease({ exe, version, schema, notes, released, key: k.key, keyPurpose: k.purpose, keyIdValue: k.key_id, publicHex: k.public, out });
}

/**
 * The manifest alone, as the app's `manifest::verify` judges it: size caps, signature over the
 * exact bytes, then every field. Returns the parsed manifest. Both this and the app's verifier are
 * run over docs/research/fixtures/manifest-cases.json by their tests, so they can't drift apart unseen.
 */
export function verifyManifest(manifestBytes, sigText, publicHex) {
  if (manifestBytes.length > MAX_MANIFEST || sigText.length > MAX_SIG) fail("the manifest or its signature is larger than the app accepts");
  const sig = Buffer.from(sigText.toString("utf8").trim(), "base64");
  if (!checkSignature(manifestBytes, sig, publicHex)) fail("the manifest signature doesn't check out with this public key");
  let m;
  try {
    m = JSON.parse(manifestBytes.toString("utf8"));
  } catch {
    fail("the manifest is not readable JSON");
  }
  checkManifestShape(m);
  if (m.key_id !== keyId(publicHex.toLowerCase(), m.key_purpose)) fail("the manifest's key id isn't this public key's");
  checkNotes(m.notes);
  return m;
}

/** Everything the app will check, in the order it will check it. Throws on the first problem. */
export function verifyRelease({ dir, publicHex }) {
  publicKeyObject(publicHex);
  if (!existsSync(dir)) fail(`no such folder: ${dir}`);
  const names = readdirSync(dir).sort();
  if (!names.includes(MANIFEST) || !names.includes(SIGNATURE)) fail(`not a signed release folder (no ${MANIFEST} and ${SIGNATURE}): ${dir}`);
  const m = verifyManifest(readFileSync(join(dir, MANIFEST)), readFileSync(join(dir, SIGNATURE)), publicHex);
  const purpose = m.key_purpose;
  const expected = [MANIFEST, SIGNATURE, m.file.name].sort();
  if (names.join("\n") !== expected.join("\n")) fail(`the release folder must hold exactly ${expected.join(", ")}`);
  const exe = readFileSync(join(dir, m.file.name));
  if (exe.length !== m.file.size || exe.length > MAX_EXE) fail("the exe's size doesn't match the manifest");
  if (sha256(exe) !== m.file.sha256) fail("the exe's SHA-256 doesn't match the manifest");
  checkIdentity(exe, m.version);
  return { version: m.version, schema: m.schema, released: m.released, key_id: m.key_id, key_purpose: purpose, file: m.file, notes: m.notes, dir: resolve(dir) };
}

/** The exe's own version resource must say it is AltHarbor `version` (product and file, text and numeric). */
export function checkIdentity(exeBytes, version) {
  const problems = identityProblems(exeBytes, PRODUCT, version);
  if (problems.length) fail(`the exe isn't AltHarbor ${version}: ${problems.join("; ")}`);
}

export function releaseNotesText(notes) {
  const title = { added: "Added", improved: "Improved", fixed: "Fixed", removed: "Removed" };
  return KINDS.filter((k) => notes[k].length).map((k) => `### ${title[k]}\n${notes[k].map((t) => `- ${t}`).join("\n")}`).join("\n\n") + "\n";
}

/**
 * The `gh` calls that publish a verified release to AltHarbor's release repository. Dry run unless `yes`;
 * `run(args)` executes gh and returns { status, stdout }.
 */
export function publish({ dir, publicHex, repo, yes = false, allowTestKey = false, run, channel = sourceChannel() }) {
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo ?? "")) fail("the repository must be owner/name");
  // No key typed: the one the app trusts. A typed key still has to be that one (below).
  const r = verifyRelease({ dir, publicHex: publicHex ?? channel.public });
  if (r.key_purpose === "test" && !allowTestKey) fail("refusing to publish a release signed with a test key");
  // Dry run included: a release signed with any other key would be refused by every installed
  // AltHarbor, and as the latest release it would stop their updates until it was replaced.
  if (r.key_purpose !== "test" && (r.key_id !== channel.key_id || (publicHex ?? channel.public).toLowerCase() !== channel.public)) {
    fail(`refusing to publish: this release's signing key (${r.key_id}) isn't the key AltHarbor trusts (${channel.key_id})`);
  }
  // Installed copies read only the channel's repository: a release anywhere else never reaches them.
  if (r.key_purpose !== "test" && repo.toLowerCase() !== channel.repo.toLowerCase()) {
    fail(`refusing to publish: ${repo} isn't AltHarbor's release repository (${channel.repo})`);
  }
  const files = [MANIFEST, SIGNATURE, r.file.name].map((f) => join(r.dir, f));
  const create = ["release", "create", `v${r.version}`, ...files, "--repo", repo, "--title", `AltHarbor ${r.version}`, "--notes", releaseNotesText(r.notes)];
  if (!yes) return { published: false, commands: [["repo", "view", repo, "--json", "visibility", "--jq", ".visibility"], create] };
  const v = run(["repo", "view", repo, "--json", "visibility", "--jq", ".visibility"]);
  if (v.status !== 0) fail(`gh couldn't read ${repo}`);
  // The release repository is public: that is where installed copies read it without a token. A test
  // key's release still only goes to a private repository.
  const visibility = String(v.stdout).trim();
  if (visibility !== "PRIVATE" && !(visibility === "PUBLIC" && r.key_purpose !== "test")) fail(`refusing to publish: ${repo} is not a private repository`);
  const c = run(create);
  if (c.status !== 0) fail("gh release create failed; see its output above");
  return { published: true, commands: [create] };
}

// ---- command line -------------------------------------------------------------------------

function args(argv) {
  const o = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) o._.push(a);
    else if (["--test", "--yes"].includes(a)) o[a.slice(2)] = true;
    else o[a.slice(2)] = argv[++i];
  }
  return o;
}

/**
 * Where the passphrase may come from. ALTHARBOR_SIGNING_PASSPHRASE is for test keys only (the
 * automated tests); a release key's passphrase is typed at the masked prompt, which needs a real
 * terminal so it can't be piped in from a script or file.
 */
export function passphraseSource({ env, tty, test }) {
  const fromEnv = env.ALTHARBOR_SIGNING_PASSPHRASE;
  if (fromEnv && !test) fail("ALTHARBOR_SIGNING_PASSPHRASE is only for test keys; unset it and type a release key's passphrase at the prompt");
  if (fromEnv) return "env";
  if (!tty) fail("the passphrase prompt needs a terminal (no piped input); run this in a terminal window");
  return "prompt";
}

/**
 * One chunk of raw keyboard input for the masked prompt: the new state and what to echo (one `*`
 * per character, never the character). Enter finishes, Ctrl+C cancels, Backspace removes one;
 * bracketed-paste markers are dropped and other escape sequences (arrow keys) ignored.
 */
export function maskedKeys(state, chunk) {
  let { text, done, cancelled } = state;
  let echo = "";
  const keys = [...chunk.replace(/\x1b\[20[01]~/g, "")];
  for (let i = 0; i < keys.length && !done && !cancelled; i++) {
    const c = keys[i];
    if (c === "\r" || c === "\n") done = true;
    else if (c === "\x03") cancelled = true;
    else if (c === "\x7f" || c === "\b") {
      if (text) {
        text = [...text].slice(0, -1).join("");
        echo += "\b \b";
      }
    } else if (c === "\x1b") break;
    else if (c >= " ") {
      text += c;
      echo += "*";
    }
  }
  return { state: { text, done, cancelled }, echo };
}

async function askHidden(question) {
  const stdin = process.stdin;
  process.stdout.write(question);
  stdin.setRawMode(true);
  stdin.setEncoding("utf8");
  stdin.resume();
  const st = await new Promise((res) => {
    let state = { text: "", done: false, cancelled: false };
    const on = (chunk) => {
      const r = maskedKeys(state, chunk);
      state = r.state;
      process.stdout.write(r.echo);
      if (state.done || state.cancelled) {
        stdin.off("data", on);
        res(state);
      }
    };
    stdin.on("data", on);
  });
  stdin.setRawMode(false);
  stdin.pause();
  process.stdout.write("\n");
  if (st.cancelled) fail("cancelled");
  return st.text;
}

async function passphrase(confirm, test) {
  if (passphraseSource({ env: process.env, tty: !!(process.stdin.isTTY && process.stdout.isTTY), test }) === "env") return process.env.ALTHARBOR_SIGNING_PASSPHRASE;
  const p = await askHidden("Signing key passphrase: ");
  if (confirm && (await askHidden("Repeat the passphrase: ")) !== p) fail("the passphrases don't match");
  return p;
}

async function main(argv) {
  const o = args(argv);
  const need = (k) => o[k] ?? fail(`--${k} is required`);
  switch (o._[0]) {
    case "keygen": {
      const r = keygen({ out: need("out"), passphrase: await passphrase(true, !!o.test), purpose: o.test ? "test" : "release" });
      console.log(`Signing key written: ${r.path}\nPurpose: ${r.purpose}\nKey id: ${r.key_id}\nPublic key: ${r.public}\nBack up the key file and its passphrase separately. Never commit or upload the key file.`);
      return;
    }
    case "sign": {
      const r = await signFromSource({ exe: need("exe"), keyPath: need("key"), out: need("out"), passphrase: (test) => passphrase(false, test) });
      console.log(`Signed and verified AltHarbor ${r.version} (schema ${r.schema}, ${r.key_purpose} key ${r.key_id}), released ${r.released}\n${r.file.name}: ${r.file.size} bytes, SHA-256 ${r.file.sha256}\nFolder: ${r.dir}`);
      return;
    }
    case "verify": {
      const r = verifyRelease({ dir: need("dir"), publicHex: need("public") });
      console.log(`OK: AltHarbor ${r.version}, schema ${r.schema}, ${r.key_purpose} key ${r.key_id}, ${r.file.name} SHA-256 ${r.file.sha256}`);
      return;
    }
    case "publish": {
      const run = (a) => {
        const p = spawnSync("gh", a, { stdio: ["ignore", "pipe", "inherit"], encoding: "utf8", shell: false });
        if (p.stdout) process.stdout.write(p.stdout);
        return { status: p.status ?? 1, stdout: p.stdout ?? "" };
      };
      const r = publish({ dir: need("dir"), publicHex: o.public, repo: need("repo"), yes: !!o.yes, run });
      if (!r.published) console.log(`Dry run, nothing published. With --yes this runs:\n${r.commands.map((c) => `gh ${c.map((x) => (/\s/.test(x) ? JSON.stringify(x) : x)).join(" ")}`).join("\n")}`);
      else console.log("Published.");
      return;
    }
    default:
      fail("usage: release-tool.mjs keygen|sign|verify|publish (see the header of this file)");
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((e) => {
    console.error(e instanceof ReleaseError ? `Refused: ${e.message}` : e);
    process.exit(1);
  });
}
