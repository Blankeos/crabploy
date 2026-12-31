// The dashboard talks to the daemon's own /v1/ API, same origin, with the session cookie that
// POST /v1/session sets (HttpOnly: this code never sees the token). ADR 0035.

export type Role = "owner" | "admin" | "developer";
export type Health = "healthy" | "unhealthy" | "unknown";

export interface Me {
  /** The account: its email (ADR 0038). */
  user: string;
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
  /** "host": on the server's own network (ADR 0048). */
  network?: string;
  build?: string;
  needs?: string;
  hosts?: string[];
  latest?: string;
  latest_at?: string;
  deployed_by?: string;
  /** For a preview: the app whose server envs it runs with (changes go there). */
  env_from?: string;
  /** A preview on a generated address: the DNS record that gives it its own (ADR 0041). */
  dns_hint?: DnsHint;
  /** For a preview: "sign-in" (only people signed in here can open it) or "public" (ADR 0043). */
  access?: string;
}

/** Where an app's previews are served, read live from DNS (ADR 0041). */
export interface PreviewDns {
  state: "own" | "generated" | "none";
  domain?: string;
  /** pr-<n>.myapp.example.com */
  own?: string;
  /** pr-<n>-myapp-example.203-0-113-10.sslip.io */
  generated?: string;
  hint?: DnsHint;
  /** Who can open a preview, from server.toml now (ADR 0043). */
  access?: "sign-in" | "public";
}

