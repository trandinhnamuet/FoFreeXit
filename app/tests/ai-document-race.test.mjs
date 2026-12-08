import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/ai.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function markTextsForRedaction(texts) {");
const closing = /\r?\n  }\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "AI redaction function must exist");
const functionSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

test("AI redaction ignores search results from a document that was replaced", async () => {
  let resolveSearch;
  const state = { path: "old.pdf", redactMarks: [] };
  const context = {
    state,
    invoke: () => new Promise((resolve) => { resolveSearch = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource, context);
  const marking = context.markTextsForRedaction(["secret"]);
  state.path = "new.pdf";
  resolveSearch([{ pageIndex: 0, rect: { left: 1, bottom: 1, right: 2, top: 2 } }]);
  const result = await marking;
  assert.equal(result.added, 0);
  assert.equal(state.redactMarks.length, 0);
});
