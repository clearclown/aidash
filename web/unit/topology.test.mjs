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
