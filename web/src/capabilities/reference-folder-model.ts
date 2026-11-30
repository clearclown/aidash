/** One document found in a chosen folder. */
export type FolderFile<F = unknown> = {
  /** Path inside the folder, without the folder's own name. */
  path: string;
  size: number;
  file: F;
};


const isHidden = (path: string) =>
  path.split("/").some((segment) => segment.startsWith("."));

/**
 * The documents a folder offers: hidden files and folders such as `.git`, and
 * empty files such as `.gitkeep`, never become Reference files.
 */
export function folderFiles<F>(
  files: readonly { relativePath: string; size: number; file: F }[],
): FolderFile<F>[] {
  return files
    .map(({ relativePath, size, file }) => ({
      path: relativePath.split("/").slice(1).join("/"),
      size,
      file,
    }))
    .filter(({ path, size }) => path && size > 0 && !isHidden(path))
    .sort((a, b) => a.path.localeCompare(b.path));
}

/** Tells a person which pages of a PDF an Agent cannot read. */
export function pagesWithoutTextNotice(
  pages: readonly number[] | undefined,
  pageCount: number | null | undefined,
  japanese: boolean,
): string | undefined {
  if (!pages?.length) return undefined;
  if (pages.length === pageCount)
    return japanese
      ? `全 ${pageCount} ページに文字がありません。スキャンした PDF の可能性があり、Agent は中身を読めません。`
      : `None of the ${pageCount} pages has text. This may be a scanned PDF, and an Agent cannot read it.`;
  const list = pages.join(", ");
  return japanese
    ? `${pageCount ?? "?"} ページ中 ${list} ページは文字が読めません。`
    : `Pages ${list} of ${pageCount ?? "?"} have no text an Agent can read.`;
}

/** Tells a person which pages took too long to extract and were skipped. */
export function skippedPagesNotice(
  pages: readonly number[] | undefined,
  japanese: boolean,
): string | undefined {
  if (!pages?.length) return undefined;
  const list = pages.join(", ");
  return japanese
    ? `${list} ページは抽出に時間がかかりすぎたため読み飛ばしました。page_image で画像として読めます。`
    : `Pages ${list} took too long to extract and were skipped; an Agent can still see them with page_image.`;
}

/**
 * Adds entries to a Source's list. A Source binds a Reference once and a path
 * once, so a later entry replaces any earlier one with the same id or path.
 */
export function mergeReferences<
  T extends { reference_id: string; path: string },
>(current: readonly T[], added: readonly T[]): T[] {
  const merged: T[] = [];
  for (const entry of [...current, ...added]) {
    const clash = merged.findIndex(
      (other) =>
        other.reference_id === entry.reference_id || other.path === entry.path,
    );
    if (clash >= 0) merged.splice(clash, 1);
    merged.push(entry);
  }
  return merged;
}
