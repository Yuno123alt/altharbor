// Reads a Windows exe's version resource (VS_VERSIONINFO) without running it: the product name and
// versions Windows shows in the file's Properties. Bounds-checked; anything malformed throws.

const SIG = 0xfeef04bd;
const RT_VERSION = 16;

export class PeError extends Error {}
const bad = (why) => { throw new PeError(why); };

function u16(b, o) { if (o < 0 || o + 2 > b.length) bad("truncated"); return b.readUInt16LE(o); }
function u32(b, o) { if (o < 0 || o + 4 > b.length) bad("truncated"); return b.readUInt32LE(o); }

function sections(b) {
  if (b.length < 64 || b[0] !== 0x4d || b[1] !== 0x5a) bad("not a Windows executable");
  const pe = u32(b, 0x3c);
  if (u32(b, pe) !== 0x00004550) bad("no PE header");
  const count = u16(b, pe + 6);
  if (count > 96) bad("implausible section count");
  const optSize = u16(b, pe + 20);
  const opt = pe + 24;
  const magic = u16(b, opt);
  const [nDirs, dirs] = magic === 0x20b ? [u32(b, opt + 108), opt + 112] : magic === 0x10b ? [u32(b, opt + 92), opt + 96] : bad("unknown optional header");
  if (nDirs < 3) bad("no resource directory");
  const rsrcRva = u32(b, dirs + 16);
  if (!rsrcRva) bad("no resources");
  const secs = [];
  for (let i = 0, s = opt + optSize; i < count; i++, s += 40) {
    secs.push({ va: u32(b, s + 12), vsize: u32(b, s + 8), raw: u32(b, s + 20), rawSize: u32(b, s + 16) });
  }
  const off = (rva) => {
    const s = secs.find((x) => rva >= x.va && rva < x.va + Math.max(x.vsize, x.rawSize));
    if (!s) bad("address outside every section");
    const o = s.raw + (rva - s.va);
    if (o >= b.length) bad("truncated");
    return o;
  };
  return { rsrc: off(rsrcRva), off };
}

/** The resource data (offset, size) of the first RT_VERSION entry. */
function versionResource(b) {
  const { rsrc, off } = sections(b);
  const entries = (dir) => {
    const n = u16(b, dir + 12) + u16(b, dir + 14);
    if (n > 4096) bad("implausible resource directory");
    return Array.from({ length: n }, (_, i) => ({ name: u32(b, dir + 16 + 8 * i), data: u32(b, dir + 16 + 8 * i + 4) }));
  };
  const sub = (e) => { if (!((e.data & 0x80000000) !== 0)) bad("unexpected resource leaf"); return rsrc + (e.data & 0x7fffffff); };
  const type = entries(rsrc).find((e) => (e.name & 0x80000000) === 0 && e.name === RT_VERSION) ?? bad("no version information");
  const name = entries(sub(type))[0] ?? bad("no version information");
  const lang = entries(sub(name))[0] ?? bad("no version information");
  if ((lang.data & 0x80000000) !== 0) bad("unexpected resource directory");
  const leaf = rsrc + lang.data;
  const start = off(u32(b, leaf));
  const size = u32(b, leaf + 4);
  if (start + size > b.length || size < 6) bad("truncated version information");
  return b.subarray(start, start + size);
}

const pad4 = (o) => (o + 3) & ~3;

/** One version block at `o` in `v`: key, value bytes, text flag, children, and where it ends. */
function readBlock(v, o, depth = 0) {
  if (depth > 4) bad("version information nested too deep");
  const len = u16(v, o);
  const valueLen = u16(v, o + 2);
  const text = u16(v, o + 4) === 1;
  const end = o + len;
  if (len < 6 || end > v.length) bad("malformed version block");
  let p = o + 6;
  let key = "";
  for (;;) {
    const c = u16(v, p);
    p += 2;
    if (c === 0) break;
    key += String.fromCharCode(c);
    if (p >= end) bad("malformed version key");
  }
  // As the app's reader: a key that isn't valid UTF-16 refuses the whole resource.
  if (/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/.test(key)) bad("malformed version key");
  p = pad4(p);
  const valueBytes = text ? valueLen * 2 : valueLen;
  if (p + valueBytes > end) bad("malformed version value");
  const value = v.subarray(p, p + valueBytes);
  p = pad4(p + valueBytes);
  const children = [];
  while (p < end) {
    const child = readBlock(v, p, depth + 1);
    children.push(child);
    p = pad4(child.end);
  }
  return { key, value, text, children, end };
}