export interface DnsHint {
  /** The address the preview would have: pr-3.myapp.example.com. */
  host: string;
  /** The record's name: *.myapp.example.com. */
  record: string;
  kind: string;
  value: string;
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

export type EnvTarget = "production" | "preview" | "all";
export type EnvScope = "runtime" | "build";

export interface EnvInfo {
  key: string;
  scope: EnvScope;
  target: EnvTarget;
  updated_by: string;
  updated_at: string;
  /** Only with `reveal` and a role that may read values (never for a Developer). */
  value?: string;
}

export interface EnvList {
  app: string;
  envs: EnvInfo[];
  /** `restart`, `rebuild` or empty: what production needs to pick up a change. */
  needs?: string;
  previews?: { name: string; preview: string; needs: string }[];
  /** Names the app's .env.schema marks as required that have no value for a target. */
  missing?: MissingEnv[];
}

export interface MissingEnv {
  key: string;
  target: "production" | "preview";
  /** For `preview`: the previews (`pr-4`) that run without it. */
  previews?: string[];
}

export interface EnvChanges {
  set?: { key: string; value: string; scope?: EnvScope; target?: EnvTarget }[];
  remove?: { key: string; target?: EnvTarget }[];
  /** Another name, target or scope for a row; its value stays on the server. First of the three. */
  rename?: { key: string; to: string; target: EnvTarget; to_target?: EnvTarget; scope?: EnvScope }[];
}

export interface UserInfo {
  /** The account: its email (ADR 0038). */
  user: string;
  role: Role;
  created_at: string;
  last_login?: string;
  google: boolean;
  github?: boolean;
  password: boolean;
}

/** Your own account and how you sign in to it (ADR 0040). */
export interface AccountInfo {
  user: string;
  role: Role;
  password: boolean;
  /** The providers this server signs in with. */
  providers: AccountProvider[];
  /** The email is proven to be theirs (a link we emailed, or Google or GitHub). ADR 0042. */
  email_verified?: boolean;
  /** Email is set up on this server. */
  email?: boolean;
  /** Owner or Admin: whether they get failure alerts by email. Absent for a Developer. */
  alerts?: boolean;
}

export interface AccountProvider {
  provider: "google" | "github" | string;
  label: string;
  /** Tied to this account (signed in with it at least once). */
  linked: boolean;
  /** Turned off for this account: it does not sign you in. */
  off: boolean;
}

export interface KeyInfo {
  id: string;
  label: string;
  role: Role;
  kind: string;
  owner: string;
  created_at: string;
  last_used?: string;
  expires_at?: string;
  revoked: boolean;
  rolled_from?: string;
}

export interface NewSecret {
  id: string;
  key: string;
  label: string;
  role: Role;
  expires_at?: string;
}

export interface SessionInfo {
  id: string;
  user: string;
  created_at: string;
  last_used?: string;
  expires_at?: string;
  label?: string;
  user_agent?: string;
  ip?: string;
  current: boolean;
  revoked: boolean;
}

export interface AuditEntry {
  id: number;
  at: string;
  actor: string;
  action: string;
  target?: string;
  result: "ok" | "denied" | "failed" | string;
  detail?: string;
  ip?: string;
}

export interface AuditQuery {
  before?: number;
  app?: string;
  actor?: string;
  kind?: "all" | "apps" | "access";
  limit?: number;
}

export interface SeriesNow {
  cpu: (number | null)[];
  mem: (number | null)[];
  cpu_now?: number | null;
}

/** `GET /v1/server/setup` (ADR 0042): the setup checklist, each row read live from its real source. */
export interface SetupItem {
  id: string;
  title: string;
  why: string;
  done: boolean;
  /** Counts as missing while not done; everything else is optional. */
  recommended?: boolean;
  /** A short tag under the title ("Recommended"); absent for an optional item. */
  tag?: string;
  status?: string;
  /** Something to paste elsewhere first: the callback URL Google and GitHub ask for. */
  value?: { label: string; text: string };
  /** What to run, and where: `server` (a shell on the server) or `computer` (the crabploy CLI). */
  command?: { where: "server" | "computer"; text: string };
  /** A page that does the next step, like GitHub's page to install the app. */
  link?: { label: string; url: string };
  docs: string;
}
export interface ServerSetup {
  items: SetupItem[];
}

export interface Metrics {
  step_secs: number;
  now: number;
  host: {
    cpus?: number | null;
    /** Tenths of a percent of the machine. */
    cpu: (number | null)[];
    /** Tenths of a percent of the machine's memory. */
    mem: (number | null)[];
    cpu_now?: number | null;
    mem_used?: number | null;
    mem_total?: number | null;
    disk_used?: number | null;
    disk_total?: number | null;
    daemon_rss?: number | null;
    /** What Docker holds besides the apps. */
    docker?: {
      /** Docker's own programs; null where the server cannot read it. */
      engine?: number | null;
      /** One small program per published port. */
      ports?: number | null;
      port_helpers?: number;
      /** Disk cache Docker filled: Linux takes it back, so it counts as free. */
      engine_cache?: number | null;
      builds?: number | null;
      /** Running containers Crabploy did not make. No name for a role that may not see it. */
      others: { name?: string; mem: number }[];
    };
    /** The part of the free memory Linux keeps files in until it is needed. */
    cache?: number | null;
    sample_micros: number;
  };
  /** Per app: CPU in tenths of a percent of the machine, memory in MiB. */
  apps: Record<string, { cpu: (number | null)[]; mem: (number | null)[]; cpu_now?: number | null; mem_now?: number | null }>;
}

/** Freeing disk space (ADR 0047). */
export interface CleanItem {
  id: string;
  name: string;
  detail?: string;
  bytes: number;
}
export interface CleanPlan {
  app_images: CleanItem[];
  build_cache: number;
  build_cache_old: number;
  other_images: CleanItem[];
  containers: CleanItem[];
}
export interface CleanRun {
  at: number;
  /** Absent for the daily run. */
  by?: string;
  images: number;
  containers: number;
  freed: number;
  build_cache: number;
  kept: number;
  error?: string;
}
export interface CleanStatus {
  auto: boolean;
  next_at?: number;
  running: boolean;
  progress?: CleanProgress;
  last?: CleanRun;
}
/** Where a run is: `at` counts within the step, `secs` is how long the step has taken. */
export interface CleanProgress {
  step: "checking" | "containers" | "images" | "build_cache" | string;
  at: number;
  containers: number;
  images: number;
  build_cache: boolean;
  secs: number;
}

export interface UpgradeStatus {
  id: string;
  state: "idle" | "requested" | "running" | "succeeded" | "up_to_date" | "rolled_back" | "failed" | string;
  from: string;
  to: string;
  by: string;
  steps: string[];
  message: string;
}

export interface ServerVersion {
  version: string;
  latest?: string | null;
  latest_url?: string | null;
  update_available: boolean;
  checked_at?: number | null;
  check_error?: string | null;
  github_token: boolean;
  upgrade_service: boolean;
  upgrade?: UpgradeStatus | null;
}

export interface BackupList {
  configured: boolean;
  config?: { endpoint: string; bucket: string; recipients: string[]; interval_hours: number } | null;
  objects: { key: string; kind: string; app?: string; size: number; at: number }[];
  last_ok?: number | null;
  last_error?: string | null;
  next_at?: number | null;
}

export interface Job {
  id: string;
  kind: string;
  running: boolean;
  progress: string[];
  ok?: boolean | null;
  error?: string | null;
}


const enc = encodeURIComponent;
const qs = (o: Record<string, string | number | boolean | undefined>) =>
  Object.entries(o)
    .filter(([, v]) => v !== undefined && v !== "" && v !== false)
    .map(([k, v]) => `${k}=${enc(String(v))}`)
    .join("&");

export const api = {
  me: () => call<Me & { kind: string }>("GET", "me"),
  health: () => call<{ ok: boolean; version: string }>("GET", "health"),
  signIn: (email: string, password: string) =>
    call<Me>("POST", "session", { email, password }),
  signOut: () => call<{ ok: boolean }>("DELETE", "session"),
  status: () => call<{ apps: AppStatus[] }>("GET", "status"),
  deploys: (app: string) =>
    call<{ deploys: DeployInfo[] }>("GET", `apps/${encodeURIComponent(app)}/deploys`),
  destroy: (app: string) => call<unknown>("DELETE", `apps/${encodeURIComponent(app)}`),
  /** Keep a preview until `secs` from now (never shortens it). */
  previewDns: (app: string) => call<PreviewDns>("GET", `apps/${encodeURIComponent(app)}/preview-dns`),
  extend: (app: string, secs: number) =>
    call<{ app: string; preview: string; expires_at: string; extended: boolean }>("POST", `apps/${encodeURIComponent(app)}/extend`, { secs }),
  authMethods: () => call<{ password: boolean; google: boolean; github?: boolean; email?: boolean }>("GET", "auth/methods"),
  // email (ADR 0042): open pages for the links people get, and your own verify link and alerts
  forgotPassword: (email: string) => call<{ ok: boolean }>("POST", "password/forgot", { email }),
  resetPassword: (token: string, password: string) => call<{ ok: boolean; user: string }>("POST", "password/reset", { token, password }),
  verifyEmail: (token: string) => call<{ ok: boolean; user: string }>("POST", "email/verify", { token }),
  sendVerify: () => call<{ ok: boolean }>("POST", "account/verify"),
  setAlerts: (on: boolean) => call<{ ok: boolean }>("PUT", "account/alerts", { on }),

  envs: (app: string, reveal = false) => call<EnvList>("GET", `apps/${enc(app)}/envs${reveal ? "?reveal=1" : ""}`),
  /** One value, for a role that may read it (each read is in the audit log). */
  envValue: (app: string, key: string, target: EnvTarget) =>
    call<{ value: string }>("GET", `apps/${enc(app)}/envs/${enc(key)}?target=${target}`),
  changeEnvs: (app: string, changes: EnvChanges) =>
    call<{ needs?: string; warnings?: string[] }>("PUT", `apps/${enc(app)}/envs`, changes),

  account: () => call<AccountInfo>("GET", "account"),
  /** Your own password: `current` is needed when the account has one. Keeps this session. */
  setPassword: (email: string, password: string, current?: string) =>
    call<{ ok: boolean; kept_session: boolean }>("PUT", `users/${enc(email)}/password`, current === undefined ? { password } : { password, current }),
  signinOn: (provider: string) => call<{ ok: boolean }>("POST", `account/signin/${enc(provider)}`),
  signinOff: (provider: string) => call<{ ok: boolean }>("DELETE", `account/signin/${enc(provider)}`),

  users: () => call<{ users: UserInfo[] }>("GET", "users"),
  addUser: (body: { email: string; password?: string; role: Role }) =>
    call<{ user: string; password: boolean; emailed?: boolean }>("POST", "users", body),
  setRole: (name: string, role: Role) => call<unknown>("PUT", `users/${enc(name)}/role`, { role }),
  removeUser: (name: string) => call<unknown>("DELETE", `users/${enc(name)}`),

  keys: () => call<{ keys: KeyInfo[] }>("GET", "keys"),
  addKey: (label: string, role: Role) => call<NewSecret>("POST", "keys", { label, role }),
  rollKey: (id: string) => call<NewSecret & { rolled_from: string }>("POST", `keys/${enc(id)}/roll`, {}),
  deleteKey: (id: string) => call<unknown>("DELETE", `keys/${enc(id)}`),

  /** Live sign-ins: your own, or everyone's for an Admin or the Owner. */
  sessions: () => call<{ sessions: SessionInfo[] }>("GET", "sessions"),
  endSession: (id: string) => call<unknown>("DELETE", `sessions/${enc(id)}`),

  audit: (q: AuditQuery) => call<{ entries: AuditEntry[] }>("GET", `audit?${qs({ ...q })}`),

  /** The last 24 hours, one point per `step` minutes. */
  /** `apps`: true for their arrays too, "now" for their current values only, false for none. */
  metrics: (step: number, apps: boolean | "now" = true) =>
    call<Metrics>("GET", `metrics?step=${step}${apps === true ? "" : apps === "now" ? "&apps=now" : "&apps=0"}`),
  serverSetup: () => call<ServerSetup>("GET", "server/setup"),
  serverVersion: (refresh = false) => call<ServerVersion>("GET", `server/version${refresh ? "?refresh=1" : ""}`),
  cleanPlan: () => call<{ plan: CleanPlan; status: CleanStatus }>("GET", "server/clean/plan"),
  cleanStatus: () => call<CleanStatus>("GET", "server/clean"),
  cleanDaily: (auto: boolean) => call<CleanStatus>("PUT", "server/clean", { auto }),
  clean: (body: { images: string[]; containers: string[]; build_cache: boolean }) => call<CleanStatus>("POST", "server/clean", body),
  upgrade: () => call<{ id: string; from: string; to: string }>("POST", "server/upgrade", {}),
  upgradeStatus: () => call<UpgradeStatus>("GET", "server/upgrade"),
  backups: () => call<BackupList>("GET", "backups"),
  backupNow: () => call<{ job: string }>("POST", "backups/run", { scope: "all" }),
  job: (id: string) => call<Job>("GET", `jobs/${enc(id)}`),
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
