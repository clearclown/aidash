import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { authorizationCreateCatalogRequest } from "./generated/aidash";
import { Button } from "./components/ui/button";
import { NativeSelect } from "./components/ui/native-select";
import { Alert, Disclosure, Hint, Notice } from "./components/patterns";
import { Field, useI18n } from "./ui";
import { apiFetch } from "./transport";
import type { EntityRef, State } from "./types";

type Route = "chat_gpt_plan" | "open_router" | "deployment_hosted";
type Selection = {
  extraction_agent: EntityRef;
  consolidation_agent: EntityRef;
  route: { kind: Route };
};
type Awaiting =
  | { kind: "catalog_approval"; root: EntityRef }
  | {
      kind:
        | "inference_route"
        | "duty_budget"
        | "duty_paused"
        | "payer_authorization";
    };
type Enrollment = {
  node: string;
  revision: number;
  selection: Selection | null;
  duty_id: string | null;
  awaiting: Awaiting[];
};

const routes: Record<Route, string> = {
  chat_gpt_plan: "ChatGPT Plan Connection",
  open_router: "OpenRouter",
  deployment_hosted: "Deployment-hosted",
};
const luna = { id: "memory-learning-luna", version: "1.0.0" };
const terra = { id: "memory-learning-terra", version: "1.0.0" };
const deepseek = { id: "memory-learning-deepseek", version: "1.0.0" };
const refKey = (ref: EntityRef | null) =>
  ref ? `${ref.id}@${ref.version}` : "";
