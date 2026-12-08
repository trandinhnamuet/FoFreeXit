// Tính toàn vẹn từ điển: vi/en cùng khoá, không rỗng, cùng placeholder, không khoá trùng.
import assert from "node:assert/strict";
import test from "node:test";
import { addLiteralKeys, dictFiles, loadI18N, read, rel } from "./i18n-harness.mjs";

const ctx = loadI18N("vi");
const { vi, en } = ctx.I18N.dict;
const ph = (s) => [...new Set([...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]))].sort().join(",");
const show = (a) => a.slice(0, 30).join("\n  ") + (a.length > 30 ? `\n  … +${a.length - 30}` : "");

test("mọi tệp i18n/*.js trên đĩa đều được index.html nạp", () => {
  const { onDisk, fromHtml } = dictFiles();
  const missing = onDisk.filter((f) => !fromHtml.includes(f)).map(rel);
  assert.deepEqual(missing, [], `tệp từ điển không có <script> trong index.html: ${missing}`);
});

test("từ điển không rỗng và mọi giá trị là chuỗi", () => {
  assert.ok(Object.keys(vi).length > 1000);
  const bad = [];
  for (const [l, d] of [["vi", vi], ["en", en]]) for (const [k, v] of Object.entries(d)) {
    if (typeof v !== "string") bad.push(`[${l}] ${k} không phải chuỗi`);
  }
  assert.deepEqual(bad, []);
});

test("vi và en có đúng cùng tập khoá", () => {
  const a = Object.keys(vi).filter((k) => !(k in en)).map((k) => `thiếu EN: ${k}`);
  const b = Object.keys(en).filter((k) => !(k in vi)).map((k) => `thiếu VI: ${k}`);
  assert.equal(a.length + b.length, 0, "\n  " + show([...a, ...b]));
});

test("không có chuỗi rỗng / chỉ khoảng trắng", () => {
  const bad = [];
  for (const [l, d] of [["vi", vi], ["en", en]]) for (const [k, v] of Object.entries(d)) {
    if (!String(v).trim()) bad.push(`[${l}] ${k}`);
  }
  assert.equal(bad.length, 0, "\n  " + show(bad));
});

test("placeholder {x} giống nhau giữa vi và en", () => {
  const bad = [];
  for (const k of Object.keys(vi)) if (k in en && ph(vi[k]) !== ph(en[k])) {
    bad.push(`${k}: vi{${ph(vi[k])}} en{${ph(en[k])}}`);
  }
  assert.equal(bad.length, 0, "\n  " + show(bad));
});

test("không còn placeholder dạng khác ({{x}}, %s, ${x}) lọt vào chuỗi", () => {
  const bad = [];
  for (const [l, d] of [["vi", vi], ["en", en]]) for (const [k, v] of Object.entries(d)) {
    if (/\{\{|\}\}|%[sd]|\$\{/.test(v)) bad.push(`[${l}] ${k}: ${v}`);
  }
  assert.equal(bad.length, 0, "\n  " + show(bad));
});

test("không có khoá trùng trong cùng một literal I18N.add (bị ghi đè âm thầm)", () => {
  const dups = [];
  for (const f of dictFiles().ordered) {
    const src = read(f);
    for (const blk of addLiteralKeys(src)) {
      const seen = new Map();
      for (const { key, line } of blk.keys) {
        if (seen.has(key)) dups.push(`${rel(f)}:${line} [${blk.lang}] "${key}" (đã có ở dòng ${seen.get(key)})`);
        else seen.set(key, line);
      }
    }
  }
  assert.equal(dups.length, 0, "\n  " + show(dups));
});

test("không có khoá bị định nghĩa ở nhiều tệp (tệp sau ghi đè tệp trước)", () => {
  const where = { vi: new Map(), en: new Map() };
  const dups = [];
  for (const f of dictFiles().ordered) {
    for (const blk of addLiteralKeys(read(f))) {
      for (const { key } of blk.keys) {
        const w = where[blk.lang];
        if (w.has(key) && w.get(key) !== f) dups.push(`[${blk.lang}] "${key}": ${rel(w.get(key))} và ${rel(f)}`);
        w.set(key, f);
      }
    }
  }
  assert.equal(dups.length, 0, "\n  " + show(dups));
});

test("số khoá trong source literal khớp với từ điển đã nạp (parser không sót)", () => {
  const n = { vi: 0, en: 0 };
  const uniq = { vi: new Set(), en: new Set() };
  for (const f of dictFiles().ordered) for (const blk of addLiteralKeys(read(f))) {
    for (const { key } of blk.keys) uniq[blk.lang].add(key);
  }
  assert.equal(uniq.vi.size, Object.keys(vi).length);
  assert.equal(uniq.en.size, Object.keys(en).length);
  void n;
});
