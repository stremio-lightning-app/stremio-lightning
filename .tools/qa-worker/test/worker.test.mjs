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

  const { byId, sandbox } = runHtmlInVm(pageHtml, `/r/${created.id}`);
  assert.equal(byId.get("tally").innerHTML, "<span>1 to fix</span><span>1 passed</span>");
  assert.match(byId.get("view-root").innerHTML, /data-col="fixing"/);
  assert.equal(sandbox.mediaUrl("https://cdn.example/a.mp4"), "https://cdn.example/a.mp4");
  assert.equal(sandbox.mediaUrl("/media/a.mp4"), `/media/${created.id}/media/a.mp4`);
  assert.match(sandbox.newIssueUrl({ id: "x", title: "Bug", mediaFile: "https://cdn.example/a.mp4", priority: "Bug" }), /Evidence%3A%20https%3A%2F%2Fcdn\.example/);

  const reportJson = await (await worker.fetch(new Request(created.apiUrl), env)).json();
  const itemId = reportJson.items[0].id;

  for (const badIssueUrl of ["javascript:alert(1)", "https://"]) {
    const badUrlPatch = await worker.fetch(
      new Request(`https://qa.example/api/reports/${created.id}/items/${itemId}`, {
        method: "PATCH",
        headers: { Authorization: "Bearer secret-token", "Content-Type": "application/json" },
        body: JSON.stringify({ column: "fixing", issueUrl: badIssueUrl }),
      }),
      env,
    );
    assert.equal(badUrlPatch.status, 400);
  }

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
  const { byId: updatedById } = runHtmlInVm(updatedPageHtml, `/r/${created.id}`, `#${itemId}`);
  assert.equal(updatedById.get("tally").innerHTML, "<span>0 to fix</span><span>1 fixing</span><span>1 passed</span>");
  assert.match(updatedById.get("drawer").innerHTML, /View issue #140/);

  const updatedIndexHtml = await (await worker.fetch(new Request("https://qa.example/"), env)).text();
  const { byId: idxById } = runHtmlInVm(updatedIndexHtml, "/");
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

function runHtmlInVm(html, pathname, hash = "", extra = {}) {
  const makeEl = () => ({
    innerHTML: "",
    textContent: "",
    classList: { toggle() {}, add() {}, remove() {} },
    addEventListener() {},
    querySelectorAll: () => [],
  });
  const byId = new Map();
  const listeners = new Map();
  const sandbox = {
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: () => ({ matches: false }),
    location: { origin: "https://qa.example", pathname, hash },
    history: { replaceState() {} },
    document: {
      documentElement: { setAttribute() {}, getAttribute: () => "dark" },
      getElementById: (id) => byId.get(id) || byId.set(id, makeEl()).get(id),
      querySelectorAll: () => [],
    },
    window: { addEventListener: (t, fn) => listeners.set(t, fn) },
    console,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
    ...extra,
  };
  vm.createContext(sandbox);
  for (const [, s] of html.matchAll(/<script>([\s\S]*?)<\/script>/g)) vm.runInContext(s, sandbox);
  return { byId, listeners, sandbox };
}

test("extractQaTarget matches only configured worker origin and valid item ids", () => {
  assert.deepEqual(
    extractQaTarget(
      "See https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails.",
      "https://stremio-lightning-qa.hoxcof.workers.dev/",
    ),
    {
      workerUrl: "https://stremio-lightning-qa.hoxcof.workers.dev",
      reportId: "pr139-b5736a0-14aa00",
      itemId: "audio-tracks-keyboard-nav-fails",
    },
  );
  assert.deepEqual(
    extractQaTarget(
      "Card: [link](https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails)",
      "https://stremio-lightning-qa.hoxcof.workers.dev",
    ),
    {
      workerUrl: "https://stremio-lightning-qa.hoxcof.workers.dev",
      reportId: "pr139-b5736a0-14aa00",
      itemId: "audio-tracks-keyboard-nav-fails",
    },
  );
  for (const bad of [
    "https://attacker.example/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails",
    "https://other.example/?u=https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#audio-tracks-keyboard-nav-fails",
    "https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#..",
    "https://stremio-lightning-qa.hoxcof.workers.dev/r/pr139-b5736a0-14aa00#%2e%2e",
  ]) {
    assert.equal(extractQaTarget(bad, "https://stremio-lightning-qa.hoxcof.workers.dev"), null);
  }
});

test("needs-fix keeps Create GitHub issue even with prior issueUrl and focus retries until moved", async () => {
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

  const updatedReport = {
    ...report,
    items: [{ ...report.items[0], column: "fixing", updatedBy: "github", issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/140" }],
  };
  let calls = 0;
  const { byId, listeners } = runHtmlInVm(html, "/r/pr139-test", "#audio-nav", {
    fetch: async () => ({ ok: true, json: async () => (++calls === 1 ? report : updatedReport) }),
  });

  assert.match(byId.get("drawer").innerHTML, /Create GitHub issue/);
  byId.get("create-issue-btn").onclick();
  await listeners.get("focus")();
  assert.equal(byId.get("tally").innerHTML, "<span>1 to fix</span><span>0 passed</span>");
  await listeners.get("focus")();
  assert.equal(byId.get("tally").innerHTML, "<span>0 to fix</span><span>1 fixing</span><span>0 passed</span>");
  assert.match(byId.get("drawer").innerHTML, /View issue #140/);
});


test("focus refresh keeps retrying when card is already in fixing without issueUrl", async () => {
  const env = {
    QA_STORE: createMockKV(),
    QA_API_TOKEN: "secret-token",
    GITHUB_REPO: "https://github.com/stremio-lightning-app/stremio-lightning",
  };
  const report = {
    id: "pr143-manual-fixing",
    pr: "143",
    feature: "Manual fixing",
    items: [
      {
        id: "manual-item",
        title: "Already in fixing",
        priority: "Bug",
        blocker: false,
        scope: "pr",
        column: "fixing",
        mediaKind: "none",
        mediaFile: "",
        expected: "Links issue",
        actual: "No link yet",
        steps: [],
        logs: "",
        issueUrl: null,
      },
    ],
  };
  await env.QA_STORE.put("report:pr143-manual-fixing", JSON.stringify(report));
  const html = await (await worker.fetch(new Request("https://qa.example/r/pr143-manual-fixing"), env)).text();

  const syncedReport = {
    ...report,
    items: [{ ...report.items[0], updatedBy: "github", issueUrl: "https://github.com/stremio-lightning-app/stremio-lightning/issues/144" }],
  };
  let calls = 0;
  const { byId, listeners } = runHtmlInVm(html, "/r/pr143-manual-fixing", "#manual-item", {
    fetch: async () => ({ ok: true, json: async () => (++calls === 1 ? report : syncedReport) }),
  });

  assert.match(byId.get("drawer").innerHTML, /Create GitHub issue/);
  byId.get("create-issue-btn").onclick();
  await listeners.get("focus")();
  assert.match(byId.get("drawer").innerHTML, /Create GitHub issue/);
  await listeners.get("focus")();
  assert.match(byId.get("drawer").innerHTML, /View issue #144/);
  assert.equal(calls, 2);
  await listeners.get("focus")();
  assert.equal(calls, 2);
});

test("index treats legacy reports without fixing summary count as 0", async () => {
  const env = { QA_STORE: createMockKV(), QA_API_TOKEN: "secret-token" };
  await env.QA_STORE.put(
    "index",
    JSON.stringify([
      { id: "legacy-closed", pr: "100", feature: "Legacy Closed", commit: "aaa1111", os: "Linux", date: "2026-12-01", needsFix: 0, fixLater: 0, passed: 3 },
      { id: "legacy-open", pr: "101", feature: "Legacy Open", commit: "bbb2222", os: "Linux", date: "2026-12-02", needsFix: 2, fixLater: 0, passed: 1 },
    ]),
  );
  const html = await (await worker.fetch(new Request("https://qa.example/"), env)).text();
  const { byId } = runHtmlInVm(html, "/");
  assert.match(byId.get("runs-root").innerHTML, /0 to fix/);
  assert.match(byId.get("runs-root").innerHTML, /2 to fix/);
  assert.doesNotMatch(byId.get("runs-root").innerHTML, /NaN/);
  byId.get("f-open").onclick();
  assert.match(byId.get("runs-root").innerHTML, /Legacy Open/);
  assert.doesNotMatch(byId.get("runs-root").innerHTML, /Legacy Closed/);
});