const fixedVersion = (ms, ls) => `${ms >>> 16}.${ms & 0xffff}.${ls >>> 16}.${ls & 0xffff}`;

/** { fileVersion, productVersion (fixed, "a.b.c.d"), strings: { ProductName, ProductVersion, … } }. */
export function readVersionInfo(exeBytes) {
  const v = versionResource(exeBytes);
  const root = readBlock(v, 0);
  if (root.key !== "VS_VERSION_INFO" || root.value.length < 52 || root.value.readUInt32LE(0) !== SIG) bad("malformed version information");
  const f = root.value;
  const strings = {};
  const table = root.children.find((c) => c.key === "StringFileInfo")?.children[0];
  for (const s of table?.children ?? []) {
    // The same string twice: which one is the exe's identity would be anyone's guess.
    if (Object.hasOwn(strings, s.key)) bad(`version string ${JSON.stringify(s.key)} appears twice`);
    const text = s.value.toString("utf16le");
    strings[s.key] = text.replace(/\0+$/, "");
  }
  return { fileVersion: fixedVersion(f.readUInt32LE(8), f.readUInt32LE(12)), productVersion: fixedVersion(f.readUInt32LE(16), f.readUInt32LE(20)), strings };
}

/** Problems with the exe's identity for `product` `version` (X.Y.Z); empty when it matches. */
export function identityProblems(exeBytes, product, version) {
  let info;
  try {
    info = readVersionInfo(exeBytes);
  } catch (e) {
    if (e instanceof PeError) return [`the exe has no readable version information (${e.message})`];
    throw e;
  }
  const out = [];
  const s = info.strings;
  if (s.ProductName !== product) out.push(`its product name is ${JSON.stringify(s.ProductName ?? null)}, not ${product}`);
  if (s.ProductVersion !== version) out.push(`its product version is ${JSON.stringify(s.ProductVersion ?? null)}, not ${version}`);
  if (s.FileVersion !== version) out.push(`its file version is ${JSON.stringify(s.FileVersion ?? null)}, not ${version}`);
  if (info.fileVersion !== `${version}.0`) out.push(`its numeric file version is ${info.fileVersion}, not ${version}.0`);
  if (info.productVersion !== `${version}.0`) out.push(`its numeric product version is ${info.productVersion}, not ${version}.0`);
  return out;
}

// ---- test support: a minimal PE32+ exe with a version resource ---------------------------------

function utf16z(s) { return Buffer.from(s + "\0", "utf16le"); }
function padTo4(buf) { return buf.length % 4 ? Buffer.concat([buf, Buffer.alloc(4 - (buf.length % 4))]) : buf; }

function block(key, value, children = [], text = false) {
  let body = padTo4(Buffer.concat([Buffer.alloc(6), utf16z(key)]));
  body = padTo4(Buffer.concat([body, value]));
  for (const c of children) body = padTo4(Buffer.concat([body, c]));
  body.writeUInt16LE(body.length, 0);
  body.writeUInt16LE(text ? value.length / 2 : value.length, 2);
  body.writeUInt16LE(text ? 1 : 0, 4);
  return body;
}

const parts = (v) => { const [a, b, c, d = 0] = v.split(".").map(Number); return [((a << 16) | b) >>> 0, ((c << 16) | d) >>> 0]; };

/**
 * A synthetic exe (never runnable) whose version resource says what `opts` says. Omit `strings`
 * keys to leave them out; `noVersion: true` builds an exe with no version resource at all.
 */
