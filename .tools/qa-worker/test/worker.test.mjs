import test from "node:test";
import assert from "node:assert/strict";
import vm from "node:vm";
import worker from "../src/index.js";
import { parseMarkdownReport } from "../src/markdown.js";
import { extractQaTarget, syncQaIssue } from "../src/issue-sync.js";

function createMockKV() {
  const store = new Map();
  return {
    async put(key, value, opts = {}) {
      let bytes;
      if (typeof value === "string") {
        bytes = new TextEncoder().encode(value);
      } else if (value instanceof ArrayBuffer) {
        bytes = new Uint8Array(value);
      } else if (value instanceof Uint8Array) {
        bytes = value;
      } else {
        bytes = new Uint8Array(await new Response(value).arrayBuffer());
      }
      store.set(key, { bytes, metadata: opts.metadata || null });
    },
    async get(key, type = "text") {
      const entry = store.get(key);
      if (!entry) return null;
      if (type === "json") return JSON.parse(new TextDecoder().decode(entry.bytes));
      if (type === "arrayBuffer") return entry.bytes.buffer.slice(entry.bytes.byteOffset, entry.bytes.byteOffset + entry.bytes.byteLength);
      return new TextDecoder().decode(entry.bytes);
    },
    async getWithMetadata(key, type = "text") {
      const entry = store.get(key);
      if (!entry) return { value: null, metadata: null };
      const value = await this.get(key, type);
      return { value, metadata: entry.metadata };
    },
    async delete(key) {
      store.delete(key);
    },
    async list({ prefix = "" } = {}) {
      const keys = [];
      for (const k of store.keys()) {
        if (k.startsWith(prefix)) keys.push({ name: k });
      }
      return { keys };
    },
  };
}

const SAMPLE_MD = `---
pr: 116
commit: a412c6c
branch: feat/picture-in-picture
feature: Picture-in-Picture
date: 2026-12-02
os: Debian 13 X11
---

<!-- agent comment stripped -->

## Findings

### Rapid p toggle corrupts saved PiP size
- **Severity:** \`Blocker\`
- **Scope:** \`pr\`
- **Evidence:** \`media/rapid-toggle.mp4 (0:11)\`
- **Expected:** Keeps 480x270.
- **Actual:** Saves 1328x717.
- **Repro steps:**
  1. Open stream.
  2. Press p 10 times.
- **Logs:**
  \`\`\`text
  settings.json => 1328x717
  \`\`\`

### Normal fullscreen exit shifts window
- **Severity:** \`Older bug\`
- **Scope:** \`pre-existing\`
- **Evidence:** \`media/fullscreen.png (320x180)\`
- **Expected:** Restores (296, 189).
- **Actual:** Restores (591, 358).
- **Logs:**
  \`\`\`text
  none emitted
  \`\`\`

## Passed

### Enter and exit PiP smoothly
- **Evidence:** \`media/enter-exit.mp4 (0:08)\`
- **Expected:** Works cleanly.
- **Actual:** Verified.
`;

test("parseMarkdownReport maps sections, columns, media, and logs", () => {
  const parsed = parseMarkdownReport(SAMPLE_MD);
  assert.equal(parsed.pr, "116");
  assert.equal(parsed.commit, "a412c6c");
  assert.equal(parsed.items.length, 3);

  const [blocker, older, passed] = parsed.items;
  assert.equal(blocker.column, "needs-fix");
  assert.equal(blocker.blocker, true);
  assert.equal(blocker.mediaKind, "video");
  assert.equal(blocker.mediaFile, "media/rapid-toggle.mp4");
  assert.equal(blocker.duration, "0:11");
  assert.deepEqual(blocker.steps, ["Open stream.", "Press p 10 times."]);
  assert.equal(blocker.logs, "settings.json => 1328x717");

  assert.equal(older.column, "fix-later");
  assert.equal(older.mediaKind, "screenshot");
  assert.equal(older.logs, "");

  assert.equal(passed.column, "passed");
  assert.equal(passed.priority, "Passed");
});

