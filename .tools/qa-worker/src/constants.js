export const COLUMN = Object.freeze({
  NEEDS_FIX: "needs-fix",
  FIX_LATER: "fix-later",
  FIXING: "fixing",
  PASSED: "passed",
});

export const COLUMNS = Object.freeze([
  Object.freeze({ key: COLUMN.NEEDS_FIX, label: "Needs fix" }),
  Object.freeze({ key: COLUMN.FIX_LATER, label: "Fix later" }),
  Object.freeze({ key: COLUMN.FIXING, label: "Fixing" }),
  Object.freeze({ key: COLUMN.PASSED, label: "Passed" }),
]);

export const VALID_COLUMNS = new Set(COLUMNS.map((c) => c.key));

export const REPORT_ID_PATTERN = "[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}";
export const SAFE_ID_RE = new RegExp(`^${REPORT_ID_PATTERN}$`);
