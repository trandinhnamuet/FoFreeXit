// E2E harness cho FoFreeXit: chạy app thật, điều khiển WebView2 qua Chrome
// DevTools Protocol. Dùng: import { launchApp } from "./cdp.mjs";
//
//   const app = await launchApp({ exe, port: 9333, tag: "group1" });
//   await app.invoke("open_document", { path });          // gọi lệnh backend thật qua IPC
//   await app.eval("state.pages.length");                  // chạy JS trong trang
//   app.pickNext("pick_save_pdf", "C:/tmp/out.pdf");       // trả lời hộp thoại chọn tệp kế tiếp
//   app.errors                                             // lỗi JS / console.error đã gom
//   await app.close();
import { spawn, execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Các lệnh mở hộp thoại hệ thống → không tự động hoá được, phải chặn.
export const PICKERS = /^(pick_|.*_pick_|.*pick.*)/;

export async function launchApp({ exe, port = 9333, tag = "e2e", args = [], env = {}, root }) {
  const base = root || path.join(path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1")), "run");
  const dataDir = path.join(base, `webview-${tag}`);
  fs.mkdirSync(dataDir, { recursive: true });
  const child = spawn(exe, args, {
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
      WEBVIEW2_USER_DATA_FOLDER: dataDir,
      ...env,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const procLog = [];
  child.stdout.on("data", (d) => procLog.push(String(d)));
  child.stderr.on("data", (d) => procLog.push(String(d)));
  let exited = null;
  child.on("exit", (code) => { exited = code; });

  let target;
  for (let i = 0; i < 120 && !target; i++) {
    if (exited !== null) throw new Error(`app thoát sớm (code ${exited}): ${procLog.join("")}`);
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      target = list.find((t) => t.type === "page");
    } catch (_) {}
    if (!target) await sleep(500);
  }
  if (!target) throw new Error("không kết nối được DevTools của WebView2");

  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  let seq = 0;
  const pending = new Map();
  const errors = [];
  const consoleLog = [];
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) {
      const { res, rej } = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? rej(new Error(JSON.stringify(msg.error))) : res(msg.result);
      return;
    }
    if (msg.method === "Runtime.exceptionThrown") {
      const d = msg.params.exceptionDetails;
      errors.push(`[exception] ${d.exception?.description || d.text} @${d.url || ""}:${d.lineNumber}`);
    } else if (msg.method === "Runtime.consoleAPICalled") {
      const text = msg.params.args.map((a) => a.value ?? a.description ?? "").join(" ");
      consoleLog.push(`[${msg.params.type}] ${text}`);
      if (msg.params.type === "error") errors.push(`[console.error] ${text}`);
    } else if (msg.method === "Page.javascriptDialogOpening") {
      errors.push(`[js-dialog:${msg.params.type}] ${msg.params.message}`);
      send("Page.handleJavaScriptDialog", { accept: true }).catch(() => {});
    }
  };
  function send(method, params = {}) {
    const id = ++seq;
    ws.send(JSON.stringify({ id, method, params }));
    return new Promise((res, rej) => pending.set(id, { res, rej }));
  }
  await send("Runtime.enable");
  await send("Page.enable");

  async function evaluate(expression, { timeout = 120000 } = {}) {
    const r = await Promise.race([
      send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }),
      sleep(timeout).then(() => { throw new Error(`timeout ${timeout}ms: ${expression.slice(0, 120)}`); }),
    ]);
    if (r.exceptionDetails) {
      throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    }
    return r.result.value;
  }

  // Chờ UI khởi động xong (main.js đã chạy, state có sẵn).
  for (let i = 0; i < 60; i++) {
    try { if (await evaluate("typeof state === 'object' && !!window.__TAURI_INTERNALS__")) break; } catch (_) {}
    await sleep(500);
  }
  // Chặn hộp thoại chọn tệp. __TAURI_INTERNALS__.invoke và __TAURI__.core đều
  // bị đóng băng (không gán đè được) → chặn ở tầng vận chuyển IPC: Tauri v2 gọi
  // fetch("http://ipc.localhost/<lệnh>") lúc gọi lệnh, mà window.fetch ghi đè được.
  // Lệnh chọn tệp trả theo hàng đợi do test đặt; hết hàng đợi → null (như Huỷ).
  await evaluate(`(() => {
    if (window.__E2E) return;
    const origFetch = window.fetch.bind(window);
    const RX = ${PICKERS};
    window.__E2E = { picks: {}, calls: [], failures: [] };
    const reply = (v) => new Response(JSON.stringify(v), {
      status: 200, headers: { "Tauri-Response": "ok", "Content-Type": "application/json" } });
    window.fetch = async (input, init) => {
      const url = typeof input === "string" ? input : (input && input.url) || "";
      let u = null;
      try { u = new URL(url, location.href); } catch (_) {}
      const isIpc = u && (u.hostname === "ipc.localhost" || u.protocol === "ipc:");
      if (!isIpc) return origFetch(input, init);
      const cmd = decodeURIComponent(u.pathname.slice(1));
      if (RX.test(cmd) && !cmd.startsWith("plugin:")) {
        const q = window.__E2E.picks[cmd];
        const v = q && q.length ? q.shift() : null;
        window.__E2E.calls.push({ cmd, picked: v });
        return reply(v);
      }
      const t0 = performance.now();
      const res = await origFetch(input, init);
      const ms = Math.round(performance.now() - t0);
      if (res.headers.get("Tauri-Response") === "error") {
        let body = "";
        try { body = await res.clone().text(); } catch (_) {}
        window.__E2E.calls.push({ cmd, ms, error: body.slice(0, 300) });
        window.__E2E.failures.push({ cmd, args: String(init && init.body || "").slice(0, 300), error: body.slice(0, 500) });
      } else {
        window.__E2E.calls.push({ cmd, ms });
      }
      return res;
    };
    window.confirm = () => true;
    window.alert = () => {};
  })()`);

  return {
    send,
    eval: evaluate,
    errors,
    consoleLog,
    procLog,
    get exited() { return exited; },
    /** Gọi lệnh backend thật (qua IPC, không qua hàng đợi picker). */
    invoke(cmd, args = {}, timeout = 180000) {
      return evaluate(`window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`, { timeout });
    },
    /** Lần gọi `cmd` (lệnh chọn tệp) kế tiếp trả `value`. */
    pickNext(cmd, value) {
      return evaluate(`(window.__E2E.picks[${JSON.stringify(cmd)}] ||= []).push(${JSON.stringify(value)})`);
    },
    async uiFailures() { return evaluate("window.__E2E.failures.splice(0)"); },
    async screenshot(file) {
      const r = await send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(file, Buffer.from(r.data, "base64"));
    },
    async close() {
      try { ws.close(); } catch (_) {}
      try { execSync(`taskkill /PID ${child.pid} /T /F`, { stdio: "ignore", timeout: 10000 }); } catch (_) {}
      try { child.stdout.destroy(); child.stderr.destroy(); child.unref(); } catch (_) {}
      await sleep(500);
    },
  };
}
