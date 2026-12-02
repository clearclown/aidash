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
test("only identical parallel components above eighty members collapse", () => {
  const members = Array.from({ length: 81 }, (_, i) => ({
    ...one.participants[0],
    id: "a" + i,
  }));
  const draw = (n) =>
    layout({
      ...one,
      participants: members.slice(0, n),
      shape: {
        parallel: members
          .slice(0, n)
          .map((m) => ({ one: m.id, why: "Independent scan" })),
        why: "Fan out",
      },
    });
  assert.equal(draw(80).positions.size, 80);
  const stacked = draw(81);
  assert.equal(stacked.positions.size, 1);
  assert.equal(stacked.regions[1].shape.copies, 81);
  members[80].role = "Review";
  assert.equal(draw(81).positions.size, 2);
});
test("board notes make a non-carrier reachable from an entering writer", () => {
  const doc = {
    ...one,
    participants: ["a", "b", "c"].map((id) => ({ ...one.participants[0], id })),
    shape: {
      board: { members: ["a", "b", "c"], wake: "named" },
      why: "standard",
    },
    threads: [
      {
        id: "room",
        participants: ["a", "b", "c"],
        writers: ["a"],
        ask: [],
        pass: [],
        wake: "named",
        why: "standard",
      },
    ],
  };
  assert.deepEqual(checkDocument(JSON.stringify(doc)), []);
  assert.ok(
    checkDocument(
      JSON.stringify({ ...doc, threads: [{ ...doc.threads[0], writers: [] }] }),
    ).some((v) => v.includes("Unreachable")),
  );
});
