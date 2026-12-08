// Trợ giúp cho i18n-errors.test.mjs (KHÔNG phải test): trích các chuỗi literal Rust (không tính
// comment và module #[cfg(test)]) để kiểm tra việc dịch thông báo lỗi backend.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { SRC } from "./i18n-harness.mjs";

export const ROOT = join(SRC, "..", "..");
export const VI_CHARS = /[àáảãạăằắẳẵặâầấẩẫậđèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵ]/i;

export function rustStrings(srcText) {
  let src = srcText;
  const cut = src.search(/#\[cfg\(test\)\]\s*\r?\n\s*(?:pub\s+)?mod\s+\w+/);
  if (cut >= 0) src = src.slice(0, cut);
  const out = [];
  let i = 0, line = 1;
  while (i < src.length) {
    const c = src[i], n = src[i + 1];
    if (c === "\n") { line++; i++; continue; }
    if (c === "/" && n === "/") { while (i < src.length && src[i] !== "\n") i++; continue; }
    if (c === "/" && n === "*") {
      let d = 1; i += 2;
      while (i < src.length && d) {
        if (src[i] === "\n") line++;
        if (src[i] === "/" && src[i + 1] === "*") { d++; i += 2; }
        else if (src[i] === "*" && src[i + 1] === "/") { d--; i += 2; }
        else i++;
      }
      continue;
    }
    const rm = /^b?r(#*)"/.exec(src.slice(i, i + 12));
    if (rm && !/\w/.test(src[i - 1] || "")) {
      const hashes = rm[1];
      const start = i + rm[0].length;
      const end = src.indexOf('"' + hashes, start);
      const val = src.slice(start, end);
      out.push({ value: val, line });
      line += (val.match(/\n/g) || []).length;
      i = end + 1 + hashes.length;
      continue;
    }
    if (c === '"') {
      let j = i + 1, v = "";
      const l0 = line;
      while (j < src.length && src[j] !== '"') {
        if (src[j] === "\\") {
          const e = src[j + 1];
          if (e === "\n" || e === "\r") {
            j += 2;
            if (e === "\n") line++;
            while (/\s/.test(src[j])) { if (src[j] === "\n") line++; j++; }
            continue;
          }
          if (e === "u") {
            const m = /^\{([0-9a-fA-F]+)\}/.exec(src.slice(j + 2, j + 12));
            v += String.fromCodePoint(parseInt(m[1], 16));
            j += 2 + m[0].length;
            continue;
          }
          v += e === "n" ? "\n" : e === "t" ? "\t" : e === "r" ? "\r" : e;
          j += 2;
          continue;
        }
        if (src[j] === "\n") line++;
        v += src[j];
        j++;
      }
      out.push({ value: v, line: l0 });
      i = j + 1;
      continue;
    }
    if (c === "'") {
      const m = /^'(?:\\.[^']*|[^\\'])'/.exec(src.slice(i, i + 14));
      i += m ? m[0].length : 1;
      continue;
    }
    i++;
  }
  return out;
}

export function rsFiles(dir) {
  const out = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) { if (e.name !== "target" && e.name !== "tests") walk(p); }
      else if (e.name.endsWith(".rs")) out.push(p);
    }
  };
  walk(dir);
  return out;
}

export function readRust(file) { return readFileSync(file, "utf8"); }

// Thay placeholder {}/{x}/{0}/{:?}/{x:.1} bằng giá trị mẫu.
export const fillPlaceholders = (s, v) => s.replace(/\{[^{}]*\}/g, v);
