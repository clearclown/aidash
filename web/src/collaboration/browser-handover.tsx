import { useEffect, useState } from "react";
import { humanAnswer } from "../generated/aidash";
import type { HumanRequest } from "../types";
import type { Submit } from "../forms";
import { ApiError, apiFetch } from "../transport";
import { Badge, useI18n } from "../ui";
import { Alert, Hint, Notice } from "../components/patterns";
import { Button } from "../components/ui/button";
import {
  NOTICE_FLAG,
  countdown,
  errorCode,
  handoverErrorKey,
  parseHandover,
  secondsLeft,
} from "./browser-handover-model";

function noticeSeen(): boolean {
  try {
    return localStorage.getItem(NOTICE_FLAG) === "1";
  } catch {
    return true;
  }
}

/**
 * The card for a Browser Handover (ADR 0164): the Agent asks the person to sign in
 * or solve a challenge in its browser. The screen opens in a new tab; 完了 lets the
 * Run continue. Only the Run's root person may answer, so anyone else gets a 403
 * that is shown here.
 */
export function BrowserHandover({
  request,
  submit,
}: {
  request: HumanRequest;
  submit: Submit;
}) {
  const { t } = useI18n();
  const prompt = parseHandover(request.prompt);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [finished, setFinished] = useState(request.response !== null);
  // Shown on the first open in this browser profile, and kept for this card.
  const [showNotice] = useState(() => !noticeSeen());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const left = secondsLeft(request.created_at, now);
  const expired = !finished && left === 0;
  const open = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const screen = await apiFetch<{ url: string; expires_at: string }>(
        `/api/human-requests/${encodeURIComponent(request.id)}/handover`,
        { method: "POST" },
      );
      try {
        localStorage.setItem(NOTICE_FLAG, "1");
      } catch {
        /* The note simply shows again. */
      }
      window.open(screen.url, "_blank", "noopener");
    } catch (reason) {
      const status = reason instanceof ApiError ? reason.status : undefined;
      const code =
        reason instanceof ApiError
          ? (errorCode(reason.detail) ?? reason.message)
          : undefined;
      setError(t(handoverErrorKey(status, code)));
    } finally {
      setBusy(false);
    }
  };
  const done = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (await submit(() => humanAnswer(request.id, { done: true })))
        setFinished(true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="grid min-w-0 justify-items-start gap-3">
      <Badge value={request.kind} />
      <p className="whitespace-pre-wrap text-[13px] leading-relaxed text-foreground [overflow-wrap:anywhere]">
        {prompt?.reason ?? t("handoverNoReason")}
      </p>
      {finished ? (
        <Notice role="status">{t("handoverDone")}</Notice>
      ) : expired ? (
        <Notice role="status" tone="warning">
          {t("handoverExpired")}
        </Notice>
      ) : (
        <>
          <Hint>
            {t("handoverRemaining").replace("{time}", countdown(left))}
          </Hint>
          {showNotice && <Notice tone="warning">{t("handoverSharing")}</Notice>}
          <div className="flex flex-wrap gap-2">
            <Button type="button" disabled={busy} onClick={() => void open()}>
              {t("handoverOpen")}
            </Button>
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={() => void done()}
            >
              {t("handoverFinish")}
            </Button>
          </div>
          <Hint>{t("handoverNotDone")}</Hint>
        </>
      )}
      {error && <Alert>{error}</Alert>}
    </div>
  );
}
