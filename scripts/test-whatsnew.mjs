import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { acknowledge, CHANGE_KINDS, compareVersions, NOTES, notesUpTo, pendingNotes, readSeen, SEEN_KEY } from "../src/features/whatsnew/notes.ts";

const note = (version) => ({ version, date: "2026-01-01", changes: [{ kind: "added", text: `in ${version}` }] });
const notes = [note("0.3.0"), note("0.2.0"), note("0.1.0")];
const versions = (list) => list.map((n) => n.version);

// Versions compare by number, not by text, and a pre-release sorts first.
assert.equal(compareVersions("0.10.0", "0.9.1"), 1);
assert.equal(compareVersions("1.0.0", "1.0"), 0);
assert.equal(compareVersions("v1.2.3", "1.2.3"), 0);
assert.equal(compareVersions("1.0.0-beta", "1.0.0"), -1);

// First installation: only the running version's notes.
assert.deepEqual(versions(pendingNotes(notes, null, "0.2.0")), ["0.2.0"]);
// Acknowledged this version: nothing, however often it starts.
assert.deepEqual(pendingNotes(notes, "0.2.0", "0.2.0"), []);
// After an update: what is new since the acknowledged version, up to the running one.
assert.deepEqual(versions(pendingNotes(notes, "0.1.0", "0.2.0")), ["0.2.0"]);
assert.deepEqual(versions(pendingNotes(notes, "0.1.0", "0.3.0")), ["0.3.0", "0.2.0"]);
// A downgrade, or notes already seen from a newer build: nothing.
assert.deepEqual(pendingNotes(notes, "0.3.0", "0.2.0"), []);
// Reopening from Settings: the running version and older, never a newer one.
assert.deepEqual(versions(notesUpTo(notes, "0.2.0")), ["0.2.0", "0.1.0"]);

// Persistence across "restarts": a store that outlives one run.
const map = new Map();
const store = { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => map.set(k, v) };
assert.equal(readSeen(store), null);
assert.equal(pendingNotes(notes, readSeen(store), "0.1.0").length, 1, "first start shows");
acknowledge(store, "0.1.0");
assert.equal(map.get(SEEN_KEY), "0.1.0");
assert.equal(pendingNotes(notes, readSeen(store), "0.1.0").length, 0, "restart: nothing");
assert.deepEqual(versions(pendingNotes(notes, readSeen(store), "0.2.0")), ["0.2.0"], "update: once");
acknowledge(store, "0.2.0");
assert.equal(pendingNotes(notes, readSeen(store), "0.2.0").length, 0, "update acknowledged");
// Storage that throws reads as nothing seen (shows again: the safe side) and never crashes.
const broken = { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("denied"); } };
assert.equal(readSeen(broken), null);
acknowledge(broken, "0.1.0");

// The bundled notes cover the version this build ships as, newest first, each with changes of a known kind.
const shipped = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
assert.ok(NOTES.some((n) => n.version === shipped), `bundled notes have ${shipped}`);
for (let i = 1; i < NOTES.length; i++) assert.equal(compareVersions(NOTES[i - 1].version, NOTES[i].version), 1, "newest first");
for (const n of NOTES) assert.ok(n.changes.length > 0 && n.changes.every((c) => CHANGE_KINDS.includes(c.kind) && c.text.trim().length > 0), `${n.version} has changes`);

console.log("What's New checks passed: version order, first install, updates, restarts, downgrade, storage failure, bundled notes.");