export function syntheticExe({ fixedFile = "0.2.0.0", fixedProduct = fixedFile, strings = {}, stringList = Object.entries(strings), noVersion = false, filler = 0, sectionCount = 1, rsrcRva = 0x1000 } = {}) {
  const fixed = Buffer.alloc(52);
  fixed.writeUInt32LE(SIG, 0);
  fixed.writeUInt32LE(0x00010000, 4);
  const [fm, fl] = parts(fixedFile);
  const [pm, pl] = parts(fixedProduct);
  fixed.writeUInt32LE(fm, 8); fixed.writeUInt32LE(fl, 12); fixed.writeUInt32LE(pm, 16); fixed.writeUInt32LE(pl, 20);
  // `stringList` (pairs) allows what an object can't: the same key twice.
  const strs = stringList.map(([k, v]) => block(k, utf16z(v), [], true));
  const version = block("VS_VERSION_INFO", fixed, [block("StringFileInfo", Buffer.alloc(0), [block("040904b0", Buffer.alloc(0), strs, true)], true)]);

  // .rsrc: root dir (1 id entry) -> type dir -> name dir -> data entry -> version block.
  const dir = (id, target) => { const d = Buffer.alloc(24); d.writeUInt16LE(1, 14); d.writeUInt32LE(id, 16); d.writeUInt32LE(target >>> 0, 20); return d; };
  const RSRC_RVA = rsrcRva;
  const rootType = noVersion ? 3 /* RT_ICON */ : RT_VERSION;
  const tree = Buffer.concat([dir(rootType, 0x80000000 | 24), dir(1, 0x80000000 | 48), dir(0x409, 72)]);
  const dataEntry = Buffer.alloc(16);
  dataEntry.writeUInt32LE(RSRC_RVA + 96, 0);
  dataEntry.writeUInt32LE(version.length, 4);
  const rsrc = Buffer.concat([tree, dataEntry, Buffer.alloc(96 - 72 - 16), version]);

  const head = Buffer.alloc(0x200);
  head.write("MZ", 0, "latin1");
  head.writeUInt32LE(0x40, 0x3c);
  head.writeUInt32LE(0x00004550, 0x40);
  const coff = 0x44;
  head.writeUInt16LE(0x8664, coff);
  head.writeUInt16LE(sectionCount, coff + 2);
  head.writeUInt16LE(240, coff + 16);
  const opt = coff + 20;
  head.writeUInt16LE(0x20b, opt);
  head.writeUInt32LE(16, opt + 108);
  head.writeUInt32LE(RSRC_RVA, opt + 112 + 16);
  head.writeUInt32LE(rsrc.length, opt + 112 + 20);
  const sec = opt + 240;
  head.write(".rsrc", sec, "latin1");
  head.writeUInt32LE(rsrc.length, sec + 8);
  head.writeUInt32LE(RSRC_RVA, sec + 12);
  head.writeUInt32LE(rsrc.length, sec + 16);
  head.writeUInt32LE(0x200, sec + 20);
  return Buffer.concat([head, rsrc, Buffer.alloc(filler)]);
}

/**
 * Crafted exes both readers must judge alike: this one and the app's (src-tauri/src/update/identity.rs).
 * Written to docs/research/fixtures/pe-identity-cases.json, which both test suites read.
 */
export function identityCases() {
  const v = "0.2.0";
  const id = [["ProductName", "AltHarbor"], ["ProductVersion", v], ["FileVersion", v]];
  const exe = (o) => syntheticExe({ fixedFile: `${v}.0`, stringList: id, ...o });
  const cases = [
    ["AltHarbor 0.2.0", exe({}), "ok"],
    ["another version", exe({ fixedFile: "0.3.0.0" }), "refuse"],
    ["another product", exe({ stringList: [["ProductName", "Other"], ...id.slice(1)] }), "refuse"],
    ["product name twice, AltHarbor first", exe({ stringList: [...id, ["ProductName", "Other"]] }), "refuse"],
    ["product name twice, AltHarbor last", exe({ stringList: [["ProductName", "Other"], ...id] }), "refuse"],
    ["product version twice", exe({ stringList: [...id, ["ProductVersion", "9.9.9"]] }), "refuse"],
    ["97 sections", exe({ sectionCount: 97, filler: 8192 }), "refuse"],
    ["a key with an unpaired surrogate", exe({ stringList: [...id, ["Comm\ud800ents", "x"]] }), "refuse"],
    ["resources at address 0", exe({ rsrcRva: 0 }), "refuse"],
    ["no version resource", syntheticExe({ noVersion: true }), "refuse"],
  ];
  return cases.map(([name, bytes, expect]) => ({ name, version: v, expect, exe: bytes.toString("base64") }));
}
