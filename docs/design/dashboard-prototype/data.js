// Fake but realistic data for the prototype. Shapes follow the daemon API
// (GET /v1/status, /v1/apps/{app}/deploys, /v1/audit, /v1/users, /v1/keys, /v1/sessions).
window.DATA = {
  server: {
    host: "deploy.example.dev",
    version: "0.3.0",
    update: "0.3.1",
    box: { cpus: 2, ramGb: 4, diskGb: 80 },
    cpu: [12, 9, 14, 11, 18, 22, 17, 13, 10, 12, 30, 26, 15, 11, 9, 13, 16, 12, 10, 14, 11, 9, 12, 15],
    ram: [2.0, 2.0, 2.1, 2.1, 2.1, 2.2, 2.2, 2.1, 2.1, 2.1, 2.3, 2.4, 2.2, 2.1, 2.1, 2.1, 2.2, 2.1, 2.1, 2.1, 2.1, 2.1, 2.1, 2.1],
    ramUsed: 2.1, diskUsed: 41,
    daemonRamMb: 4.1,
    backups: { last: "today 03:00", size: "1.2 GB", dest: "R2 · crabploy-backups", encrypted: true, restoreTest: "3 days ago", restoreOk: true, next: "tomorrow 03:00" },
  },
  apps: [
    { name: "umami", state: "bad", label: "Down", url: "stats.example.dev", reason: "Crashed: out of memory (exit 137). Restarting, attempt 3.", since: "8 min ago", by: "carlo", deployed: "2d ago", commit: "b41e09c", msg: "bump umami to 2.15", services: ["web", "db"], ramMb: 0, cpu: [3,4,3,5,4,6,40,80,0,0,0,0] },
    { name: "chatwoot", state: "warn", label: "Deploy refused", url: "support.example.dev", reason: "The new version failed its health check (GET / returned 502). The previous version is still serving.", since: "12 min ago", by: "carlo", deployed: "5d ago", commit: "7c2d1aa", msg: "chatwoot 4.1", services: ["web", "worker", "db", "redis"], ramMb: 780, cpu: [8,9,8,10,9,8,9,11,10,9,8,9] },
    { name: "blog", state: "building", label: "Building", url: "example.dev", reason: "Building on the server · step 4 of 7", since: "just now", by: "github-actions", deployed: "now", commit: "e02c7f1", msg: "post: notes from Kyoto", services: ["web"], ramMb: 64, cpu: [2,2,3,2,2,3,2,2,40,62,55,48] },
    { name: "ledger", state: "ok", label: "Running", url: "ledger.app", since: "3h ago", by: "carlo", deployed: "3h ago", commit: "9f3c2a1", msg: "fix: checkout button on Safari", services: ["web", "db"], ramMb: 190, cpu: [5,6,5,7,6,5,6,8,7,6,5,6], previews: 2 },
    { name: "rybbit", state: "ok", label: "Running", url: "analytics.example.dev", since: "1d ago", by: "github-actions", deployed: "1d ago", commit: "3aa91d0", msg: "rybbit 1.8", services: ["web", "clickhouse", "db"], ramMb: 1130, cpu: [14,13,15,12,14,16,13,12,15,14,13,15] },
    { name: "noray", state: "ok", label: "Running", url: null, ports: ["8890/tcp", "8809/udp", "49152-49351/udp"], since: "4d ago", by: "carlo", deployed: "4d ago", commit: "c18b7e2", msg: "relay: 200 ports", services: ["relay"], ramMb: 22, cpu: [2,2,3,2,2,2,3,2,2,2,3,2], game: true },
    { name: "vaultwarden", state: "ok", label: "Running", url: "vault.example.dev", since: "12d ago", by: "carlo", deployed: "12d ago", commit: "1.32.5", msg: "vaultwarden 1.32.5", services: ["web"], ramMb: 38, cpu: [1,1,1,1,1,1,1,1,1,1,1,1], protected: true },
    { name: "excalidraw", state: "off", label: "Stopped", url: "draw.example.dev", since: "3w ago", by: "carlo", deployed: "1mo ago", commit: "latest", msg: "template: excalidraw", services: ["web"], ramMb: 0, cpu: [0,0,0,0,0,0,0,0,0,0,0,0] },
  ],
  previews: {
    ledger: [
      { label: "pr-45", url: "pr-45.ledger.example.dev", commit: "a7d0e43", msg: "feat: gift cards", by: "github-actions", age: "2h ago", expires: "in 7 days", restart: true },
      { label: "pr-42", url: "pr-42.ledger.example.dev", commit: "51bc9e8", msg: "redesign cart drawer", by: "github-actions", age: "5d ago", expires: "in 2 days" },
    ],
    blog: [{ label: "pr-7", url: "pr-7.blog.example.dev", commit: "d93a110", msg: "draft: tokyo transit", by: "github-actions", age: "6d ago", expires: "in 23 hours" }],
  },
  deploys: {
    ledger: [
      { id: "d_01JF8Q2", commit: "9f3c2a1", msg: "fix: checkout button on Safari", by: "carlo", via: "CLI", when: "3h ago", took: "41s", status: "live" },
      { id: "d_01JF5ZK", commit: "8e21b77", msg: "feat: order export to CSV", by: "github-actions", via: "CI", when: "yesterday", took: "38s", status: "previous" },
      { id: "d_01JF4MB", commit: "d0f6c35", msg: "chore: bump next to 15.3", by: "github-actions", via: "CI", when: "2 days ago", took: "1m 12s", status: "failed", error: "Health check failed: GET /api/health returned 500. Never received traffic." },
      { id: "d_01JF2AX", commit: "77a1c02", msg: "fix: tax rounding", by: "carlo", via: "CLI", when: "3 days ago", took: "36s", status: "previous" },
      { id: "d_01JEZ9P", commit: "4c9e1f8", msg: "feat: saved carts", by: "jun", via: "CLI", when: "5 days ago", took: "44s", status: "previous" },
    ],
  },
  env: {
    ledger: [
      { key: "DATABASE_URL", target: "production", scope: "runtime", value: "postgres://ledger:••••@db:5432/ledger", updated: "carlo · 3w ago" },
      { key: "DATABASE_URL", target: "preview", scope: "runtime", value: "postgres://ledger_preview:••••@db:5432/ledger_preview", updated: "carlo · 3w ago" },
      { key: "STRIPE_SECRET_KEY", target: "production", scope: "runtime", value: "sk_live_51Hx••••••••••••3kQ", updated: "carlo · 2mo ago" },
      { key: "STRIPE_SECRET_KEY", target: "preview", scope: "runtime", value: "sk_test_51Hx••••••••••••8aB", updated: "carlo · 2mo ago", restart: true },
      { key: "NEXT_PUBLIC_API_URL", target: "production", scope: "build", value: "https://ledger.app/api", updated: "jun · 1w ago" },
      { key: "NEXT_PUBLIC_API_URL", target: "preview", scope: "build", value: "https://{label}.ledger.example.dev/api", updated: "jun · 1w ago" },
      { key: "RESEND_API_KEY", target: "all", scope: "runtime", value: "re_7Ty••••••••••••Zq", updated: "carlo · 4d ago" },
      { key: "NODE_ENV", target: "all", scope: "runtime", value: "production", updated: "carlo · 2mo ago", plain: true },
    ],
  },
  activity: [
    { who: "carlo", what: "deployed", target: "chatwoot", detail: "refused: health check failed", when: "12 min ago", tone: "warn", icon: "rocket" },
    { who: "crabployd", what: "restarted", target: "umami", detail: "out of memory, attempt 3", when: "8 min ago", tone: "bad", icon: "refresh-cw" },
    { who: "github-actions", what: "started a build of", target: "blog", detail: "e02c7f1 · post: notes from Kyoto", when: "just now", tone: "info", icon: "box" },
    { who: "github-actions", what: "deployed preview", target: "ledger pr-45", detail: "a7d0e43 · feat: gift cards", when: "2h ago", tone: "ok", icon: "git-branch" },
    { who: "carlo", what: "deployed", target: "ledger", detail: "9f3c2a1 · fix: checkout button on Safari", when: "3h ago", tone: "ok", icon: "rocket" },
    { who: "carlo", what: "changed env", target: "ledger", detail: "STRIPE_SECRET_KEY (preview)", when: "4h ago", tone: "info", icon: "key-round" },
    { who: "maya", what: "rolled back", target: "rybbit", detail: "to 3aa91d0", when: "yesterday", tone: "info", icon: "rotate-ccw" },
    { who: "crabployd", what: "backed up", target: "the server", detail: "1.2 GB to R2, encrypted", when: "today 03:00", tone: "ok", icon: "cloud-upload" },
    { who: "carlo", what: "invited", target: "jun", detail: "as Developer", when: "1w ago", tone: "info", icon: "user-plus" },
    { who: "unknown", what: "failed to sign in as", target: "admin", detail: "5 attempts from 185.220.101.4, rate limited", when: "2d ago", tone: "bad", icon: "shield" },
  ],
  users: [
    { name: "carlo", role: "Owner", email: "carlo@…", lastSeen: "now", me: true },
    { name: "maya", role: "Admin", email: "maya@…", lastSeen: "yesterday" },
    { name: "jun", role: "Developer", email: "jun@…", lastSeen: "3h ago" },
  ],
  keys: [
    { label: "github-actions", role: "Developer", owner: "carlo", lastUsed: "just now", expires: "in 80 days" },
    { label: "agent-crabcode", role: "Developer", owner: "carlo", lastUsed: "2d ago", expires: "in 12 days" },
  ],
  sessions: [
    { id: "s1", who: "carlo", device: "iPhone · Safari", where: "Kyoto, JP", when: "now", current: true },
    { id: "s2", who: "carlo", device: "MacBook · crabploy CLI", where: "Manila, PH", when: "2w ago" },
    { id: "s3", who: "maya", device: "Firefox · Linux", where: "Cebu, PH", when: "yesterday" },
    { id: "s4", who: "jun", device: "crabploy CLI", where: "Singapore", when: "3h ago" },
  ],
};
