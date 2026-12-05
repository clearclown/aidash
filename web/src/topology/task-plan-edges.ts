import type { PlannedTask, TaskPlanSnapshot } from "./api";

export type Dependency = PlannedTask["dependencies"][number];
export type Edge = {
  from: string;
  to: string;
  requirements: { receiver: string; dependency: Dependency }[];
};

export function dependencyEdges(
  entries: TaskPlanSnapshot["plan"]["entries"],
  open: ReadonlySet<string>,
) {
  const tasks = Object.values(entries).filter((entry) => !entry.retired);
  const representative = (id: string) => {
    let visible = id;
    let parent = entries[id]?.task.parent;
    while (parent && entries[parent]) {
      if (!open.has(parent)) visible = parent;
      parent = entries[parent].task.parent;
    }
    return visible;
  };
  const groups = new Map<string, Edge>();
  for (const { task } of tasks)
    for (const dependency of task.dependencies) {
      const from = representative(dependency.producer);
      const to = representative(task.id);
      if (!entries[from] || entries[from].retired || from === to) continue;
      const key = JSON.stringify([from, to]);
      const edge = groups.get(key) ?? { from, to, requirements: [] };
      edge.requirements.push({ receiver: task.id, dependency });
      groups.set(key, edge);
    }
  return [...groups.values()];
}
