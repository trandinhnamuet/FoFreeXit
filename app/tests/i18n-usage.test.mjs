// Mọi khoá i18n được mã nguồn dùng đều tồn tại ở CẢ vi và en: t("…"), data-i18n*,
// dataset.i18n*, chuỗi dạng khoá nằm gián tiếp (titleKey: "ds.x"), và khoá dựng
// động (t("ds.chk." + id)) — các ứng viên được liệt kê từ mảng/đối tượng trong
// nguồn JS và id/enum trong Rust.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";
import { SRC, jsFiles, lineOf, loadI18N, read, rel, tokenize } from "./i18n-harness.mjs";

const ROOT = join(SRC, "..", "..");
const { vi, en } = loadI18N("vi").I18N.dict;
const namespaces = new Set(Object.keys(vi).map((k) => k.split(".")[0]));
const isDictFile = (f) => /[\\/]i18n[\\/]/.test(f) || /[\\/]i18n\.js$/.test(f);
const appFiles = jsFiles().filter((f) => !isDictFile(f));
const show = (a) => "\n  " + a.slice(0, 40).join("\n  ") + (a.length > 40 ? `\n  … +${a.length - 40}` : "");

// Bỏ comment (// và /* */), giữ nguyên chuỗi và số dòng.
function stripComments(s) {
  let out = "", i = 0, q = null;
  while (i < s.length) {
    const c = s[i], n = s[i + 1];
    if (q) {
      out += c;
      if (c === "\\") { out += n ?? ""; i += 2; continue; }
      if (c === q) q = null;
      i++;
    } else if (c === '"' || c === "'" || c === "`") { q = c; out += c; i++; }
    else if (c === "/" && n === "/") { while (i < s.length && s[i] !== "\n") i++; }
    else if (c === "/" && n === "*") {
      const end = s.indexOf("*/", i + 2); const chunk = s.slice(i, end < 0 ? s.length : end + 2);
      out += chunk.replace(/[^\n]/g, ""); i += chunk.length;
    } else { out += c; i++; }
  }
  return out;
}

