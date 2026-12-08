import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/docsec.js", import.meta.url)), "utf8");
const start = source.indexOf("    async function find() {");
const closing = /\r?\n    }\r?\n    q\("dsSrFind"\)/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "redaction search function must exist");
const functionSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

test("redaction search cannot show results for a document that was replaced", async () => {
  let resolveSearch;
  let current = true;
  let renders = 0;
  let closes = 0;
  const elements = {
    dsSrErr: { textContent: "" }, dsSrCase: { checked: false },
    dsSrTerms: { value: "secret" }, dsSrWord: { checked: false },
    dsSrRegex: { value: "" }, dsSrScope: { value: "all" },
    dsSrRange: { value: "" }, dsSrFind: { disabled: false },
    dsSrCount: { textContent: "" }, dsSrResults: { innerHTML: "" },
  };
  const context = {
    current: () => current,
    path: "old.pdf",
    box: { isConnected: true, querySelectorAll: () => [] },
    q: (id) => elements[id],
    mode: "terms",
    srLast: {},
    state: { path: "old.pdf" },
    t: (key, args) => args?.e ? `${key}:${args.e}` : key,
    closeModal: () => { closes++; },
    render: () => { renders++; },
    invoke: () => new Promise((resolve) => { resolveSearch = resolve; }),
  };
  runInNewContext(functionSource, context);
  const searching = context.find();
  assert.equal(typeof resolveSearch, "function", JSON.stringify(elements));
  current = false;
  resolveSearch([{ text: "secret", pageIndex: 0 }]);
  await searching;
  assert.equal(renders, 0);
  assert.equal(closes, 1);
});