const fixedLabels: Record<string, string> = {
  [luna.id]: "GPT-6 Luna",
  [terra.id]: "GPT-6.1 Terra",
  [deepseek.id]: "DeepSeek V4.1 Flash 1017",
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function reference(value: unknown): EntityRef | null {
  return record(value) &&
    typeof value.id === "string" &&
    typeof value.version === "string"
    ? { id: value.id, version: value.version }
    : null;
}

function route(value: unknown): Route | null {
  switch (value) {
    case "chat_gpt_plan":
    case "open_router":
    case "deployment_hosted":
      return value;
    default:
      return null;
  }
}

function selectionOf(value: unknown): Selection | null {
  if (!record(value) || !record(value.route)) return null;
  const extract = reference(value.extraction_agent);
  const consolidate = reference(value.consolidation_agent);
  const kind = route(value.route.kind);
  return extract && consolidate && kind
    ? {
        extraction_agent: extract,
        consolidation_agent: consolidate,
        route: { kind },
      }
    : null;
}

function prerequisite(value: unknown): Awaiting {
  if (record(value)) {
    switch (value.kind) {
      case "catalog_approval": {
        const root = reference(value.root);
        if (root) return { kind: value.kind, root };
        break;
      }
      case "inference_route":
      case "duty_budget":
      case "duty_paused":
      case "payer_authorization":
        return { kind: value.kind };
    }
  }
  throw new Error("Invalid memory learning prerequisite");
}

function enrollment(value: unknown): Enrollment {
  if (
    !record(value) ||
    typeof value.node !== "string" ||
    typeof value.revision !== "number" ||
    !Number.isSafeInteger(value.revision) ||
    !(value.duty_id === null || typeof value.duty_id === "string") ||
    !Array.isArray(value.awaiting)
  ) {
    throw new Error("Invalid memory learning settings");
  }
  const selection = selectionOf(value.selection);
  if (value.selection !== null && selection === null) {
    throw new Error("Invalid memory learning model selection");
  }
  return {
    node: value.node,
    revision: value.revision,
    selection,
    duty_id: value.duty_id,
    awaiting: value.awaiting.map(prerequisite),
  };
}

function availableAgents(
  registry: State["registry"],
  kind: Route,
): EntityRef[] {
  return registry.flatMap((entry): EntityRef[] => {
    if (entry.kind !== "agent" || !record(entry.config)) return [];
    const ref = reference(entry.config.model);
    if (!ref) return [];
    const model = registry.find(
      (item) =>
        item.kind === "model" &&
        item.id === ref.id &&
        item.version === ref.version,
    );
    if (!record(model?.config)) return [];
    const config = model.config;
    const matches =
      kind === "chat_gpt_plan"
        ? config.plan_connection === "chatgpt"
        : kind === "deployment_hosted" &&
          !config.plan_connection &&
          !config.provider_credential;
    return matches ? [{ id: entry.id, version: entry.version }] : [];
  });
}

export function MemoryLearning({
  thread,
  tenant,
  registry,
}: {
  thread: string;
  tenant: string;
  registry: State["registry"];
}) {
  const { locale } = useI18n();
  const text = (en: string, ja: string) => (locale === "ja-JP" ? ja : en);
  const queryClient = useQueryClient();
  const queryKey = ["memory", thread, "learning"];
  const path = `/api/threads/${thread}/memory/learning`;
  const settings = useQuery({
    queryKey,
    queryFn: async () => enrollment(await apiFetch<unknown>(path)),
    retry: false,
  });
  const current = settings.data;
  const [routeDraft, setRoute] = useState<Route>();
  const [extractionDraft, setExtraction] = useState<string>();
  const [consolidationDraft, setConsolidation] = useState<string>();
  const payer =
    routeDraft ??
    current?.selection?.route.kind ??
    (availableAgents(registry, "chat_gpt_plan").length
      ? "chat_gpt_plan"
      : "open_router");
  const agents = availableAgents(registry, payer);
  const extractors = payer === "open_router" ? [luna, deepseek] : agents;
  const consolidators = payer === "open_router" ? [terra] : agents;
  const extraction =
    extractionDraft ??
    refKey(current?.selection?.extraction_agent ?? extractors[0] ?? null);
  const consolidation =
    consolidationDraft ??
    refKey(current?.selection?.consolidation_agent ?? consolidators[0] ?? null);
  const extract = extractors.find((entry) => refKey(entry) === extraction);
  const consolidate = consolidators.find(
    (entry) => refKey(entry) === consolidation,
  );

  const update = useMutation({
    mutationFn: async (selection: Selection | null) => {
      if (!current) throw new Error("Memory settings are unavailable");
      return enrollment(
        await apiFetch<unknown>(path, {
          method: "PUT",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            expected_revision: current.revision,
            selection,
          }),
        }),
      );
    },
    onSuccess: (next) => {
      queryClient.setQueryData(queryKey, next);
      setRoute(undefined);
      setExtraction(undefined);
      setConsolidation(undefined);
    },
    onError: () => settings.refetch(),
  });
  const request = useMutation({
    mutationFn: async (root: EntityRef) => {
      if (!current) throw new Error("Memory settings are unavailable");
      return authorizationCreateCatalogRequest(tenant, {
        node: current.node,
        root,
        reason: "Use this Agent and its Model for Built-in Memory learning.",
      });
    },
  });
  const busy = update.isPending || request.isPending;
  const error = update.error ?? request.error ?? settings.error;

  return (
    <Disclosure summary={text("Background learning", "バックグラウンド学習")}>
      {error && <Alert>{error.message}</Alert>}
      <Hint>
        {text(
          "Allow a Duty to learn from sources you can read on this Node and use the selected billing route.",
          "このNodeで閲覧できる出典をDutyが学習し、選択した経路で利用料を計上します。",
        )}
      </Hint>
      {current && (
        <>
          <div className="grid gap-3 sm:grid-cols-3">
            <Field label={text("Billing", "支払い経路")}>
              <NativeSelect
                value={payer}
                disabled={busy}
                onChange={(event) => {
                  const kind = route(event.target.value);
                  if (kind) {
                    setRoute(kind);
                    setExtraction(
                      refKey(
                        (kind === "open_router"
                          ? luna
                          : availableAgents(registry, kind)[0]) ?? null,
                      ),
                    );
                    setConsolidation(
                      refKey(
                        (kind === "open_router"
                          ? terra
                          : availableAgents(registry, kind)[0]) ?? null,
                      ),
                    );
                  }
                }}
              >
                {Object.entries(routes).map(([key, label]) => (
                  <option key={key} value={key}>
                    {label}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <Field label={text("Extraction Agent", "抽出Agent")}>
              <NativeSelect
                value={extraction}
                disabled={busy}
                onChange={(event) => setExtraction(event.target.value)}
              >
                {!extractors.length && (
                  <option value="">
                    {text("No eligible Agent", "選択可能なAgentがありません")}
                  </option>
                )}
                {extractors.map((entry) => (
                  <option key={refKey(entry)} value={refKey(entry)}>
                    {fixedLabels[entry.id] ?? refKey(entry)}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <Field label={text("Consolidation Agent", "統合Agent")}>
              <NativeSelect
                value={consolidation}
                disabled={busy}
                onChange={(event) => setConsolidation(event.target.value)}
              >
                {!consolidators.length && (
                  <option value="">
                    {text("No eligible Agent", "選択可能なAgentがありません")}
                  </option>
                )}
                {consolidators.map((entry) => (
                  <option key={refKey(entry)} value={refKey(entry)}>
                    {fixedLabels[entry.id] ?? refKey(entry)}
                  </option>
                ))}
              </NativeSelect>
            </Field>
          </div>
          {current.awaiting.map((item) => {
            switch (item.kind) {
              case "catalog_approval":
                return (
                  <Notice key={refKey(item.root)} tone="warning">
                    {text(
                      "Catalog Approval required",
                      "Catalog Approvalが必要です",
                    )}{" "}
                    · {refKey(item.root)}
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => request.mutate(item.root)}
                    >
                      {text("Request approval", "承認を依頼")}
                    </Button>
                  </Notice>
                );
              case "inference_route":
                return (
                  <Notice key={item.kind} tone="warning">
                    {text(
                      "Confirm the provider connection and an eligible model route.",
                      "プロバイダー接続と利用可能なモデル経路を確認してください。",
                    )}
                  </Notice>
                );
              case "duty_budget":
                return (
                  <Notice key={item.kind} tone="warning">
                    {text(
                      "Set an available Budget for this Duty.",
                      "このDutyに利用可能なBudgetを設定してください。",
                    )}
                  </Notice>
                );
              case "duty_paused":
                return (
                  <Notice key={item.kind} tone="warning">
                    {text(
                      "Resume this Duty before enabling learning.",
                      "学習を有効にするには、このDutyを再開してください。",
                    )}
                  </Notice>
                );
              case "payer_authorization":
                return (
                  <Notice key={item.kind} tone="warning">
                    {text(
                      "Confirm the payer before starting learning.",
                      "学習を開始する前に支払い先を承認してください。",
                    )}
                  </Notice>
                );
            }
          })}
          {request.isSuccess && (
            <Notice>
              {text("Approval requested.", "承認を依頼しました。")}
            </Notice>
          )}
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              disabled={busy || !extract || !consolidate}
              onClick={() => {
                if (extract && consolidate)
                  update.mutate({
                    extraction_agent: extract,
                    consolidation_agent: consolidate,
                    route: { kind: payer },
                  });
              }}
            >
              {current.selection
                ? text("Save and check", "保存して確認")
                : text("Enable learning", "学習を有効にする")}
            </Button>
            {current.selection && (
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={() => update.mutate(null)}
              >
                {text("Disable learning", "学習を無効にする")}
              </Button>
            )}
            {current.duty_id && (
              <Hint>
                {text("Duty", "Duty")} {current.duty_id}
              </Hint>
            )}
          </div>
        </>
      )}
    </Disclosure>
  );
}
