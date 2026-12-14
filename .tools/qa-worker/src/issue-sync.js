import { COLUMN, REPORT_ID_PATTERN } from "./constants.js";

function escapeRegExp(s) {
  return String(s).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function extractQaTarget(body, workerUrl) {
  if (!body || !workerUrl) return null;
  const base = String(workerUrl).replace(/\/+$/, "");
  const re = new RegExp(
    "(?:^|[\\s(<[\"'`])" +
      escapeRegExp(base) +
      "/r/(" +
      REPORT_ID_PATTERN +
      ")#([a-zA-Z0-9](?:[a-zA-Z0-9._%-]*[a-zA-Z0-9_%-])?)",
  );
  const match = String(body).match(re);
  if (!match) return null;
  let decodedItemId;
  try {
    decodedItemId = decodeURIComponent(match[2]);
  } catch {
    return null;
  }
  if (!decodedItemId || decodedItemId === "." || decodedItemId === ".." || decodedItemId.includes("..") || decodedItemId.includes("/")) {
    return null;
  }
  return { workerUrl: base, reportId: match[1], itemId: decodedItemId };
}

export async function syncQaIssue({
  body,
  issueUrl,
  workerUrl,
  token,
  fetchImpl = globalThis.fetch,
}) {
  const target = extractQaTarget(body, workerUrl);
  if (!target) return { skipped: true, reason: "no-matching-link" };
  if (!token) throw new Error("Missing QA_API_TOKEN");

  const endpoint = `${target.workerUrl}/api/reports/${encodeURIComponent(target.reportId)}/items/${encodeURIComponent(target.itemId)}`;
  const res = await fetchImpl(endpoint, {
    method: "PATCH",
    headers: {
      Authorization: `Bearer ${token}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      column: COLUMN.FIXING,
      updatedBy: "github",
      issueUrl: issueUrl || "",
    }),
  });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(`QA worker PATCH failed (${res.status}): ${text}`);
  }
  return res.json();
}

export async function syncQaIssueFromEnv() {
  return syncQaIssue({
    body: process.env.ISSUE_BODY || "",
    issueUrl: process.env.ISSUE_URL || "",
    workerUrl: process.env.QA_WORKER_URL || "",
    token: process.env.QA_API_TOKEN || "",
  });
}
