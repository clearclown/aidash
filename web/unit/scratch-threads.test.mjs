import { test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { bundleForTest } from "./bundle-for-test.mjs";

const { affectedLines, SHOWN_IN_CONFIRM } = await bundleForTest(
  import.meta.url,
  {
    stdin: {
      contents: `export * from "../src/scratch-threads-confirm.ts";`,
      resolveDir: fileURLToPath(new URL(".", import.meta.url)),
    },
  },
);

const t = (key) =>
  ({
    scratchRunningTasks: "Running Tasks",
    scratchThreadsUsing: "Threads using this space",
    scratchThreadsMore: "and {n} more",
    scratchThreadsHidden: "Threads you cannot see may also use this space.",
  })[key] ?? key;

const cards = (n) =>
  Array.from({ length: n }, (_, i) => ({
    number: 100 - i,
    title: `Request ${i + 1}`,
  }));

test("the confirmation lists five Cards and the API's true remainder", () => {
  const lines = affectedLines(t, cards(50), 120, []);
  assert.equal(SHOWN_IN_CONFIRM, 5);
  const shown = lines.split("\n").filter((line) => line.startsWith("T-"));
  assert.deepEqual(shown, [
    "T-100 Request 1",
    "T-99 Request 2",
    "T-98 Request 3",
    "T-97 Request 4",
    "T-96 Request 5",
  ]);
  // The page cache holds 50 Cards, but the API says 120 are readable.
  assert.ok(lines.includes("and 115 more"), lines);
  assert.ok(!lines.includes("+"), lines);
  assert.ok(lines.endsWith("Threads you cannot see may also use this space."));
});

test("the remainder does not change with the page the person has reached", () => {
  const first = affectedLines(t, cards(50), 60, []);
  const later = affectedLines(t, cards(50), 60, []);
  assert.ok(first.includes("and 55 more"), first);
  assert.equal(first, later);
});

test("a short list has no remainder line", () => {
  const lines = affectedLines(t, cards(3), 3, []);
  assert.ok(!lines.includes("and "), lines);
  assert.ok(lines.includes("T-100 Request 1"), lines);
  assert.ok(lines.includes("Threads you cannot see may also use this space."));
});

test("running Tasks come first and the hidden sentence is always added", () => {
  const lines = affectedLines(t, cards(1), 1, ["task-a", "task-b"]);
  assert.ok(lines.startsWith("\n\nRunning Tasks\ntask-a\ntask-b\n"), lines);
  assert.ok(lines.endsWith("Threads you cannot see may also use this space."));
  assert.ok(affectedLines(t, [], 0, []).includes("Threads you cannot see"));
});
