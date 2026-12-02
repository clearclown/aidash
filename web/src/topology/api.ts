// Replace these wire adapters with the generated clients when the web OpenAPI export includes them.
import { apiFetch } from "../transport";
import type { TaskModel } from "../generated/models";
import type { Topology } from "./document";
export type Activity = "awake" | "asleep" | "waiting_on_person" | "failed";
export type MemberState = {
  id: string;
  state: Activity;
  current_work: { id: string; title: string; status: string } | null;
  cost_nanocredits: number | null;
  open_questions?: number;
  result?: string;
};
export type Snapshot = {
  conducted: boolean;
  conductor: {
    model: TaskModel | null;
    state: Activity;
    cost_nanocredits: number | null;
    goal: { goal: string | null };
  } | null;
  topology: { revision: number; document: Topology } | null;
  participants: MemberState[];
  can_write?: boolean;
  thread_ids?: Record<string, string>;
};
const base = (id: string) =>
  "/api/threads/" + encodeURIComponent(id) + "/topology";
export const readTopology = (id: string, signal?: AbortSignal) =>
  apiFetch<Snapshot>(base(id), { signal });
