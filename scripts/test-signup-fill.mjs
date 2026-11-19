// Runs the signup assistant's real fill script (the BODY of `signup_script` in webview.rs) against a
// fake DOM shaped like Roblox's signup form, as observed on 2026-11-13 at /CreateAccount: the
// username input `signup-username`, the password input `signup-v2-password`, and the birthday
// `<select>`s inside wrapper divs `MonthDropdown` / `DayDropdown` / `YearDropdown`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const src = readFileSync(new URL("../src-tauri/src/webview.rs", import.meta.url), "utf8");
const fn = src.slice(src.indexOf("fn signup_script("));
const BODY = fn.slice(fn.indexOf('r#"') + 3, fn.indexOf('"#;'));
assert.ok(BODY.includes("www.roblox.com"), "found the signup script body");

class Event { constructor(type) { this.type = type; } }
class Base {
  constructor(tag, id = "") { this.tagName = tag; this.id = id; this.events = []; this.children = []; }
  dispatchEvent(e) { this.events.push(e.type); }
  querySelector(sel) { return this.children.find((c) => c.tagName === sel.toUpperCase()) ?? null; }
}
class HTMLInputElement extends Base {
  constructor(id) { super("INPUT", id); this._v = ""; }
  get value() { return this._v; }
  set value(v) { this._v = String(v); }
}
class HTMLSelectElement extends Base {
  constructor(id, options) { super("SELECT", id); this.options = options; this.selectedIndex = 0; }
  get value() { return this.options[this.selectedIndex]?.value ?? ""; }
  set value(v) { const i = this.options.findIndex((o) => o.value === v); this.selectedIndex = i < 0 ? 0 : i; }
}
const months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const monthOptions = () => [{ value: "", text: "" }, ...months.map((m) => ({ value: m.slice(0, 3), text: m }))];
const dayOptions = () => [{ value: "", text: "" }, ...Array.from({ length: 31 }, (_, i) => ({ value: String(i + 1).padStart(2, "0"), text: String(i + 1).padStart(2, "0") }))];
const yearOptions = () => [{ value: "", text: "" }, ...Array.from({ length: 96 }, (_, i) => ({ value: String(2021 - i), text: String(2021 - i) }))];
const wrapped = (id, options) => { const d = new Base("DIV", id); d.children.push(new HTMLSelectElement("", options)); return d; };

/** Today's form: wrappers around unnamed selects, the v2 password id. */
function robloxForm() {
  return {
    "signup-username": new HTMLInputElement("signup-username"),
    "signup-v2-password": new HTMLInputElement("signup-v2-password"),
    MonthDropdown: wrapped("MonthDropdown", monthOptions()),
    DayDropdown: wrapped("DayDropdown", dayOptions()),
    YearDropdown: wrapped("YearDropdown", yearOptions()),
  };
}
const sel = (els, id) => { const e = els[id]; return e.tagName === "SELECT" ? e : e.querySelector("select"); };

/** Runs the script in a fake page; `tick()` advances its timer once. */
function run(els, { host = "www.roblox.com", top = true, values = { user: "dummy_user1", pass: "Dummy-Pass-1!", year: 2001, month: 2, day: 9 } } = {}) {
  let cb = null, cleared = false;
  const win = {};
  win.top = top ? win : {};
  const doc = { getElementById: (id) => els[id] ?? null };
  const f = new Function("user", "pass", "year", "month", "day", "location", "window", "document", "setInterval", "clearInterval", "Event", "HTMLInputElement", "HTMLSelectElement", BODY);
  f(values.user, values.pass, values.year, values.month, values.day, { hostname: host }, win, doc, (c) => { cb = c; return 1; }, () => { cleared = true; }, Event, HTMLInputElement, HTMLSelectElement);
  return { win, tick: () => cb && !cleared && cb(), stopped: () => cleared, ticks: (n) => { for (let i = 0; i < n; i++) cb && !cleared && cb(); } };
}

