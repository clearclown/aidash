// Resumable uploads (tus 1.0, ADR 0168). Every file a person sends, whatever
// its size, goes to `POST /api/uploads` in parts; a consumer endpoint then
// takes the finished upload by its id.
import { sha256 } from "@noble/hashes/sha2.js";
import {
  Upload,
  type HttpRequest,
  type HttpResponse,
  type HttpStack,
} from "tus-js-client";
import { ApiError, dashboardContext, sessionFetch } from "./transport";

/**
 * One PATCH body. The server accepts up to 16 MiB, which protects its memory;
 * a smaller part keeps progress moving and a retry short.
 */
export const PART_BYTES = 8 * 1024 * 1024;
/** How much of a file is hashed at once, so hashing never holds it whole. */
const HASH_BYTES = 4 * 1024 * 1024;

/** The SHA-256 the server checks the assembled upload against. */
export async function hashUpload(file: Blob): Promise<string> {
  const state = sha256.create();
  for (let offset = 0; offset < file.size; offset += HASH_BYTES) {
    const chunk = await file.slice(offset, offset + HASH_BYTES).arrayBuffer();
    state.update(new Uint8Array(chunk));
  }
  return Array.from(state.digest(), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

/** The upload id is the last segment of the upload's URL. */
export function uploadId(url: string | null): string {
  const id = url ? new URL(url, window.location.origin).pathname : "";
  const match = /^\/api\/uploads\/([0-9a-f-]{36})$/i.exec(id);
  if (!match) throw new Error("Upload did not return its location");
  return match[1];
}

class SessionResponse implements HttpResponse {
  constructor(
    private readonly response: Response,
    private readonly body: string,
  ) {}
  getStatus() {
    return this.response.status;
  }
  getHeader(header: string) {
    return this.response.headers.get(header) ?? undefined;
  }
  getBody() {
    return this.body;
  }
  getUnderlyingObject() {
    return this.response;
  }
}

/**
 * Sends tus requests through the dashboard's own transport, so they carry the
 * session or desktop credential, the CSRF token and the chosen Tenant like
 * every other API request.
 */
class SessionRequest implements HttpRequest {
  private readonly headers: Record<string, string> = {};
  private readonly controller = new AbortController();
  constructor(
    private readonly method: string,
    private readonly url: string,
  ) {}
  getMethod() {
    return this.method;
  }
  getURL() {
    return this.url;
  }
  setHeader(header: string, value: string) {
    this.headers[header] = value;
  }
  getHeader(header: string) {
    return this.headers[header];
  }
  // fetch reports no upload progress; parts complete one by one instead.
  setProgressHandler() {}
  async send(body: Blob | null = null): Promise<HttpResponse> {
    const url = new URL(this.url, window.location.origin);
    const response = await sessionFetch(`${url.pathname}${url.search}`, {
      method: this.method,
      headers: this.headers,
      body,
      signal: this.controller.signal,
    });
    const text =
      this.method === "HEAD" ? "" : await response.text().catch(() => "");
    return new SessionResponse(response, text);
  }
  async abort() {
    this.controller.abort();
  }
  getUnderlyingObject() {
    return this.controller;
  }
}

class SessionStack implements HttpStack {
  createRequest(method: string, url: string) {
    return new SessionRequest(method, url);
  }
  getName() {
    return "aidash-session";
  }
}

export type UploadProgress = (sent: number, total: number) => void;

/**
 * Uploads `file` and resolves with its upload id once every byte arrived and
 * the server checked its SHA-256. An interrupted upload of the same file in
 * this browser resumes where it stopped.
 */
export async function uploadFile(
  file: File,
  onProgress?: UploadProgress,
): Promise<string> {
  const digest = await hashUpload(file);
  return new Promise<string>((resolve, reject) => {
    const upload = new Upload(file, {
      endpoint: new URL("/api/uploads", window.location.origin).toString(),
      chunkSize: PART_BYTES,
      retryDelays: [0, 1000, 3000, 5000, 10000],
      metadata: { filename: file.name, filetype: file.type, sha256: digest },
      // One person's resumable upload of this exact file in this Tenant.
      fingerprint: async () =>
        `aidash-upload:${dashboardContext() ?? ""}:${digest}:${file.size}:${file.name}`,
      storeFingerprintForResuming: true,
      removeFingerprintOnSuccess: true,
      httpStack: new SessionStack(),
      // A refused rate (429) clears with time, so it is retried like a
      // dropped connection; other client errors are not.
      onShouldRetry: (error) => {
        const status = error.originalResponse?.getStatus() ?? 0;
        return (
          status === 429 ||
          status === 409 ||
          status === 423 ||
          !(status >= 400 && status < 500)
        );
      },
      onProgress: onProgress ?? null,
      onError: reject,
      onSuccess: () => {
        try {
          resolve(uploadId(upload.url));
        } catch (error) {
          reject(error);
        }
      },
    });
    upload.findPreviousUploads().then((previous) => {
      if (previous.length) upload.resumeFromPreviousUpload(previous[0]);
      upload.start();
    }, reject);
  });
}

/**
 * Sends `request` again while the server refuses the request rate (429),
 * waiting as long as it asks. Adding a folder sends three requests per file.
 */
export async function whenRateAllows<T>(
  request: () => Promise<T>,
  attempts = 30,
): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await request();
    } catch (error) {
      if (
        !(error instanceof ApiError) ||
        error.status !== 429 ||
        attempt >= attempts
      )
        throw error;
      await new Promise((resolve) =>
        setTimeout(resolve, (error.retryAfter ?? 1) * 1000),
      );
    }
  }
}
