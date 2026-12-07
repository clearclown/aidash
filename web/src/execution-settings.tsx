import { DefaultConductorModel } from "./topology/default-model";
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import {
  tenantExecutionSettings,
  tenantExecutionSettingsUpdate,
  tenantGoalJudgeModel,
  tenantGoalJudgeModelUpdate,
} from "./generated/aidash";
import type { TenantExecutionSettings } from "./generated/models";
import { Alert, Hint, Loading } from "./components/patterns";
import { ApiError } from "./transport";
import { Field, Panel, useI18n } from "./ui";

/** The Tenant's Lease Recovery limit (#1009) and Preinstalled tools switch (#1359).
 *  Every member reads them; `canUpdate` comes from `tenant.update`. */
export function ExecutionSettings({
  tenant,
  canUpdate,
}: {
  tenant: string;
  canUpdate: boolean;
}) {
  const { locale, t } = useI18n();
  const number = new Intl.NumberFormat(locale);
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const key = ["execution-settings", tenant];
  const query = useQuery({
    queryKey: key,
    queryFn: () => tenantExecutionSettings(encodeURIComponent(tenant)),
    retry: false,
  });
  // An older server may answer without the Preinstalled tool lists (#1359);
  // default them so the rest of the panel still works.
  const current = !query.isError
    ? query.data && {
        ...query.data,
        disabled_preinstalled_tools:
          query.data.disabled_preinstalled_tools ?? [],
        preinstalled_tools: query.data.preinstalled_tools ?? [],
      }
    : undefined;
  return (
    <Panel title={t("executionSettings")}>
      <Hint>{t("leaseRecoveryLimitHelp")}</Hint>
      {query.isPending && <Loading />}
      {query.isError && (
        <Alert retry={() => void query.refetch()}>{query.error.message}</Alert>
      )}
      {error && <Alert>{error}</Alert>}
      {saved && !error && <Hint role="status">{t("saved")}</Hint>}
      {current && (
        <ExecutionSettingsForm
          key={`${current.revision}:${current.disabled_preinstalled_tools.join(",")}`}
          current={current}
          canUpdate={canUpdate}
          busy={busy}
          onSave={(limit, disabled) => {
            if (busy || !canUpdate) return;
            setBusy(true);
            setError("");
            setSaved(false);
            void tenantExecutionSettingsUpdate(encodeURIComponent(tenant), {
              lease_recovery_limit: limit,
              disabled_preinstalled_tools: disabled,
              expected_revision: current.revision,
            })
              .then(() => setSaved(true))
              .catch((reason) => {
                setError(
                  reason instanceof ApiError && reason.status === 409
                    ? t("instructionsConflict")
                    : reason instanceof Error
                      ? reason.message
                      : String(reason),
                );
              })
              .finally(() => {
                setBusy(false);
                void client.invalidateQueries({ queryKey: key });
              });
          }}
        />
      )}
      <DefaultConductorModel tenant={tenant} canUpdate={canUpdate} />
      {current && (
        <dl className="grid gap-1 text-sm sm:grid-cols-2">
          <div>
            <dt className="text-muted-foreground">
              {t("completionAttachmentFileLimit")}
            </dt>
            <dd>{number.format(current.completion_attachment_files)}</dd>
          </div>
          <div>
            <dt className="text-muted-foreground">
              {t("completionAttachmentByteLimit")}
            </dt>
            <dd>{number.format(current.completion_attachment_bytes)}</dd>
          </div>
        </dl>
      )}
      <GoalJudgeSettings tenant={tenant} canUpdate={canUpdate} />
    </Panel>
  );
}