// 1. Today's Roblox form: all five fields filled, each told to React (input + change).
{
  const els = robloxForm();
  const p = run(els);
  assert.equal(els["signup-username"].value, "dummy_user1");
  assert.equal(els["signup-v2-password"].value, "Dummy-Pass-1!");
  assert.equal(sel(els, "MonthDropdown").value, "Feb");
  assert.equal(sel(els, "DayDropdown").value, "09");
  assert.equal(sel(els, "YearDropdown").value, "2001");
  assert.deepEqual(els["signup-v2-password"].events, ["input", "change"]);
  assert.deepEqual({ ...p.win.__altharborFill }, { total: 5, found: 5, filled: 5, kept: 0 });
}

// 2. The older form (ids on the selects, the old password id) still works.
{
  const els = { "signup-username": new HTMLInputElement("signup-username"), "signup-password": new HTMLInputElement("signup-password"),
    MonthDropdown: new HTMLSelectElement("MonthDropdown", monthOptions()), DayDropdown: new HTMLSelectElement("DayDropdown", dayOptions()), YearDropdown: new HTMLSelectElement("YearDropdown", yearOptions()) };
  const p = run(els);
  assert.equal(els["signup-password"].value, "Dummy-Pass-1!");
  assert.equal(els.MonthDropdown.value, "Feb");
  assert.equal(p.win.__altharborFill.filled, 5);
}

// 3. Fields that appear late are filled when they appear (nothing is marked done before it exists).
{
  const later = robloxForm();
  const els = {};
  const p = run(els);
  assert.equal(p.win.__altharborFill.found, 0);
  Object.assign(els, later);
  p.tick();
  assert.equal(later["signup-username"].value, "dummy_user1");
  assert.equal(sel(later, "YearDropdown").value, "2001");
  assert.equal(p.win.__altharborFill.filled, 5);
}

// 4. A value the user already typed is kept, not overwritten.
{
  const els = robloxForm();
  els["signup-username"].value = "typed_by_user";
  const p = run(els);
  assert.equal(els["signup-username"].value, "typed_by_user");
  assert.deepEqual({ ...p.win.__altharborFill }, { total: 5, found: 5, filled: 4, kept: 1 });
}

// 5. A field the user clears or changes after the fill is left alone.
{
  const els = robloxForm();
  const p = run(els);
  els["signup-username"].value = "";
  sel(els, "MonthDropdown").value = "Mar";
  p.ticks(3);
  assert.equal(els["signup-username"].value, "");
  assert.equal(sel(els, "MonthDropdown").value, "Mar");
}

// 6. A field Roblox draws anew (a remount) is filled again while empty.
{
  const els = robloxForm();
  const p = run(els);
  els["signup-v2-password"] = new HTMLInputElement("signup-v2-password");
  p.tick();
  assert.equal(els["signup-v2-password"].value, "Dummy-Pass-1!");
}

// 7. A date select whose options aren't loaded yet is retried, not marked done.
{
  const els = robloxForm();
  const month = sel(els, "MonthDropdown");
  month.options = [{ value: "", text: "" }];
  const p = run(els);
  assert.equal(month.value, "");
  assert.equal(p.win.__altharborFill.filled, 4);
  month.options = monthOptions();
  p.tick();
  assert.equal(month.value, "Feb");
  assert.equal(p.win.__altharborFill.filled, 5);
}

// 8. Only on www.roblox.com's top frame.
{
  for (const opts of [{ host: "evil.example" }, { top: false }]) {
    const els = robloxForm();
    run(els, opts);
    assert.equal(els["signup-username"].value, "", JSON.stringify(opts));
  }
}

// 9. The report AltHarbor reads back holds counts only, never a value.
{
  const els = robloxForm();
  const p = run(els);
  const r = JSON.stringify(p.win.__altharborFill);
  for (const v of ["dummy_user1", "Dummy-Pass-1!", "2001", "Feb"]) assert.ok(!r.includes(v), `report leaks ${v}`);
}

// 10. Bounded: the script stops checking after its time limit.
{
  const els = robloxForm();
  const p = run(els);
  p.ticks(2000);
  assert.ok(p.stopped(), "the timer ends");
}

console.log("Signup fill checks passed: current Roblox form, older form, late fields, user values kept, edits kept, remounts, late options, host guard, counts-only report, bounded.");
