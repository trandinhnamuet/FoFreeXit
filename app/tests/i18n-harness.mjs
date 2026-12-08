// Dùng chung cho các test i18n-*.test.mjs (KHÔNG phải test — không khớp *.test.mjs).
// Nạp i18n.js THẬT + mọi từ điển/quy tắc lỗi theo đúng thứ tự index.html vào sandbox vm.
import { readFileSync, readdirSync } from "node:fs";
import { join, relative, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

export const SRC = join(dirname(fileURLToPath(import.meta.url)), "..", "src");
export const rel = (f) => relative(SRC, f).replace(/\\/g, "/");
export const read = (f) => readFileSync(f, "utf8");

// Thứ tự nạp lấy từ index.html (script i18n/part-*.js) để khớp thực tế chạy.
export function dictFiles() {
  const html = read(join(SRC, "index.html"));
  const fromHtml = [...html.matchAll(/<script src="(i18n\/[^"]+\.js)"/g)].map((m) => join(SRC, m[1]));
  const onDisk = readdirSync(join(SRC, "i18n")).filter((f) => f.endsWith(".js")).map((f) => join(SRC, "i18n", f));
  return { ordered: [...fromHtml, join(SRC, "shell-extras.js")], onDisk, fromHtml };
}

export function loadI18N(initialLang = "vi") {
  const ctx = {};
  ctx.window = ctx;
  ctx.localStorage = { getItem: () => initialLang, setItem() {} };
  ctx.navigator = { language: initialLang };
  ctx.CustomEvent = class { constructor(type, init) { this.type = type; Object.assign(this, init); } };
  ctx.document = {
    documentElement: {},
    querySelectorAll: () => [],
    dispatchEvent() {},
  };
  ctx.console = console;
  runInNewContext(read(join(SRC, "i18n.js")), ctx, { filename: "i18n.js" });
  const { ordered } = dictFiles();
  for (const f of ordered) {
    try { runInNewContext(read(f), ctx, { filename: f }); } catch (e) {
      // shell-extras.js có phần DOM phía sau I18N.add — bỏ qua; phần i18n/ phải sạch.
      if (f.includes(`${"i18n"}`) && /[\\/]i18n[\\/]/.test(f)) throw e;
    }
  }
  return ctx;
}

// Che chuỗi/comment để quét cấu trúc: trả về mảng token {type, value, idx}.
export function tokenize(s) {
  const out = []; let i = 0;
  while (i < s.length) {
    const c = s[i], n = s[i + 1];
    if (c === "/" && n === "/") { while (i < s.length && s[i] !== "\n") i++; continue; }
    if (c === "/" && n === "*") { const e = s.indexOf("*/", i + 2); i = e < 0 ? s.length : e + 2; continue; }
    if (c === '"' || c === "'" || c === "`") {
      const start = i; i++;
      let v = "";
      while (i < s.length && s[i] !== c) { if (s[i] === "\\") { v += s[i] + (s[i + 1] ?? ""); i += 2; } else v += s[i++]; }
      i++;
      out.push({ type: "str", value: v, idx: start });
      continue;
    }
    if (/\s/.test(c)) { i++; continue; }
    if (/[\w$]/.test(c)) { let j = i; while (j < s.length && /[\w$]/.test(s[j])) j++; out.push({ type: "w", value: s.slice(i, j), idx: i }); i = j; continue; }
    out.push({ type: "p", value: c, idx: i }); i++;
  }
  return out;
}

// Mọi khoá của từng literal `I18N.add("vi"|"en", { ... })` (kể cả khoá trùng).
export function addLiteralKeys(src) {
  const toks = tokenize(src);
  const blocks = [];
  for (let i = 0; i + 5 < toks.length; i++) {
    if (toks[i].value === "I18N" && toks[i + 1].value === "." && toks[i + 2].value === "add"
        && toks[i + 3].value === "(" && toks[i + 4].type === "str" && toks[i + 5].value === ",") {
      const lang = toks[i + 4].value;
      let j = i + 6; if (toks[j]?.value !== "{") continue;
      let depth = 0; const keys = [];
      for (; j < toks.length; j++) {
        const tk = toks[j];
        if (tk.type === "p" && "{[(".includes(tk.value)) depth++;
        else if (tk.type === "p" && "}])".includes(tk.value)) { depth--; if (depth === 0) break; }
        else if (depth === 1 && tk.type === "str" && toks[j + 1]?.value === ":"
                 && (toks[j - 1]?.value === "{" || toks[j - 1]?.value === ",")) {
          keys.push({ key: tk.value, line: src.slice(0, tk.idx).split("\n").length });
        }
      }
      blocks.push({ lang, keys });
    }
  }
  return blocks;
}

export function jsFiles() {
  const out = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p); else if (e.name.endsWith(".js")) out.push(p);
    }
  };
  walk(SRC);
  return out;
}
export const lineOf = (text, idx) => text.slice(0, idx).split("\n").length;
