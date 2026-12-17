// The dashboard talks to the daemon's own /v1/ API, same origin, with the session cookie that
// POST /v1/session sets (HttpOnly: this code never sees the token). ADR 0035.

export type Role = "owner" | "admin" | "developer";
export type Health = "healthy" | "unhealthy" | "unknown";

export interface Me {
  username: string;
  role: Role;
}

export interface AppStatus {
  name: string;
  kind: string;
  protected: boolean;
  domain: string;
  deploy_id: string;
  image: string;
  health: Health;
  group?: string;
  service?: string;
  since: string;
  preview?: string;
  expires_at?: string;
  ports?: string[];
  build?: string;
  needs?: string;
  hosts?: string[];
  latest?: string;
  latest_at?: string;
  deployed_by?: string;
}

export interface DeployInfo {
  deploy_id: string;
  image: string;
  status: "live" | "superseded" | "failed" | "interrupted" | "deploying" | string;
  created_at: string;
  created_by?: string;
  live_since?: string;
  error?: string;
  last_logs?: string[];
}

export interface ApiError {
  code: string;
  message: string;
  hint?: string;
  last_logs?: string[];
}

export class HttpError extends Error {
  status: number;
  body: ApiError;
  constructor(status: number, body: ApiError) {
    super(body.message);
    this.status = status;
    this.body = body;
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`/v1/${path}`, {
    method,
    credentials: "same-origin",
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  const json = text ? JSON.parse(text) : {};
  if (!res.ok) {
    throw new HttpError(res.status, json.error ?? { code: "unknown", message: res.statusText });
  }
  return json as T;
}

export const api = {
  me: () => call<Me & { kind: string }>("GET", "me"),
  health: () => call<{ ok: boolean; version: string }>("GET", "health"),
  signIn: (username: string, password: string) =>
    call<Me>("POST", "session", { username, password }),
  signOut: () => call<{ ok: boolean }>("DELETE", "session"),
  status: () => call<{ apps: AppStatus[] }>("GET", "status"),
  deploys: (app: string) =>
    call<{ deploys: DeployInfo[] }>("GET", `apps/${encodeURIComponent(app)}/deploys`),
  destroy: (app: string) => call<unknown>("DELETE", `apps/${encodeURIComponent(app)}`),
};

/** One line of a streamed action (deploy, rollback, restart, redeploy). */
export interface StreamLine {
  event?: string;
  status?: string;
  message?: string;
  ok?: boolean;
  deploy_id?: string;
  error?: ApiError;
}

/** Run a streamed action and hand every line to `onLine`; resolves with the final line. */
export async function runAction(
  path: string,
  body: unknown,
  onLine: (l: StreamLine) => void,
): Promise<StreamLine> {
  const res = await fetch(`/v1/${path}`, {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body ?? {}),
  });
  if (!res.ok || !res.body) {
    const json = await res.json().catch(() => ({}));
    throw new HttpError(res.status, json.error ?? { code: "unknown", message: res.statusText });
  }
  let last: StreamLine = {};
  for await (const line of ndjson<StreamLine>(res.body)) {
    onLine(line);
    last = line;
  }
  return last;
}

/** Read newline-delimited JSON from a streamed body. */
export async function* ndjson<T>(body: ReadableStream<Uint8Array>): AsyncGenerator<T> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buf = "";
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      buf += decoder.decode(value, { stream: true });
      let nl: number;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const raw = buf.slice(0, nl).trim();
        buf = buf.slice(nl + 1);
        if (raw) yield JSON.parse(raw) as T;
      }
    }
    if (buf.trim()) yield JSON.parse(buf) as T;
  } finally {
    reader.releaseLock();
  }
}

export interface LogLine {
  ts: string;
  stream: "stdout" | "stderr";
  line: string;
}

/** Follow an app's logs: backfill `lines`, then live lines until `signal` aborts. */
export async function followLogs(
  app: string,
  lines: number,
  signal: AbortSignal,
  onLine: (l: LogLine) => void,
): Promise<void> {
  const res = await fetch(
    `/v1/apps/${encodeURIComponent(app)}/logs?format=ndjson&follow=1&lines=${lines}`,
    { credentials: "same-origin", signal },
  );
  if (!res.ok || !res.body) {
    const json = await res.json().catch(() => ({}));
    throw new HttpError(res.status, json.error ?? { code: "unknown", message: res.statusText });
  }
  for await (const l of ndjson<LogLine>(res.body)) onLine(l);
}