function ExecutionSettingsForm({
  current,
  canUpdate,
  busy,
  onSave,
}: {
  current: TenantExecutionSettings;
  canUpdate: boolean;
  busy: boolean;
  onSave: (leaseRecoveryLimit: number, disabledTools: string[]) => void;
}) {
  const { t } = useI18n();
  const [disabled, setDisabled] = useState<string[]>(
    current.disabled_preinstalled_tools,
  );
  const toggleTool = (id: string, enabled: boolean) => {
    setDisabled((previous) => {
      const next = new Set(previous);
      if (enabled) next.delete(id);
      else next.add(id);
      return Array.from(next).sort();
    });
  };
  return (
    <form
      className="grid min-w-0 gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        const limit = Number(
          new FormData(event.currentTarget).get("lease_recovery_limit"),
        );
        onSave(limit, disabled);
      }}
    >
      <div className="grid min-w-0 gap-3 sm:grid-cols-[minmax(0,12rem)_auto] sm:items-end">
        <Field label={t("leaseRecoveryLimit")}>
          <Input
            type="number"
            name="lease_recovery_limit"
            required
            min={1}
            max={20}
            className="font-mono tabular"
            defaultValue={current.lease_recovery_limit}
            readOnly={!canUpdate}
            disabled={busy}
          />
        </Field>
        {canUpdate && (
          <div className="flex justify-end">
            <Button disabled={busy}>{t("save")}</Button>
          </div>
        )}
      </div>
      {current.preinstalled_tools.length > 0 && (
        <fieldset
          disabled={!canUpdate || busy}
          className="grid gap-2 border-t border-border pt-4"
        >
          <legend className="text-sm font-medium">
            {t("preinstalledTools")}
          </legend>
          <Hint>{t("preinstalledToolsHelp")}</Hint>
          <div className="grid gap-2">
            {current.preinstalled_tools.map((tool) => {
              const enabled = !disabled.includes(tool.id);
              return (
                <label key={tool.id} className="flex items-start gap-2 text-sm">
                  <input
                    type="checkbox"
                    checked={enabled}
                    onChange={(event) =>
                      toggleTool(tool.id, event.target.checked)
                    }
                  />
                  <span className="grid min-w-0 gap-0.5">
                    <span className="flex flex-wrap items-baseline gap-2">
                      <strong>{tool.name}</strong>
                      <code className="text-xs text-muted-foreground">
                        {tool.id}
                      </code>
                    </span>
                    {tool.description && (
                      <span className="text-xs text-muted-foreground">
                        {tool.description}
                      </span>
                    )}
                  </span>
                </label>
              );
            })}
          </div>
        </fieldset>
      )}
    </form>
  );
}

function GoalJudgeSettings({
  tenant,
  canUpdate,
}: {
  tenant: string;
  canUpdate: boolean;
}) {
  const { locale, t } = useI18n();
  const ja = locale === "ja-JP";
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const path = encodeURIComponent(tenant);
  const settings = useQuery({
    queryKey: ["goal-judge-model", tenant],
    queryFn: () => tenantGoalJudgeModel(path),
    retry: false,
  });
  const model = settings.data?.model;
  if (settings.isPending) return <Loading />;
  if (settings.isError)
    return (
      <Alert retry={() => void settings.refetch()}>
        {settings.error.message}
      </Alert>
    );
  return (
    <form
      key={model ? `${model.id}@${model.version}` : "default"}
      className="mt-4 grid gap-3 border-t border-border pt-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (!canUpdate || busy) return;
        const values = new FormData(event.currentTarget);
        const id = String(values.get("model") ?? "").trim();
        const version = String(values.get("version") ?? "").trim();
        if (Boolean(id) !== Boolean(version)) {
          setError(
            ja
              ? "モデル ID とバージョンを両方入力してください。"
              : "Enter both a model ID and a version.",
          );
          return;
        }
        setBusy(true);
        setError("");
        void tenantGoalJudgeModelUpdate(path, {
          model: id && version ? { id, version } : null,
        })
          .then(() => settings.refetch())
          .catch((reason: unknown) =>
            setError(reason instanceof Error ? reason.message : String(reason)),
          )
          .finally(() => setBusy(false));
      }}
    >
      <Hint>
        {ja
          ? "未設定の場合、タスクを実行する Agent と同じモデルで判定します。"
          : "Leaving both fields empty uses the working Agent’s model for Goal judgments."}
      </Hint>
      <div className="grid gap-3 sm:grid-cols-2">
        <Field label={ja ? "ゴール判定モデル ID" : "Goal judge model ID"}>
          <Input
            name="model"
            defaultValue={model?.id ?? ""}
            readOnly={!canUpdate}
            disabled={busy}
          />
        </Field>
        <Field label={ja ? "モデルのバージョン" : "Model version"}>
          <Input
            name="version"
            defaultValue={model?.version ?? ""}
            readOnly={!canUpdate}
            disabled={busy}
          />
        </Field>
      </div>
      {error && <Alert>{error}</Alert>}
      {canUpdate && (
        <Button className="justify-self-end" disabled={busy}>
          {t("save")}
        </Button>
      )}
    </form>
  );
}
