import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { apiFetch, dashboardContext } from "./transport";
import { Field, Panel, useI18n } from "./ui";
import { Alert, Hint, Notice } from "./components/patterns";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import {
  type SavedSignin,
  mySigninPath,
  mySigninsPath,
  personSigninsPath,
  signinsPath,
} from "./site-signins-model";

function failure(reason: unknown): string {
  return reason instanceof Error ? reason.message : String(reason);
}

/** The signed-in person's Saved Site Sign-ins: domains and save times, never values. */
export function SavedSignins({ tenant }: { tenant: string }) {
  const { t, locale } = useI18n();
  const cache = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const key = ["site-signins", dashboardContext(), tenant];
  const mine = useQuery({
    queryKey: key,
    queryFn: () => apiFetch<SavedSignin[]>(mySigninsPath(tenant)),
    retry: false,
  });
  const remove = async (domain: string) => {
    if (
      busy ||
      !window.confirm(t("signinsConfirmDelete").replace("{domain}", domain))
    )
      return;
    setBusy(true);
    setError("");
    try {
      await apiFetch(mySigninPath(tenant, domain), { method: "DELETE" });
      await cache.invalidateQueries({ queryKey: ["site-signins"] });
    } catch (reason) {
      setError(failure(reason));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Panel title={t("siteSignins")}>
      <Hint>{t("signinsHelp")}</Hint>
      {(error || mine.isError) && <Alert>{error || failure(mine.error)}</Alert>}
      {mine.data?.length === 0 && (
        <Notice role="status">{t("signinsEmpty")}</Notice>
      )}
      <ul className="divide-y divide-border">
        {mine.data?.map((item) => (
          <li
            key={item.domain}
            className="flex flex-wrap items-center justify-between gap-2 py-3"
          >
            <div className="grid min-w-0 gap-0.5">
              <span className="break-all font-mono text-sm">{item.domain}</span>
              <span className="text-xs text-muted-foreground">
                {t("signinsSavedAt").replace(
                  "{time}",
                  new Date(item.saved_at).toLocaleString(locale),
                )}
              </span>
            </div>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => void remove(item.domain)}
            >
              {t("signinsDelete")}
            </Button>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

/**
 * Tenant Administrator controls: delete one person's or everyone's Saved Site Sign-ins.
 * Administrators never see the values, only that they were deleted.
 */
export function SiteSigninAdministration({ tenant }: { tenant: string }) {
  const { t } = useI18n();
  const cache = useQueryClient();
  const [subject, setSubject] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const act = async (path: string, confirmation: string) => {
    if (busy || !window.confirm(confirmation)) return;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const result = await apiFetch<{ deleted?: number }>(path, {
        method: "DELETE",
      });
      setMessage(
        t("signinsDeleted").replace("{count}", String(result?.deleted ?? 0)),
      );
      await cache.invalidateQueries({ queryKey: ["site-signins"] });
    } catch (reason) {
      setError(failure(reason));
    } finally {
      setBusy(false);
    }
  };
  const person = subject.trim();
  return (
    <Panel title={t("siteSigninsAdmin")}>
      <Hint>{t("signinsAdminHelp")}</Hint>
      {message && <Notice role="status">{message}</Notice>}
      {error && <Alert>{error}</Alert>}
      <Field label={t("signinsMember")}>
        <Input
          value={subject}
          onChange={(event) => setSubject(event.target.value)}
        />
      </Field>
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant="outline"
          disabled={busy || !person}
          onClick={() =>
            void act(
              personSigninsPath(tenant, person),
              t("signinsConfirmPerson").replace("{subject}", person),
            )
          }
        >
          {t("signinsDeletePerson")}
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={busy}
          onClick={() => void act(signinsPath(tenant), t("signinsConfirmAll"))}
        >
          {t("signinsDeleteAll")}
        </Button>
      </div>
    </Panel>
  );
}
