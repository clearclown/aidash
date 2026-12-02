import test from "node:test";
import assert from "node:assert/strict";
import { systemChangeRows } from "../src/system-changes.ts";

test("reads split UTF-8 and groups paths without assigning concurrent work to a command", () => {
  const rows = [
    {
      recorded_at: 1,
      operation_ids: ["a"],
      run_id: "r",
      changes: { added: ["日本"] },
    },
    {
      recorded_at: 2,
      operation_ids: ["a"],
      run_id: "r",
      changes: { modified: ["p", "p"] },
    },
    {
      recorded_at: 3,
      operation_ids: ["b", "a"],
      run_ids: ["r", "s"],
      attribution: "ambiguous",
      changes: { removed: ["q"] },
    },
    { recorded_at: 4, gap: "overflow" },
    { recorded_at: 5, run_id: "legacy", changes: { added: ["q"] } },
  ];
  const bytes = Buffer.from(
    rows.map((row) => JSON.stringify(row)).join("\n") + "\n",
  );
  const cut = bytes.indexOf("日") + 1;
  const pages = [bytes.subarray(0, cut), bytes.subarray(cut)].map((chunk) => ({
    data: chunk.toString("base64"),
  }));
  assert.equal(systemChangeRows(pages.slice(0, 1)).length, 0);
  const [legacy, gap, concurrent, command] = systemChangeRows(pages);
  assert.deepEqual(legacy.runs, ["legacy"]);
  assert.ok(gap.gap);
  assert.ok(concurrent.ambiguous);
  assert.deepEqual(concurrent.operations, ["a", "b"]);
  assert.deepEqual([...command.added], ["日本"]);
  assert.deepEqual([...command.modified], ["p"]);
});
