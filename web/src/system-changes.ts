export type ChangeRow = {
  key: string;
  time: number;
  operations: string[];
  runs: string[];
  ambiguous: boolean;
  gap: boolean;
  added: Set<string>;
  modified: Set<string>;
  removed: Set<string>;
};

const strings = (value: unknown): string[] =>
  Array.isArray(value)
    ? value.filter((v): v is string => typeof v === "string")
    : [];

export function systemChangeRows(
  pages: readonly { data: string }[],
): ChangeRow[] {
  const decoder = new TextDecoder();
  const rows = new Map<string, ChangeRow>();
  let tail = "";
  let number = 0;
  for (const page of pages) {
    const bytes = Uint8Array.from(atob(page.data), (c) => c.charCodeAt(0));
    const lines = (tail + decoder.decode(bytes, { stream: true })).split("\n");
    tail = lines.pop() ?? "";
    for (const line of lines) {
      number++;
      let item;
      try {
        item = JSON.parse(line);
      } catch {
        item = null;
      }
      const changes = item?.changes;
      const gap = !changes || Boolean(item.gap);
      const operations = strings(
        item?.operation_ids ?? [item?.operation_id],
      ).sort();
      const runs = strings(item?.run_ids ?? [item?.run_id]).sort();
      const key =
        !gap && operations.length
          ? JSON.stringify([item.pod_uid, operations, runs])
          : String(number);
      const row = rows.get(key) ?? {
        key,
        operations,
        runs,
        gap,
        time: Number(item?.recorded_at ?? 0),
        ambiguous: item?.attribution === "ambiguous",
        added: new Set<string>(),
        modified: new Set<string>(),
        removed: new Set<string>(),
      };
      for (const kind of ["added", "modified", "removed"] as const) {
        for (const path of strings(changes?.[kind])) row[kind].add(path);
      }
      rows.set(key, row);
    }
  }
  return [...rows.values()].sort((a, b) => b.time - a.time);
}