test("worker handles KV upload, auth, inline range media, HTML render, PATCH triage, and DELETE", async () => {
  const env = {
    QA_STORE: createMockKV(),
    QA_API_TOKEN: "secret-token",
    GITHUB_REPO: "https://github.com/stremio-lightning-app/stremio-lightning",
  };

  const favRes = await worker.fetch(new Request("https://qa.example/favicon.png"), env);
  assert.equal(favRes.status, 200);
  assert.equal(favRes.headers.get("Content-Type"), "image/png");
  assert.ok((await favRes.arrayBuffer()).byteLength > 1000);

  const missingSecret = await worker.fetch(
    new Request("https://qa.example/api/reports", { method: "POST", body: SAMPLE_MD }),
    { QA_STORE: env.QA_STORE },
  );
  assert.equal(missingSecret.status, 401);

  const unauth = await worker.fetch(
    new Request("https://qa.example/api/reports", { method: "POST", body: SAMPLE_MD }),
    env,
  );
  assert.equal(unauth.status, 401);

  const createdRes = await worker.fetch(
    new Request("https://qa.example/api/reports", {
      method: "POST",
      headers: { Authorization: "Bearer secret-token", "Content-Type": "text/markdown" },
      body: SAMPLE_MD,
    }),
    env,
  );
  assert.equal(createdRes.status, 201);
  const created = await createdRes.json();
  assert.match(created.id, /^pr116-a412c6c-/);

  const videoBytes = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
  const putMedia = await worker.fetch(
    new Request(`${created.mediaUploadBase}/media/rapid-toggle.mp4`, {
      method: "PUT",
      headers: { Authorization: "Bearer secret-token", "Content-Type": "text/html" },
      body: videoBytes,
    }),
    env,
  );
  assert.equal(putMedia.status, 201);

  const rangeRes = await worker.fetch(
    new Request(`https://qa.example/media/${created.id}/media/rapid-toggle.mp4`, {
      headers: { Range: "bytes=0-3" },
    }),
    env,
  );
  assert.equal(rangeRes.status, 206);
  assert.equal(rangeRes.headers.get("Content-Disposition"), "inline");
  assert.equal(rangeRes.headers.get("Content-Range"), "bytes 0-3/10");
  assert.equal(rangeRes.headers.get("Content-Type"), "video/mp4");
  assert.deepEqual(new Uint8Array(await rangeRes.arrayBuffer()), new Uint8Array([0, 1, 2, 3]));

  const indexHtml = await (await worker.fetch(new Request("https://qa.example/"), env)).text();
  const pageRes = await worker.fetch(new Request(created.url), env);
  assert.equal(pageRes.status, 200);
  const pageHtml = await pageRes.text();
  assert.match(pageHtml, /Picture-in-Picture/);
  assert.match(pageHtml, /corner-shape: squircle/);
  for (const html of [indexHtml, pageHtml]) {
    for (const [, script] of html.matchAll(/<script>([\s\S]*?)<\/script>/g)) {
      new vm.Script(script);
    }
  }

  const pageScripts = [...pageHtml.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
  const makeEl = () => ({
    innerHTML: "",
    textContent: "",
    classList: { toggle() {}, add() {}, remove() {} },
    addEventListener() {},
    querySelectorAll: () => [],
  });
  const byId = new Map();
  const windowListeners = new Map();
  const sandbox = {
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: () => ({ matches: false }),
    location: { origin: "https://qa.example", pathname: `/r/${created.id}`, hash: "" },
    history: { replaceState() {} },
    document: {
      documentElement: { setAttribute() {}, getAttribute: () => "dark" },
      getElementById: (id) => byId.get(id) || byId.set(id, makeEl()).get(id),
      querySelectorAll: () => [],
    },
    window: {
      addEventListener(type, fn) {
        windowListeners.set(type, fn);
      },
    },
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
  };
  vm.createContext(sandbox);
  for (const s of pageScripts) vm.runInContext(s, sandbox);
  assert.equal(byId.get("tally").innerHTML, "<span>1 to fix</span><span>1 passed</span>");
  assert.match(byId.get("view-root").innerHTML, /data-col="fixing"/);
  assert.equal(sandbox.mediaUrl("https://cdn.example/a.mp4"), "https://cdn.example/a.mp4");
  assert.equal(sandbox.mediaUrl("/media/a.mp4"), `/media/${created.id}/media/a.mp4`);
  assert.match(sandbox.issueUrl({ id: "x", title: "Bug", mediaFile: "https://cdn.example/a.mp4", priority: "Bug" }), /Evidence%3A%20https%3A%2F%2Fcdn\.example/);

  const reportJson = await (await worker.fetch(new Request(created.apiUrl), env)).json();
  const itemId = reportJson.items[0].id;

  const badUrlPatch = await worker.fetch(
    new Request(`https://qa.example/api/reports/${created.id}/items/${itemId}`, {
      method: "PATCH",
      headers: { Authorization: "Bearer secret-token", "Content-Type": "application/json" },
      body: JSON.stringify({ column: "fixing", issueUrl: "javascript:alert(1)" }),
    }),
    env,
  );
  assert.equal(badUrlPatch.status, 400);

  let foreignFetchCalled = false;
  const ignoredSync = await syncQaIssue({
    body: `QA report: https://evil.example/r/${created.id}#${itemId}`,
    issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/140",
    workerUrl: "https://qa.example",
    token: "secret-token",
    fetchImpl: () => {
      foreignFetchCalled = true;
      throw new Error("should not call foreign host");
    },
  });
  assert.equal(ignoredSync.skipped, true);
  assert.equal(foreignFetchCalled, false);

  const synced = await syncQaIssue({
    body: `QA report: https://qa.example/r/${created.id}#${itemId}\nPR #116`,
    issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/140",
    workerUrl: "https://qa.example/",
    token: "secret-token",
    fetchImpl: (input, init) => worker.fetch(new Request(input, init), env),
  });
  assert.equal(synced.item.column, "fixing");
  assert.equal(synced.item.updatedBy, "github");
  assert.equal(synced.item.issueUrl, "https://github.com/stremio-lightning-app/stremio-lightning/issues/140");
  assert.equal(synced.summary.needsFix, 0);
  assert.equal(synced.summary.fixing, 1);

  const updatedPageHtml = await (await worker.fetch(new Request(created.url), env)).text();
  const updatedById = new Map();
  const updatedSandbox = {
    ...sandbox,
    location: { origin: "https://qa.example", pathname: `/r/${created.id}`, hash: `#${itemId}` },
    document: {
      documentElement: { setAttribute() {}, getAttribute: () => "dark" },
      getElementById: (id) => updatedById.get(id) || updatedById.set(id, makeEl()).get(id),
      querySelectorAll: () => [],
    },
    window: { addEventListener() {} },
  };
  vm.createContext(updatedSandbox);
  for (const [, s] of updatedPageHtml.matchAll(/<script>([\s\S]*?)<\/script>/g)) {
    vm.runInContext(s, updatedSandbox);
  }
  assert.equal(updatedById.get("tally").innerHTML, "<span>0 to fix</span><span>1 fixing</span><span>1 passed</span>");
  assert.match(updatedById.get("drawer").innerHTML, /View issue #140/);

  const updatedIndexHtml = await (await worker.fetch(new Request("https://qa.example/"), env)).text();
  const idxById = new Map();
  const idxSandbox = {
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: () => ({ matches: false }),
    document: {
      documentElement: { setAttribute() {}, getAttribute: () => "dark" },
      getElementById: (id) => idxById.get(id) || idxById.set(id, makeEl()).get(id),
      querySelectorAll: () => [],
    },
    encodeURIComponent,
  };
  vm.createContext(idxSandbox);
  for (const [, s] of updatedIndexHtml.matchAll(/<script>([\s\S]*?)<\/script>/g)) {
    vm.runInContext(s, idxSandbox);
  }
  assert.match(idxById.get("runs-root").innerHTML, /1 fixing/);
  idxById.get("f-open").onclick();
  assert.match(idxById.get("runs-root").innerHTML, /Picture-in-Picture/);

  const patchRes = await worker.fetch(
    new Request(`https://qa.example/api/reports/${created.id}/items/${itemId}`, {
      method: "PATCH",
      headers: { Authorization: "Bearer secret-token", "Content-Type": "application/json" },
      body: JSON.stringify({ column: "passed", updatedBy: "agent", fixedInCommit: "518dfda" }),
    }),
    env,
  );
  assert.equal(patchRes.status, 200);
  const patched = await patchRes.json();
  assert.equal(patched.item.column, "passed");
  assert.equal(patched.summary.needsFix, 0);
  assert.equal(patched.summary.fixing, 0);
  assert.equal(patched.summary.passed, 2);

  const delRes = await worker.fetch(
    new Request(created.apiUrl, {
      method: "DELETE",
      headers: { Authorization: "Bearer secret-token" },
    }),
    env,
  );
  assert.equal(delRes.status, 200);
  const afterDel = await worker.fetch(new Request(created.url), env);
  assert.equal(afterDel.status, 404);
});

test("extractQaTarget matches only configured worker origin", () => {
  assert.deepEqual(
    extractQaTarget(
      "QA report: https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails",
      "https://stremio-lightning-qa.hoxcof.workers.dev/",
    ),
    {
      workerUrl: "https://stremio-lightning-qa.hoxcof.workers.dev",
      reportId: "pr139-b5736a0-14aa00",
      itemId: "audio-tracks-keyboard-nav-fails",
    },
  );
  assert.equal(
    extractQaTarget(
      "QA report: https://attacker.example/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails",
      "https://stremio-lightning-qa.hoxcof.workers.dev",
    ),
    null,
  );
});

test("needs-fix keeps Create GitHub issue even with prior issueUrl and focus refreshes after click", async () => {
  const env = {
    QA_STORE: createMockKV(),
    QA_API_TOKEN: "secret-token",
    GITHUB_REPO: "https://github.com/stremio-lightning-app/stremio-lightning",
  };
  const report = {
    id: "pr139-test",
    pr: "139",
    feature: "Audio tracks",
    items: [
      {
        id: "audio-nav",
        title: "Audio nav fails",
        priority: "Bug",
        blocker: false,
        scope: "pr",
        column: "needs-fix",
        mediaKind: "none",
        mediaFile: "",
        expected: "Switches track",
        actual: "Jumps back",
        steps: [],
        logs: "",
        issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/132",
      },
    ],
  };
  await env.QA_STORE.put("report:pr139-test", JSON.stringify(report));
  const html = await (await worker.fetch(new Request("https://qa.example/r/pr139-test"), env)).text();

  const makeEl = () => ({
    innerHTML: "",
    textContent: "",
    classList: { toggle() {}, add() {}, remove() {} },
    addEventListener() {},
  });
  const byId = new Map();
  const listeners = new Map();
  const updatedReport = {
    ...report,
    items: [{ ...report.items[0], column: "fixing", updatedBy: "github", issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/140" }],
  };
  const sandbox = {
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: () => ({ matches: false }),
    location: { origin: "https://qa.example", pathname: "/r/pr139-test", hash: "#audio-nav" },
    history: { replaceState() {} },
    document: {
      documentElement: { setAttribute() {}, getAttribute: () => "dark" },
      getElementById: (id) => byId.get(id) || byId.set(id, makeEl()).get(id),
      querySelectorAll: () => [],
    },
    window: { addEventListener: (t, fn) => listeners.set(t, fn) },
    fetch: async () => ({ ok: true, json: async () => updatedReport }),
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
  };
  vm.createContext(sandbox);
  for (const [, s] of html.matchAll(/<script>([\s\S]*?)<\/script>/g)) vm.runInContext(s, sandbox);

  assert.match(byId.get("drawer").innerHTML, /Create GitHub issue/);
  byId.get("create-issue-btn").onclick();
  await listeners.get("focus")();
  assert.equal(byId.get("tally").innerHTML, "<span>0 to fix</span><span>1 fixing</span><span>0 passed</span>");
  assert.match(byId.get("drawer").innerHTML, /View issue #140/);
});
