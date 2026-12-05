import { useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { Button } from "../components/ui/button";
import { Hint } from "../components/patterns";
import { apiFetch } from "../transport";
import { JsonView, Panel, useI18n } from "../ui";

type Source = "client" | "live" | "replayed";

type Exchange = {
  exchange_id: string;
  captured_at: string;
  record_count: number;
};

type HistoryPage = {
  exchanges: Exchange[];
  next_before: string | null;
};

type RecordEntry = {
  source: Source;
  sequence: number;
  observed_at_unix_ms: number | null;
  session_id: string;
  method: string;
  payload: Record<string, unknown>;
};

type Finding = {
  kind: "decision" | "source" | "open_question";
  text: string;
  records: number[];
};

type ExchangeDetail = {
  records: RecordEntry[];
  findings?: { items: Finding[] };
};

const copy = {
  "en-US": {
    title: "External Agent history",
    failure: "Could not load External Agent history.",
    loading: "Loading records…",
    more: "Load earlier exchanges",
    count: (n: number) => (n === 1 ? "1 record" : `${n} records`),
    source: { client: "Aidash request", live: "Live", replayed: "Replayed" },
    findings: "Findings",
    finding: {
      decision: "Decision",
      source: "Source",
      open_question: "Open question",
    },
    record: (n: number) => `Record ${n}`,
  },
  "ja-JP": {
    title: "External Agent の履歴",
    failure: "External Agent の履歴を読み込めませんでした。",
    loading: "記録を読み込み中…",
    more: "以前の記録を読み込む",
    count: (n: number) => `${n} 件の記録`,
    source: { client: "Aidash からの依頼", live: "ライブ", replayed: "再取得" },
    findings: "履歴から抽出した項目",
    finding: { decision: "判断", source: "出典", open_question: "未解決事項" },
    record: (n: number) => `記録 ${n}`,
  },
} as const;

export function ExternalAgentHistory({
  run,
  node,
}: {
  run: string;
  node: string;
}) {
  const { locale } = useI18n();
  const labels = copy[locale];
  const path = `/api/executions/${encodeURIComponent(run)}/external-agent-history`;
  const history = useInfiniteQuery({
    queryKey: ["external-agent-history", node, run],
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) =>
      apiFetch<HistoryPage>(
        pageParam ? `${path}?before=${encodeURIComponent(pageParam)}` : path,
        { signal },
      ),
    getNextPageParam: (page) => page.next_before ?? undefined,
    retry: false,
  });
  if (history.isError) {
    return (
      <Panel title={labels.title}>
        <Hint>{labels.failure}</Hint>
      </Panel>
    );
  }
  const exchanges = history.data?.pages.flatMap((page) => page.exchanges) ?? [];
  if (exchanges.length === 0) return null;
  return (
    <Panel title={labels.title}>
      {exchanges.map((exchange) => (
        <ExchangeHistory
          key={exchange.exchange_id}
          exchange={exchange}
          path={path}
          node={node}
        />
      ))}
      {history.hasNextPage && (
        <Button
          type="button"
          variant="outline"
          disabled={history.isFetchingNextPage}
          onClick={() => void history.fetchNextPage()}
        >
          {labels.more}
        </Button>
      )}
    </Panel>
  );
}

function ExchangeHistory({
  exchange,
  path,
  node,
}: {
  exchange: Exchange;
  path: string;
  node: string;
}) {
  const { locale } = useI18n();
  const labels = copy[locale];
  const [open, setOpen] = useState(false);
  const url = `${path}/${encodeURIComponent(exchange.exchange_id)}`;
  const recordId = (sequence: number) =>
    `external-agent-${exchange.exchange_id}-${sequence}`;
  const report = useQuery({
    queryKey: ["external-agent-exchange", node, url],
    queryFn: ({ signal }) => apiFetch<ExchangeDetail>(url, { signal }),
    enabled: open,
    retry: false,
  });
  return (
    <details
      className="rounded-md border border-border"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="cursor-pointer px-3 py-2 text-sm">
        <time dateTime={exchange.captured_at}>
          {new Date(exchange.captured_at).toLocaleString(locale)}
        </time>
        <span className="ml-2 text-muted-foreground">
          {labels.count(exchange.record_count)}
        </span>
      </summary>
      {open && (
        <div className="grid min-w-0 gap-2 border-t border-border p-3">
          {!!report.data?.findings?.items.length && (
            <section>
              <h4 className="mb-2 text-sm font-medium">{labels.findings}</h4>
              <ul className="grid gap-2 text-sm">
                {report.data.findings.items.map((finding, index) => (
                  <li key={index}>
                    <span className="mr-2 font-medium">
                      {labels.finding[finding.kind]}
                    </span>
                    {finding.text}
                    <span className="ml-2 inline-flex gap-2">
                      {finding.records.map((sequence) => (
                        <a
                          className="text-xs underline"
                          href={`#${recordId(sequence)}`}
                          key={sequence}
                          onClick={() => {
                            document
                              .getElementById(recordId(sequence))
                              ?.setAttribute("open", "");
                          }}
                        >
                          {labels.record(sequence)}
                        </a>
                      ))}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {report.isError ? (
            <Hint>{labels.failure}</Hint>
          ) : report.isPending ? (
            <Hint>{labels.loading}</Hint>
          ) : (
            report.data?.records.map((record) => (
              <details
                id={recordId(record.sequence)}
                key={record.sequence}
                className="rounded border border-border"
              >
                <summary className="cursor-pointer px-2 py-1 text-xs">
                  <span className="font-mono">
                    {typeof record.payload.sessionUpdate === "string"
                      ? record.payload.sessionUpdate
                      : record.method}
                  </span>
                  <span className="ml-2 text-muted-foreground">
                    {labels.source[record.source]}
                  </span>
                  {record.observed_at_unix_ms !== null && (
                    <time className="ml-2 text-muted-foreground">
                      {new Date(record.observed_at_unix_ms).toLocaleTimeString(
                        locale,
                      )}
                    </time>
                  )}
                </summary>
                <div className="p-2">
                  <JsonView
                    value={{ ...record.payload, session_id: record.session_id }}
                  />
                </div>
              </details>
            ))
          )}
        </div>
      )}
    </details>
  );
}
