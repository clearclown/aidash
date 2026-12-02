/** How long a Browser Handover waits for the person, from the request's creation (ADR 0164). */
export const HANDOVER_SECONDS = 1800;

/** The `BROWSER_HANDOVER` request kind. */
export const BROWSER_HANDOVER = "BROWSER_HANDOVER";

/** The prompt payload; `screen_token` is the Pod's routing token and is never shown. */
export type HandoverPrompt = {
  reason: string;
  run_id: string;
  scratch_space_id: string;
};

/** The prompt of a handover request, or `null` when it is not the expected JSON. */
export function parseHandover(prompt: string): HandoverPrompt | null {
  try {
    const value: unknown = JSON.parse(prompt);
    if (!value || typeof value !== "object") return null;
    const { reason, run_id, scratch_space_id } = value as Record<
      string,
      unknown
    >;
    if (typeof reason !== "string") return null;
    return {
      reason,
      run_id: typeof run_id === "string" ? run_id : "",
      scratch_space_id:
        typeof scratch_space_id === "string" ? scratch_space_id : "",
    };
  } catch {
    return null;
  }
}

/** Text for a notice or list: the parsed reason of a handover, never its raw JSON. */
export function requestText(request: { kind: string; prompt: string }): string {
  if (request.kind !== BROWSER_HANDOVER) return request.prompt;
  return parseHandover(request.prompt)?.reason ?? "";
}

/** Whole seconds left before the handover expires, never below zero. */
export function secondsLeft(createdAt: string, now: number): number {
  const created = Date.parse(createdAt);
  if (!Number.isFinite(created)) return 0;
  return Math.max(
    0,
    Math.ceil((created + HANDOVER_SECONDS * 1000 - now) / 1000),
  );
}

/** `m:ss` countdown text. */
export function countdown(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

const ERROR_KEYS: Record<string, string> = {
  BROWSER_HANDOVER_ANSWERED: "handoverAnswered",
  BROWSER_HANDOVER_EXPIRED: "handoverExpired",
  BROWSER_UNAVAILABLE: "handoverBrowserUnavailable",
  RUNTIME_UNAVAILABLE: "handoverBrowserUnavailable",
  PREVIEW_UNAVAILABLE: "handoverPreviewUnavailable",
};

/** The locale key explaining why the screen did not open, from the API error. */
export function handoverErrorKey(
  status: number | undefined,
  code: string | undefined,
): string {
  if (code && ERROR_KEYS[code]) return ERROR_KEYS[code];
  if (status === 403) return "handoverNotYou";
  if (status === 404) return "handoverMissing";
  return "handoverOpenFailed";
}

/** The machine-readable code of an error envelope, wherever the server put it. */
export function errorCode(detail: unknown): string | undefined {
  if (!detail || typeof detail !== "object") return undefined;
  const { code, error } = detail as { code?: unknown; error?: unknown };
  if (typeof code === "string") return code;
  if (typeof error === "string") return error;
  if (error && typeof error === "object") {
    const nested = (error as { code?: unknown }).code;
    if (typeof nested === "string") return nested;
  }
  return undefined;
}

export const NOTICE_FLAG = "aidash-handover-notice-seen";
