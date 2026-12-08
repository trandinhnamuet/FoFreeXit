import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");

function block(marker) {
  const start = source.indexOf(marker);
  const closing = /\r?\n}\r?\n\r?\n/.exec(source.slice(start));
  assert.ok(start >= 0 && closing, `${marker} must exist`);
  return source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);
}

function deferred() {
  let resolve;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}

test("an older search result cannot replace a newer query", async () => {
  const calls = [];
  const elements = {
    searchBox: { value: "old" },
    searchCount: { textContent: "" },
    searchCase: { checked: false },
  };
  const state = { path: "a.pdf", hits: [], hitIdx: -1 };
  const context = {
    state,
    $: (id) => elements[id],
    clearAllHighlights() {},
    drawHighlightsForVisible() {},
    gotoHit() {},
    invoke(_cmd, args) {
      const call = deferred();
      calls.push({ ...call, args });
      return call.promise;
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("let searchTimer;"), context);
  const older = context.runSearch();
  elements.searchBox.value = "new";
  const newer = context.runSearch();
  calls[1].resolve([{ pageIndex: 0 }]);
  await newer;
  calls[0].resolve([{ pageIndex: 9 }, { pageIndex: 10 }]);
  await older;
  assert.equal(state.hits.length, 1);
  assert.equal(elements.searchCount.textContent, "0/1");
});

test("a text layer from the previous document cannot enter the new cache", async () => {
  const oldSlot = { querySelector: () => ({ innerHTML: "" }) };
  const state = { path: "old.pdf", slots: [oldSlot], textLayers: {} };
  const request = deferred();
  const context = {
    state,
    invoke: () => request.promise,
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("async function buildTextLayer(idx)"), context);
  const loading = context.buildTextLayer(0);
  state.path = "new.pdf";
  state.slots = [{}];
  request.resolve([{ ch: "old" }]);
  await loading;
  assert.equal(state.textLayers[0], undefined);
});

test("form count from the previous document cannot replace the new count", async () => {
  const request = deferred();
  const state = { path: "old.pdf", formFields: [] };
  const elements = { fmCount: { textContent: "0" }, formHint: { textContent: "" } };
  const context = {
    state,
    $: (id) => elements[id],
    invoke: () => request.promise,
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("async function refreshFormCount()"), context);
  const loading = context.refreshFormCount();
  state.path = "new.pdf";
  request.resolve([{ name: "old field" }]);
  await loading;
  assert.equal(state.formFields.length, 0);
  assert.equal(elements.fmCount.textContent, "0");
});

test("form dialog cannot show fields from a previous document", async () => {
  const request = deferred();
  const state = { path: "old.pdf" };
  let modalCount = 0;
  const context = {
    state,
    invoke: () => request.promise,
    openModal: () => { modalCount++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("async function openFillForm()"), context);
  const loading = context.openFillForm();
  state.path = "new.pdf";
  request.resolve([{ name: "old field" }]);
  await loading;
  assert.equal(modalCount, 0);
});
