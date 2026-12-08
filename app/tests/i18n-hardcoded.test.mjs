// Không có chữ hiển thị cho người dùng nằm cứng trong JS/HTML (bỏ qua t()): không có chữ Việt ngoài
// comment/từ điển, và không có văn bản tiếng Anh nằm cứng trong textContent/title/placeholder/
// template HTML/index.html (ngoại trừ danh sách cho phép: tên font, khổ giấy, tên ngôn ngữ, thương hiệu).
import assert from "node:assert/strict";
import { join } from "node:path";
import test from "node:test";
import { SRC, jsFiles, read, rel } from "./i18n-harness.mjs";
import { VI_CHARS } from "./i18n-rust.mjs";

const show = (a) => "\n  " + a.slice(0, 40).join("\n  ") + (a.length > 40 ? `\n  … +${a.length - 40}` : "");
const isDict = (f) => /[\\/]i18n[\\/]/.test(f) || /[\\/]i18n\.js$/.test(f) || /[\\/]shell-extras\.js$/.test(f);
const codeFiles = jsFiles().filter((f) => !isDict(f));

// Bỏ comment theo dòng (đủ cho quét heuristic); trả về [{n, text}].
function codeLines(src) {
  const res = [];
  let inBlock = false;
  let tpl = false; // đang ở trong template literal nhiều dòng
  src.split("\n").forEach((l, i) => {
    let s = l;
    if (inBlock) { const e = s.indexOf("*/"); if (e < 0) return; s = s.slice(e + 2); inBlock = false; }
    s = s.replace(/\/\*.*?\*\//g, "");
    if (/^\s*\/\*/.test(s) && !/\*\/\s*$/.test(s)) { inBlock = true; s = ""; }
    let q = tpl ? "`" : null, out = "";
    for (let k = 0; k < s.length; k++) {
      const c = s[k];
      if (q) { out += c; if (c === "\\") { out += s[k + 1] || ""; k++; } else if (c === q) q = null; }
      else if (c === '"' || c === "'" || c === "`") { q = c; out += c; }
      else if (c === "/" && s[k + 1] === "/") break;
      else out += c;
    }
    tpl = q === "`";
    res.push({ n: i + 1, text: out });
  });
  return res;
}

test("JS ngoài từ điển không chứa chữ Việt trong code (chỉ được ở comment)", () => {
  const bad = [];
  for (const f of codeFiles) for (const { n, text } of codeLines(read(f))) {
    if (VI_CHARS.test(text)) bad.push(`${rel(f)}:${n}  ${text.trim().slice(0, 100)}`);
  }
  assert.equal(bad.length, 0, show(bad));
});

test("index.html không có chữ Việt ngoài comment và tên ngôn ngữ", () => {
  const html = read(join(SRC, "index.html")).replace(/<!--[\s\S]*?-->/g, (m) => m.replace(/[^\n]/g, ""));
  const bad = [];
  html.split("\n").forEach((l, i) => { if (VI_CHARS.test(l) && !/data-lang="vi"/.test(l)) bad.push(`index.html:${i + 1}  ${l.trim().slice(0, 100)}`); });
  assert.equal(bad.length, 0, show(bad));
});

// Văn bản tiếng Anh nằm cứng: cho phép tên riêng/định dạng.
const EN_OK = /^(Arial|Times New Roman|Calibri|Cambria|Georgia|Verdana|Tahoma|Segoe UI|Courier New|Letter|Legal|English|FoFreeXit|Aa|OK|PDF|PNG|JPG|JPEG|TIFF|HTML|DOCX|XLSX|PPTX|CSV|FDF|XFDF|OCR|AI|https?:\/\/\S*|(?:Ctrl|Shift|Alt)\+\S+)$/;
// TẠM cho phép: main.js openCreateFieldDialog còn placeholder="hoTen" — đã có khoá form.fieldNamePh, đổi sang t() rồi xoá dòng này.
const KNOWN_PENDING = [];

test("JS không gán chữ Anh nằm cứng vào textContent/title/placeholder/aria-label", () => {
  const re = /(?:\.(?:textContent|innerText|title|placeholder|alt|ariaLabel)\s*=\s*|setAttribute\(\s*["'](?:title|placeholder|aria-label|alt)["']\s*,\s*)(["'`])([^"'`$\n]*?)\1/g;
  const bad = [];
  for (const f of codeFiles) for (const { n, text } of codeLines(read(f))) {
    for (const m of text.matchAll(re)) {
      const v = m[2].trim();
      if (/[A-Za-z]{3,}/.test(v) && !EN_OK.test(v)) bad.push(`${rel(f)}:${n}  ${text.trim().slice(0, 110)}`);
    }
  }
  assert.equal(bad.length, 0, show(bad));
});

test("template HTML trong JS không có chữ Anh nằm cứng giữa thẻ / trong title,placeholder,aria-label", () => {
  const between = />\s*([A-Za-z][A-Za-z ,.!?:'’-]{3,}?)\s*<\/(?:button|span|label|b|i|p|div|h[1-6]|td|th|li|option|summary|a|strong|em)>/g;
  const attr = /\s(?:title|placeholder|aria-label|alt)=\\?"([^"$\\{}]*[A-Za-z]{3,}[^"$\\{}]*)\\?"/g;
  const bad = [];
  for (const f of codeFiles) for (const { n, text } of codeLines(read(f))) {
    for (const m of text.matchAll(between)) if (!EN_OK.test(m[1].trim())) bad.push(`${rel(f)}:${n}  ${text.trim().slice(0, 110)}`);
    for (const m of text.matchAll(attr)) if (!EN_OK.test(m[1].trim()) && !KNOWN_PENDING.some((p) => p.test(m[0]))) bad.push(`${rel(f)}:${n}  ${text.trim().slice(0, 110)}`);
  }
  assert.equal(bad.length, 0, show(bad));
});

test("index.html: mọi chữ hiển thị đều qua data-i18n* (không có văn bản/thuộc tính nằm cứng)", () => {
  const html = read(join(SRC, "index.html")).replace(/<!--[\s\S]*?-->/g, (m) => m.replace(/[^\n]/g, "")).replace(/<script[\s\S]*?<\/script>|<style[\s\S]*?<\/style>/g, (m) => m.replace(/[^\n]/g, ""));
  const lineOf = (i) => html.slice(0, i).split("\n").length;
  const bad = [];
  for (const m of html.matchAll(/<(\w+)\b([^>]*)>([^<>{]*[A-Za-z]{3,}[^<>]*)<\/\1>/g)) {
    if (/data-i18n(?!-)/.test(m[2]) || m[1] === "title") continue;
    if (!EN_OK.test(m[3].trim())) bad.push(`index.html:${lineOf(m.index)}  ${m[0].slice(0, 100)}`);
  }
  for (const m of html.matchAll(/\s(title|placeholder|aria-label|alt)="([^"]*[A-Za-z]{3,}[^"]*)"/g)) {
    // chấp nhận nếu cùng thẻ đã có data-i18n-* tương ứng (giá trị cứng chỉ là mặc định trước khi áp i18n)
    const tagStart = html.lastIndexOf("<", m.index);
    const tag = html.slice(tagStart, html.indexOf(">", m.index));
    if (/data-i18n/.test(tag) || EN_OK.test(m[2].trim())) continue;
    bad.push(`index.html:${lineOf(m.index)}  ${m[0].trim().slice(0, 100)}`);
  }
  assert.equal(bad.length, 0, show(bad));
});