// ---- thu thập tham chiếu khoá literal ----
const refs = []; // {key, where}
const prefixes = []; // {prefix, where}
const push = (key, where) => refs.push({ key, where });
for (const f of appFiles) {
  const src = stripComments(read(f));
  const at = (i) => `${rel(f)}:${lineOf(src, i)}`;
  for (const m of src.matchAll(/(?<![\w$.])(?:window\.)?t\(\s*(["'`])([^"'`$\n]*?)\1(?!\s*\+)/g)) push(m[2], at(m.index));
  for (const m of src.matchAll(/(?<![\w$.])(?:window\.)?t\(\s*(?:(["'])([^"'`\n]*?)\1\s*\+|`([^`$\n]*)\$\{)/g)) {
    prefixes.push({ prefix: m[2] ?? m[3], where: at(m.index) });
  }
  for (const m of src.matchAll(/data-i18n(?:-title|-placeholder|-aria)?=\\?"([\w.-]+)\\?"/g)) push(m[1], at(m.index));
  for (const m of src.matchAll(/dataset\.i18n\w*\s*=\s*([^;\n]+)/g)) {
    for (const s of m[1].matchAll(/["']([\w-]+\.[\w.-]+)["']/g)) push(s[1], at(m.index));
  }
  // Khoá gián tiếp: mọi literal dạng "ns.xxx" với ns là không gian tên có thật.
  for (const tk of tokenize(src)) {
    if (tk.type === "str" && /^[A-Za-z]\w*(\.[\w-]+)+$/.test(tk.value) && namespaces.has(tk.value.split(".")[0])) {
      push(tk.value, at(tk.idx));
    }
  }
}
{
  const f = join(SRC, "index.html"); const html = read(f);
  for (const m of html.matchAll(/data-i18n(?:-title|-placeholder|-aria)?="([^"]+)"/g)) push(m[1], `index.html:${lineOf(html, m.index)}`);
}

test("quét được số lượng tham chiếu hợp lý (parser không câm)", () => {
  assert.ok(refs.length > 1500, `chỉ thấy ${refs.length} tham chiếu`);
  assert.ok(prefixes.length > 40, `chỉ thấy ${prefixes.length} tiền tố động`);
});

test("mọi khoá literal được dùng đều có ở vi", () => {
  const bad = refs.filter((r) => !(r.key in vi)).map((r) => `${r.key}  — ${r.where}`);
  assert.equal(bad.length, 0, show([...new Set(bad)]));
});

test("mọi khoá literal được dùng đều có ở en", () => {
  const bad = refs.filter((r) => !(r.key in en)).map((r) => `${r.key}  — ${r.where}`);
  assert.equal(bad.length, 0, show([...new Set(bad)]));
});

test("mọi tiền tố khoá động đều có ít nhất một khoá", () => {
  const bad = prefixes.filter((p) => !Object.keys(vi).some((k) => k.startsWith(p.prefix))).map((p) => `${p.prefix}* — ${p.where}`);
  assert.equal(bad.length, 0, show(bad));
});

// ---- ứng viên cho khoá động ----
function literalAfter(src, marker) {
  const at = src.indexOf(marker);
  assert.ok(at >= 0, `không thấy "${marker}"`);
  let i = src.indexOf("=", at) + 1;
  while (/\s/.test(src[i])) i++;
  const open = src[i]; const close = open === "[" ? "]" : "}";
  let depth = 0, q = null;
  for (let j = i; j < src.length; j++) {
    const c = src[j];
    if (q) { if (c === "\\") j++; else if (c === q) q = null; continue; }
    if (c === '"' || c === "'" || c === "`") q = c;
    else if (c === open) depth++;
    else if (c === close && --depth === 0) return runInNewContext("(" + src.slice(i, j + 1) + ")");
  }
  throw new Error(`literal không đóng: ${marker}`);
}
const feat = (n) => read(join(SRC, "features", n));
const a11yRs = readFileSync(join(ROOT, "crates", "ff-engine", "src", "a11y.rs"), "utf8");

const cases = [];
const add = (prefix, values, note) => cases.push({ prefix, values: [...values].map(String), note });
add("ai.lang.", literalAfter(feat("ai.js"), "const TRANSLATE_LANGS"));
add("ai.pii.", literalAfter(feat("ai.js"), "const PII_CATS"));
add("cmp.kind.", literalAfter(feat("compare.js"), "const KINDS"));
add("cmp.stage.", [...read(join(ROOT, "crates", "ff-engine", "src", "compare.rs")).matchAll(/stage:\s*"(\w+)"/g)].map((m) => m[1]));
add("create.kind.", ["pdf", "image", "text", "office", "html", "unknown"]);
add("ds.pat.", literalAfter(feat("docsec.js"), "const PATTERNS"));
add("ds.src.", [...literalAfter(feat("docsec.js"), "const PATTERNS"), "term", "regex"]);
add("ds.san.", literalAfter(feat("docsec.js"), "const SAN_ITEMS").map((p) => p[0]));
add("ds.sanDesc.", literalAfter(feat("docsec.js"), "const SAN_ITEMS").map((p) => p[0]));
add("ds.mag.", literalAfter(feat("docsec.js"), "const MAGS").filter((m) => !/^\d+$/.test(m)));
add("ds.nav.", literalAfter(feat("docsec.js"), "const NAVS").map((v) => v || "default"));
add("ds.layout.", literalAfter(feat("docsec.js"), "const LAYOUTS").map((v) => v || "default"));
add("ds.lang.", literalAfter(feat("docsec.js"), "const LANGS").filter(Boolean));
const chkIds = [...new Set([...a11yRs.matchAll(/"((?:document|page|forms|altText|tables|lists|headings)\.\w+)"/g)].map((m) => m[1]))];
add("ds.chk.", chkIds);
add("ds.chkDesc.", chkIds);
add("ds.st.", ["passed", "failed", "manual"]);
add("ds.cat.", ["document", "page", "forms", "altText", "tables", "lists", "headings"]);
add("fx.kind.", literalAfter(feat("formx.js"), "const KINDS"));
add("fx.style.", Object.keys(literalAfter(feat("formx.js"), "const MARKS")));
add("fx.act.", ["none", "reset", "print", "url", "submit"]);
add("fx.bw.", [0.5, 1, 2, 3].map((v) => String(v).replace(".", "_")));
add("fx.bs.", ["solid", "dashed", "beveled", "inset", "underline"]);
add("fx.align.", [0, 1, 2]);
add("pagex.font.", literalAfter(feat("pagex.js"), "const FONTS"));
add("pagex.unit.", Object.keys(literalAfter(feat("pagex.js"), "const UNITS")));
add("pagex.src.", ["text", "file", "color"]);
add("pagex.align.", ["top", "center", "bottom", "left", "right"]);
add("pagex.slot.", literalAfter(feat("pagex.js"), "const SLOTS").map((p) => p[0]));
for (const p of ["pagex.none.", "pagex.remove.title.", "pagex.remove.done."]) add(p, ["watermark", "background", "headerFooter", "bates"]);
{
  const defs = literalAfter(feat("signx.js"), "const STEP_DEFS");
  add("sx.step.", Object.keys(defs));
  add("sx.f.", Object.values(defs).flatMap((d) => d.fields.map((f) => f.k)));
  add("sx.opt.", Object.values(defs).flatMap((d) => d.fields).filter((f) => f.type === "select" && f.k !== "degrees")
    .flatMap((f) => f.opts.map((o) => o.replace(/\+/g, "_"))));
}
add("form.kind.", ["text", "checkbox", "radio", "combo", "list", "button", "signature", "unknown"]);
{
  // cmp.rep.*: mọi L("x") trong compare.js
  add("cmp.rep.", [...feat("compare.js").matchAll(/\bL\(\s*"(\w+)"/g)].map((m) => m[1]));
}

test("ứng viên của khoá động: mỗi prefix + giá trị đều có ở vi và en", () => {
  const bad = [];
  let total = 0;
  for (const c of cases) {
    assert.ok(c.values.length > 0, `không liệt kê được ứng viên cho ${c.prefix}`);
    for (const v of c.values) {
      total++;
      const k = c.prefix + v;
      if (!(k in vi)) bad.push(`thiếu VI: ${k}`);
      if (!(k in en)) bad.push(`thiếu EN: ${k}`);
    }
  }
  assert.ok(total > 250, `chỉ kiểm ${total} ứng viên`);
  assert.equal(bad.length, 0, show(bad));
});

test("mọi tiền tố động trong mã nguồn đều nằm trong danh sách ứng viên đã kiểm", () => {
  // Thêm t("mới." + x) mà không bổ sung ứng viên ở trên sẽ làm test này đỏ để người viết nhớ kiểm tra.
  const known = new Set(cases.map((c) => c.prefix));
  const unknown = prefixes.filter((p) => !known.has(p.prefix)).map((p) => `${p.prefix}* — ${p.where}`);
  assert.equal(unknown.length, 0, show(unknown));
});

test("(thông tin) khoá mồ côi không được tham chiếu — chỉ in, không làm đỏ", (t) => {
  const used = new Set(refs.map((r) => r.key));
  const pre = [...prefixes.map((p) => p.prefix), ...cases.map((c) => c.prefix)];
  const orphan = Object.keys(vi).filter((k) => !used.has(k) && !pre.some((p) => k.startsWith(p)));
  t.diagnostic(`${orphan.length} khoá không có tham chiếu tĩnh: ${orphan.slice(0, 60).join(", ")}`);
});
