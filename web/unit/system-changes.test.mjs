import test from "node:test";
import assert from "node:assert/strict";
import { systemChangeRows } from "../src/system-changes.ts";

test("keeps the server page order, names and path sets", () => {
  const pages = [
    {
      rows: [
        {
          time: 2,
          operations: ["a"],
          runs: [{ id: "r", name: "Report run" }],
          ambiguous: false,
          gap: false,
          added: ["q"],
          modified: [],
          removed: [],
        },
        {
          time: 1,
          operations: ["a"],
          runs: [{ id: "r", name: "Report run" }],
          ambiguous: false,
          gap: false,
          added: ["日本"],
          modified: [],
          removed: [],
        },
      ],
    },
    {
      rows: [
        {
          time: 3,
          operations: ["a", "b"],
          runs: [
            { id: "r", name: "Report run" },
            { id: "s", name: null },
          ],
          ambiguous: true,
          gap: false,
          added: [],
          modified: ["p", "p"],
          removed: [],
        },
        {
          time: 4,
          operations: [],
          runs: [],
          ambiguous: false,
          gap: true,
          added: [],
          modified: [],
          removed: [],
        },
      ],
    },
  ];
  const rows = systemChangeRows(pages);
  assert.deepEqual(
    rows.map((row) => row.time),
    [2, 1, 3, 4],
  );
  assert.deepEqual(rows[0].runs, [{ id: "r", name: "Report run" }]);
  assert.ok(rows[3].gap);
  assert.ok(rows[2].ambiguous);
  assert.deepEqual(rows[2].operations, ["a", "b"]);
  assert.deepEqual([...rows[0].added], ["q"]);
  assert.deepEqual([...rows[1].added], ["日本"]);
  assert.deepEqual([...rows[2].modified], ["p"]);
  // Keys are stable across refreshes because they do not include a mutable row index.
  assert.deepEqual(
    systemChangeRows(pages).map((row) => row.key),
    rows.map((row) => row.key),
  );
});
