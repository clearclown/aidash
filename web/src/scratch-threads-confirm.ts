/** The lines a clear or delete confirmation adds for a named Scratch Space.
 *  Running Tasks come first, then the five newest readable Card titles, then
 *  the true number of the rest from the API (`ScratchThreads.total`), then a
 *  sentence that is always the same so it reveals nothing about Threads the
 *  person cannot see (#724). */

export const SHOWN_IN_CONFIRM = 5;

export type ConfirmCard = { number: number; title: string };

export function affectedLines(
  t: (key: string) => string,
  cards: ConfirmCard[],
  total: number,
  running: string[],
): string {
  const lines: string[] = [];
  if (running.length) lines.push(t("scratchRunningTasks"), ...running, "");
  if (cards.length) {
    lines.push(t("scratchThreadsUsing"));
    for (const card of cards.slice(0, SHOWN_IN_CONFIRM))
      lines.push(`T-${card.number} ${card.title}`);
    // The server counts every readable Card; the page cache only counts what
    // the person has paged through so far.
    const rest = Math.max(total - SHOWN_IN_CONFIRM, 0);
    if (rest > 0) lines.push(t("scratchThreadsMore").replace("{n}", `${rest}`));
    lines.push("");
  }
  lines.push(t("scratchThreadsHidden"));
  return "\n\n" + lines.join("\n");
}
