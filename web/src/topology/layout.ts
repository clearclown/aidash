import { shapeName, type Shape, type Topology } from "./document.ts";
export type Region = {
  name: string;
  why: string;
  ids: string[];
  children: Region[];
  rounds?: number;
};
export function region(shape: Shape): Region {
  const children =
    "series" in shape
      ? shape.series
      : "parallel" in shape
        ? shape.parallel
        : "overlay" in shape
          ? shape.overlay
          : "substitute" in shape
            ? [shape.substitute.in, shape.substitute.with]
            : "loop" in shape
              ? [shape.loop.body]
              : [];
  const ids =
    "one" in shape
      ? [shape.one]
      : "chain" in shape
        ? shape.chain
        : "star" in shape
          ? [shape.star.hub, ...shape.star.spokes]
          : "ring" in shape
            ? shape.ring.order
            : "tree" in shape
              ? [
                  shape.tree.root,
                  ...Object.keys(shape.tree.children),
                  ...Object.values(shape.tree.children).flat(),
                ]
              : "board" in shape
                ? shape.board.members
                : "mesh" in shape
                  ? shape.mesh.members
                  : [];
  return {
    name: shapeName(shape),
    why: shape.why,
    ids: [...new Set(ids)],
    children: children.map(region),
    rounds:
      "loop" in shape
        ? shape.loop.rounds
        : "ring" in shape
          ? shape.ring.rounds
          : undefined,
  };
}
export type Point = { x: number; y: number };
export function layout(doc: Topology) {
  const positions = new Map<string, Point>();
  const regions: {
    path: string;
    shape: Region;
    x: number;
    y: number;
    width: number;
    height: number;
  }[] = [];
  const members = new Set(doc.participants.map((p) => p.id));
  const root = region(doc.shape);
  function place(
    r: Region,
    x: number,
    y: number,
    path: string,
  ): { width: number; height: number } {
    const visible = r.ids.filter((id) => members.has(id) && !positions.has(id));
    const cols = Math.min(4, Math.max(1, Math.ceil(Math.sqrt(visible.length))));
    let height = 76,
      width = 240;
    visible.forEach((id, i) =>
      positions.set(id, {
        x: x + 120 + (i % cols) * 208,
        y: y + 100 + Math.floor(i / cols) * 104,
      }),
    );
    if (visible.length) {
      width = 32 + cols * 208;
      height = 76 + Math.ceil(visible.length / cols) * 104;
    }
    r.children.forEach((child, i) => {
      const size = place(child, x + 16, y + height, path + "." + i);
      width = Math.max(width, size.width + 32);
      height += size.height + 16;
    });
    regions.push({ path, shape: r, x, y, width, height });
    return { width, height };
  }
  const size = place(root, 0, 0, "0");
  return { positions, regions: regions.reverse(), ...size };
}
// A ring or loop annotates only the return direction.
export function backRounds(
  shape: Shape,
  from: string,
  to: string,
): number | undefined {
  if (
    "ring" in shape &&
    shape.ring.order.at(-1) === from &&
    shape.ring.order[0] === to
  )
    return shape.ring.rounds;
  const r = region(shape);
  function ends(s: Region): string[] {
    return [...s.ids, ...s.children.flatMap(ends)];
  }
  function search(s: Region): number | undefined {
    const ids = ends(s);
    if (s.rounds && ids.at(-1) === from && ids[0] === to) return s.rounds;
    return s.children.map(search).find((n) => n !== undefined);
  }
  return search(r);
}
