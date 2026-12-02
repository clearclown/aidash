import test from "node:test";
import assert from "node:assert/strict";
import { layout, backRounds } from "../src/topology/layout.ts";
test("nested regions contain each Participant once, including shared overlay members", () => {
  const ring = {
    ring: { order: ["a", "b", "c"], rounds: 3 },
    why: "iteration",
  };
  const shape = { overlay: [ring, { one: "b", why: "review" }], why: "both" };
  const drawn = layout({
    shape,
    participants: ["a", "b", "c"].map((id) => ({ id })),
  });
  assert.equal(drawn.positions.size, 3);
  assert.equal(drawn.regions[0].shape.name, "overlay");
  assert.equal(drawn.regions[1].y > drawn.regions[0].y, true);
  assert.equal(backRounds(shape, "c", "a"), 3);
  assert.equal(backRounds(shape, "a", "c"), undefined);
});
import { checkDocument, reapply } from "../src/topology/edit-model.ts";
const one = {
  participants: [
    { id: "a", agent: "worker@1", role: "Review", why: "standard" },
  ],
  threads: [],
  shape: { one: "a", why: "standard" },
  entry_points: ["a"],
  exit_points: ["a"],
  why_entry_exit: "standard",
};
test("cheap checks agree with one-agent shape and diagnose an unknown exit and empty reason", () => {
  assert.deepEqual(checkDocument(JSON.stringify(one)), []);
  assert.match(
    checkDocument(
      JSON.stringify({ ...one, why_entry_exit: " ", exit_points: ["b"] }),
    ).join(" "),
    /Invalid work Participant b/,
  );
  assert.match(
    checkDocument(JSON.stringify({ ...one, why_entry_exit: " " })).join(" "),
    /reason/,
  );
});
test("reapplying retains concurrent Participants and edits to untouched fields", () => {
  const edited = structuredClone(one);
  edited.participants[0].role = "Writer";
  const latest = structuredClone(one);
  latest.participants[0].why = "Peer edit";
  latest.participants.push({ id: "b" });
  const merged = reapply(one, edited, latest);
  assert.equal(merged.participants[0].role, "Writer");
  assert.equal(merged.participants[0].why, "Peer edit");
  assert.equal(merged.participants[1].id, "b");
});
