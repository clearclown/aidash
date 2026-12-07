export type Wake = "all" | "named" | { moderator: string };
export type Pair = [string, string];
export type Member = {
  id: string;
  why: string;
} & (
  | { agent: string }
  | { external_agent: string }
  | { person: string }
  | { node: string }
);
export type QueuedShape = {
  queue: string;
  body: Shape;
};
export type StarSpoke = string | QueuedShape;
export type ParallelSpec = Shape[] | QueuedShape;
export type QueueItemSpec = {
  item_id: string;
  instruction: string;
  inputs?: string[];
  completion_criteria?: string;
};
export type QueueSource =
  | { items: (string | QueueItemSpec)[] }
  | { manifest_path: string }
  | { glob: string };
// Host-managed dynamic scaling only. The protective ceiling is a person's
// control, keyed by (Thread, queue), and never part of the document (ADR 0188).
export type QueueScaling = {
  mode?: "dynamic";
};
export type LoadBalancing = {
  queue: string;
  source?: QueueSource;
  scaling?: QueueScaling;
  why: string;
};
export type Shape = { why: string } & (
  | { one: string }
  | { chain: string[] }
  | { star: { hub: string; spokes: StarSpoke[] } }
  | { tree: { root: string; children: Record<string, string[]> } }
  | { ring: { order: string[]; rounds: number } }
  | {
      mesh: {
        members: string[];
        pairs?: Pair[] | null;
        entry_points?: string[];
        exit_points?: string[];
      };
    }
  | {
      board: {
        members: string[];
        wake: Wake;
        entry_points?: string[];
        exit_points?: string[];
      };
    }
  | { series: Shape[] }
  | { parallel: ParallelSpec }
  | { overlay: [Shape, Shape] }
  | { substitute: { in: Shape; replace: string; with: Shape } }
  | { loop: { body: Shape; rounds: number } }
  | { queue: string; body: Shape }
);
export type Link = {
  id: string;
  participants: string[];
  writers: string[];
  ask: Pair[];
  pass: Pair[];
  wake?: Wake;
  why: string;
};
export type Topology = {
  participants: Member[];
  shape: Shape;
  threads: Link[];
  entry_points: string[];
  exit_points: string[];
  why_entry_exit: string;
  load_balancing?: LoadBalancing[];
};
export const memberKind = (p: Member) =>
  "agent" in p
    ? "agent"
    : "external_agent" in p
      ? "external_agent"
      : "node" in p
        ? "node"
        : "person";
export const wakeName = (w: Wake) =>
  typeof w === "string" ? w : "moderator · " + w.moderator;
export const shapeName = (s: Shape) =>
  "queue" in s ? "queue" : (Object.keys(s).find((k) => k !== "why") ?? "");
