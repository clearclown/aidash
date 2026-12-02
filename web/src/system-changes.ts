export type ChangeRun = { id: string; name?: string | null };

export type ChangeRow = {
  key: string;
  time: number;
  operations: string[];
  runs: ChangeRun[];
  ambiguous: boolean;
  gap: boolean;
  added: Set<string>;
  modified: Set<string>;
  removed: Set<string>;
};

type ApiRow = {
  time: number;
  operations: string[];
  runs: ChangeRun[];
  ambiguous: boolean;
  gap: boolean;
  added: string[];
  modified: string[];
  removed: string[];
};

/** Flatten the server's stable pages in the order the server returned them. */
export function systemChangeRows(
  pages: readonly { rows: ApiRow[] }[],
): ChangeRow[] {
  return pages.flatMap((page, pageIndex) =>
    page.rows.map((row, rowIndex) => ({
      key: `${pageIndex}:${rowIndex}:${row.time}`,
      time: row.time,
      operations: row.operations,
      runs: row.runs,
      ambiguous: row.ambiguous,
      gap: row.gap,
      added: new Set(row.added),
      modified: new Set(row.modified),
      removed: new Set(row.removed),
    })),
  );
}
