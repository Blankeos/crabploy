// The dashboard in real browsers against a real daemon: run through scripts/dashboard-e2e.sh,
// which starts the daemon in the Linux test container and deploys, for each browser, `shop-<b>`
// (v1, v2, then a v3 that never goes live) and `scratch-<b>`, so neither browser sees what the
// other changed. Chromium on a desktop and WebKit as an iPhone with touch.
// No fixed sleeps: every wait is on something the page shows.
import { chromium, devices, webkit } from "playwright";
import AxeBuilder from "@axe-core/playwright";
import { mkdirSync } from "node:fs";
import { request } from "node:http";
import { execFileSync } from "node:child_process";
import { focusRingProblems } from "./rings.mjs";
import { spacingProblems } from "./spacing.mjs";

const BASE = process.env.CRABPLOY_E2E_BASE;
const PROXY = process.env.CRABPLOY_E2E_PROXY;
const PASSWORD = process.env.CRABPLOY_E2E_PASSWORD;
// Screenshots only when asked for (CRABPLOY_E2E_SHOTS=<folder>): nothing compares them, and
// taking them is a good part of a run's time.
const SHOTS = process.env.CRABPLOY_E2E_SHOTS || "";
// The daemon's container (empty when it runs on this machine), to change its server.env the way
// `crabployd auth set` would.
const CONTAINER = process.env.CRABPLOY_E2E_CONTAINER;
const serverEnv = (text) => {
  const run = ["sh", "-c", text === null ? "rm -f /tmp/dash-e2e/server.env" : `printf '${text}' > /tmp/dash-e2e/server.env`];
  const [cmd, ...args] = CONTAINER ? ["docker", "exec", CONTAINER, ...run] : run;
  execFileSync(cmd, args);
};
if (!BASE || !PROXY || !PASSWORD) throw new Error("run me through scripts/dashboard-e2e.sh");
if (SHOTS) mkdirSync(SHOTS, { recursive: true });

// `scripts/dashboard-e2e.sh --only <regex>` runs just the checks whose name matches, plus the few
// marked `always` that later checks stand on (signing in as the Developer, then as the Owner).
// The full run is the gate; --only is for a quick loop while working on one screen.
const ONLY = process.env.CRABPLOY_E2E_ONLY ? new RegExp(process.env.CRABPLOY_E2E_ONLY, "i") : null;
const BROWSER = process.env.CRABPLOY_E2E_BROWSER || "";
let failures = 0;
let skipped = 0;
async function check(name, fn, { always = false } = {}) {
  if (ONLY && !always && !ONLY.test(name)) {
    skipped++;
    return;
  }
  try {
    await fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failures++;
    console.log(`FAIL ${name}\n     ${String(e.message || e).split("\n").slice(0, 6).join("\n     ")}`);
  }
}
// A request to an app through the proxy, by its host name (fetch cannot set Host).
const hit = (host, path) =>
  new Promise((resolve, reject) => {
    const u = new URL(PROXY);
    const req = request({ hostname: u.hostname, port: u.port, path, headers: { host } }, (res) => {
      res.resume();
      res.on("end", () => resolve(res.statusCode));
    });
    req.on("error", reject);
    req.end();
  });
// The API as a script (the CLI's way, with a bearer token): to set things up and to check what
// the dashboard did from the outside.
async function apiAs(token, method, path, body) {
  const r = await fetch(`${BASE}/v1/${path}`, {
    method,
    headers: { "content-type": "application/json", "user-agent": "crabploy/e2e", ...(token ? { authorization: `Bearer ${token}` } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await r.text();
  let json = {};
  try {
    json = JSON.parse(text);
  } catch {}
  return { status: r.status, json, text };
}
const login = async (email, label, password = PASSWORD) =>
  (await apiAs(null, "POST", "login", { email, password, ...(label ? { label } : {}) })).json.token;
// The accounts dashboard-e2e.sh makes: people sign in with their email (ADR 0038).
const OWNER = "carlo@example.com";
const DEV = "dev@example.com";

// Screens are measured at rest: a sheet that is still sliding open moves between two readings, which
// came out as gaps and focus rings a few pixels off. (The warning dot pulses for ever: not waited for.)
const atRest = (page) =>
  page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((a) => a.effect?.getComputedTiming().iterations !== Infinity)
        .map((a) => a.finished.catch(() => {})),
    ),
  );

// Every screen is scanned with axe: no serious or critical WCAG 2.1 A/AA violation. The same
// scan checks the layout (below), so every screen and sheet that is scanned is measured too.
// The pages are the same DOM in both browsers (the layout differs only by CSS width), so the axe
// scan runs once, in Chromium; the layout checks below run in both.
async function axe(page, screen) {
  await atRest(page);
  if (page.context().browser()?.browserType().name() !== "webkit") {
    const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
    const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
    expect(
      bad.length === 0,
      `${screen}: ${bad.map((v) => `${v.id} (${v.impact}): ${v.nodes.slice(0, 3).map((n) => n.target.join(" ")).join(", ")}`).join("; ")}`,
    );
  }
  await layout(page, screen);
}

// The layout on a phone: every visible text field, select and textarea is at least 16px (iOS
// Safari zooms the page into a smaller one when it gets focus), nothing makes the screen wider
// than the phone (a value or a button row running off the edge), focus rings are never cut off,
// and stacked blocks are never closer than the spacing scale allows (e2e/spacing.mjs).
async function layout(page, screen) {
  await atRest(page);
  const r = await page.evaluate(() => {
    const small = [...document.querySelectorAll("input, select, textarea")]
      .filter((el) => el.getClientRects().length > 0 && !["checkbox", "radio", "hidden"].includes(el.type))
      .map((el) => ({ control: el.id || el.getAttribute("aria-label") || el.placeholder || el.tagName, px: parseFloat(getComputedStyle(el).fontSize) }))
      .filter((c) => c.px < 16);
    // Something sticking out past the screen's edge, even where a container clips it (the page
    // itself may not scroll sideways while a value or a button is cut off). Things inside a
    // sideways scroller (the filter pills) and visually hidden text are fine.
    const w = document.documentElement.clientWidth;
    const scrolls = (el) => {
      for (let a = el.parentElement; a; a = a.parentElement) {
        const ox = getComputedStyle(a).overflowX;
        if (ox === "auto" || ox === "scroll") return true;
      }
      return false;
    };
    const out = [...document.querySelectorAll("body *")]
      .filter((el) => {
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0 || (r.right <= w + 0.5 && r.left >= -0.5)) return false;
        const cs = getComputedStyle(el);
        if (cs.position === "fixed" || cs.clip === "rect(0px, 0px, 0px, 0px)" || cs.clipPath === "inset(50%)") return false;
        return !scrolls(el);
      })
      // report the outermost offenders only
      .filter((el, _, all) => !all.some((o) => o !== el && o.contains(el)))
      .map((el) => `${el.tagName.toLowerCase()}.${[...el.classList].join(".")} "${(el.textContent || "").trim().slice(0, 40)}" ${Math.round(el.getBoundingClientRect().right)}px`);
    // every dropdown has the app's chevron: its drawing (the middle half of its box) ends as far
    // from the edge as the text starts, and the text stops before it
    const selects = [...document.querySelectorAll("select")]
      .filter((el) => el.getClientRects().length > 0)
      .filter((el) => {
        const cs = getComputedStyle(el);
        const icon = el.parentElement.querySelector("svg")?.getBoundingClientRect();
        const box = el.getBoundingClientRect();
        if (!icon || cs.appearance !== "none") return true;
        const inset = box.right - icon.right + icon.width / 4;
        return Math.abs(inset - parseFloat(cs.paddingLeft)) > 1 || parseFloat(cs.paddingRight) < box.right - icon.left;
      })
      .map((el) => el.id);
    return { small, out, selects };
  });
  expect(r.small.length === 0, `${screen}: form controls under 16px, iOS zooms into them: ${JSON.stringify(r.small)}`);
  expect(r.out.length === 0, `${screen}: past the screen's edge: ${r.out.slice(0, 5).join("; ")}`);
  expect(r.selects.length === 0, `${screen}: a dropdown's arrow is off: ${r.selects.join(", ")}`);
  const rings = await focusRingProblems(page, screen);
  expect(rings.length === 0, rings.slice(0, 5).join("; "));
  const gaps = await spacingProblems(page, screen);
  expect(gaps.length === 0, gaps.slice(0, 5).join("; "));
}

const expect = (cond, msg) => {
  if (!cond) throw new Error(msg);
};

// The test daemon uses the Docker of the machine it runs on, with everything else that is there.
// So the clean-up never reaches it: every page gets this stand-in, and a run removes nothing.
// What the server itself refuses to remove is proven in Rust (tests/clean.rs).
async function standInClean(context) {
  const GB = 2 ** 30;
  const img = (id, name, detail, gb) => ({ id, name, detail, bytes: Math.round(gb * GB) });
  const state = {
    asked: null,
    finish: false,
    status: { auto: false, running: false },
    plan: {
      app_images: [img("i1", "ghcr.io/example/shop:1.4.0", "built 12 days ago", 0.8), img("i2", "ghcr.io/example/shop:1.3.9", "built 20 days ago", 0.6), img("i3", "untagged", "built 31 days ago", 0.3)],
      build_cache: Math.round(4.5 * GB),
      build_cache_old: 2 * GB,
      other_images: [img("i4", "example/one-off-tool:2", "built 5 months ago", 1.1)],
      containers: [img("c1", "old-wiki", "Exited (0) 3 weeks ago", 0.01)],
    },
  };
  await context.route("**/v1/server/clean**", async (r) => {
    const q = r.request();
    if (q.url().endsWith("/plan")) return r.fulfill({ json: { plan: state.plan, status: state.status } });
    if (q.method() === "PUT") Object.assign(state.status, q.postDataJSON().auto ? { auto: true, next_at: 1800000000 } : { auto: false, next_at: undefined });
    if (q.method() === "POST") {
      state.asked = q.postDataJSON();
      state.status.running = true;
      state.status.progress = { step: "images", at: 2, containers: 1, images: 3, build_cache: true, secs: 1 };
    } else if (q.method() === "GET" && state.status.running && state.finish) {
      state.status.running = false;
      delete state.status.progress;
      state.status.last = { at: Math.floor(Date.now() / 1000), by: "carlo@example.com", images: 3, containers: 1, freed: 6 * GB, build_cache: Math.round(4.5 * GB), kept: 0 };
      state.plan = { app_images: [], build_cache: 0, build_cache_old: 0, other_images: state.plan.other_images, containers: [] };
    }
    return r.fulfill({ status: q.method() === "POST" ? 202 : 200, json: state.status });
  });
  return state;
}

async function session(browserType, opts, label) {
  const browser = await browserType.launch();
  const context = await browser.newContext(opts);
  const clean = await standInClean(context);
  const page = await context.newPage();
  // say exactly what a CSP violation was, next to the browser's own console message
  await page.addInitScript(() =>
    document.addEventListener("securitypolicyviolation", (e) =>
      console.error(`CSP ${e.violatedDirective} blocked ${JSON.stringify(e.sample)} from ${e.sourceFile}:${e.lineNumber}:${e.columnNumber}`),
    ),
  );
  const problems = [];
  page.on("console", (m) => {
    if (m.type() !== "error") return;
    // Before sign-in and after sign-out the page asks who is signed in and is told 401: expected.
    if (/\/v1\/me$/.test(m.location().url) && m.text().includes("401")) return;
    // Playwright's WebKit driver inserts its own <style> (source web-inspector://bootstrap.js);
    // WebKit logs that as a bare "Refused to apply a stylesheet". Violations from the dashboard's
    // own code are still caught by the "CSP ... from <file>" line the init script logs.
    if (m.text().startsWith("Refused to apply a stylesheet because")) return;
    if (m.location().url.startsWith("web-inspector://")) return;
    problems.push(`console: ${m.text()} (${m.location().url})`);
  });
  page.on("pageerror", (e) => problems.push(`page error: ${e.message}`));
  return { browser, context, page, problems, label, clean };
}

async function signIn(page, user) {
  await page.goto(BASE + "/");
  await page.getByLabel("Email").fill(user);
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
}

async function signOut(page) {
  // from Your account, reached by its button on the apps list (the phone has no sidebar)
  await page.goto(BASE + "/");
  await page.getByRole("button", { name: "Your account" }).click();
  await page.getByRole("button", { name: "Sign out of this device" }).click();
  await page.getByRole("button", { name: "Sign in" }).waitFor();
}

const phone = { ...devices["iPhone 15"] };
const desktop = { viewport: { width: 1280, height: 860 } };

// Everything one browser checks. The two browsers use their own apps and accounts
// (dashboard-e2e.sh deploys `shop-ios` and `shop-desk`, ...), so they run side by side.
async function runBrowser([browserType, opts, label, b]) {
  const shop = `shop-${b}`;
  const scratch = `scratch-${b}`;
  // an app's row (its name is followed by a space: "shop-ios Running ...", not "shop-ios--pr-7")
  const row = (name) => page.getByRole("link", { name: new RegExp(`^${name} `) });
  const s = await session(browserType, opts, label);
  const { page, context } = s;
  // caret: "initial" so the screenshot does not insert its own caret-hiding style (a CSP report)
  const shot = (n) => SHOTS && page.screenshot({ path: `${SHOTS}/${label}-${n}.png`, fullPage: false, caret: "initial" });

  await check(`${label}: the sign-in screen passes the accessibility scan`, async () => {
    await page.goto(BASE + "/");
    await page.getByLabel("Email").waitFor();
    await axe(page, "sign in");
  });

  await check(`${label}: a Developer signs in, sees the apps and what needs them`, async () => {
    await signIn(page, DEV);
    await row(shop).waitFor();
    await page.getByText(/\d+ apps? needs? you/).waitFor();
    // the count under the title adds up with the filters: apps, then previews
    await page.getByText(/· \d+ apps? · \d+ previews?$/).waitFor();
    const cookies = await context.cookies();
    const c = cookies.find((x) => x.name === "crabploy_session");
    expect(c && c.httpOnly && c.sameSite === "Strict", `cookie flags: ${JSON.stringify(c)}`);
    expect(!(await page.evaluate(() => document.cookie)).includes("crabploy_session"), "page scripts can read the session");
    await shot("apps");
  }, { always: true });

  await check(`${label}: a multi-service app is one app, with its services inside`, async () => {
    const blog = `blog-${b}`;
    await page.goto(`${BASE}/`);
    await row(blog).waitFor();
    // its services are never apps of their own in the list
    expect((await row(`${blog}-web`).count()) === 0 && (await row(`${blog}-db`).count()) === 0, "a service listed as an app");
    await row(blog).getByText("2 services").waitFor();
    await row(blog).click();
    const services = page.getByRole("list", { name: "Services" });
    await services.getByRole("link", { name: /^web / }).waitFor();
    await services.getByRole("link", { name: /^db / }).getByText("database").waitFor();
    await axe(page, "multi-service app");
    await shot("stack");
    // a service opens its own page, which leads back to its app
    await services.getByRole("link", { name: /^db / }).click();
    await page.getByRole("heading", { name: "db", level: 1 }).waitFor();
    await page.getByText(`service of ${blog}`).waitFor();
    await page.getByRole("button", { name: "Back" }).click();
    await page.getByRole("list", { name: "Services" }).waitFor();
    expect(new URL(page.url()).pathname === `/apps/${blog}`, `back went to ${page.url()}`);
  });

  await check(`${label}: a multi-service app's logs: All with each line's service, or one service`, async () => {
    const blog = `blog-${b}`;
    await page.goto(`${BASE}/apps/${blog}/logs`);
    const pick = page.getByRole("group", { name: "Which service" });
    expect((await pick.getByRole("button", { name: "All" }).getAttribute("aria-pressed")) === "true", "All is not the default");
    await page.getByText(`web-ready-${b}`).waitFor({ timeout: 20000 });
    await page.getByText(`db-ready-${b}`).waitFor({ timeout: 20000 });
    const logDots = await pick.locator(".term-swatch").evaluateAll((els) => els.map((el) => el.getAttribute("data-svc")));
    expect(logDots.join(",") === "0,1", `log service swatches: ${logDots.join(", ")}`);
    // with All, each line carries its service's name
    const log = page.getByLabel(/^Logs of /);
    await log.getByText("db", { exact: true }).first().waitFor();
    await axe(page, "multi-service logs");
    await shot("stack-logs");
    await pick.getByRole("button", { name: "db" }).click();
    // the switch clears the view first: web's lines go, then db's own come back
    await page.getByText(`web-ready-${b}`).waitFor({ state: "detached", timeout: 10000 });
    await page.getByText(`db-ready-${b}`).waitFor({ timeout: 20000 });
    expect((await page.getByText(`web-ready-${b}`).count()) === 0, "web's lines under db");
    // one service at a time: no service column
    expect((await log.getByText("db", { exact: true }).count()) === 0, "a service column with one service");
    // back where the next checks start
    await page.goto(`${BASE}/`);
    await row(shop).waitFor();
  });

  await check(`${label}: the failed deploy says what Crabploy knows and quotes the app verbatim`, async () => {
    // from the apps list, whatever the check before left open
    if (new URL(page.url()).pathname !== "/") await page.goto(`${BASE}/`);
    await row(shop).click();
    await page.getByText(/didn't go live/).waitFor();
    await page.getByText(/previous version (kept|is still) serving/).first().waitFor();
    await page.getByText("Last lines from your app", { exact: false }).waitFor();
    // the daemon's reason is a sentence here: it starts with a capital letter
    await page.getByText(/^The container exited/).first().waitFor();
    await page.getByText("Error: missing STRIPE_KEY", { exact: false }).first().waitFor();
    expect((await page.getByRole("button", { name: /^Add / }).count()) === 0, "no guessed 'Add <VAR>' action");
    await page.getByRole("button", { name: "View logs" }).waitFor();
    expect((await page.getByRole("button", { name: "Destroy" }).count()) === 0, "a Developer is offered Destroy");
    await shot("app-failed");
  });

  await check(`${label}: live logs show a line the app prints while we watch`, async () => {
    await page.getByRole("button", { name: "View logs" }).click();
    await page.getByText("Live ·", { exact: false }).waitFor({ timeout: 20000 });
    const marker = `/e2e-${label}-${Date.now()}`;
    // a request to the app makes httpd print a line with this path
    await hit(`${shop}.test`, marker);
    await page.getByText(marker, { exact: false }).first().waitFor({ timeout: 20000 });
    await shot("logs");
  });

  await check(`${label}: the log scrolls inside its own panel, follows new lines, and Jump to latest comes back`, async () => {
    await page.goto(`${BASE}/apps/${shop}/logs`);
    await page.getByText("Live ·", { exact: false }).waitFor({ timeout: 20000 });
    // enough lines to scroll: each request makes httpd print one
    const batch = `/fill-${label}-${Date.now()}`;
    for (let i = 0; i < 80; i++) await hit(`${shop}.test`, `${batch}-${i}`);
    await page.getByText(`${batch}-79`, { exact: false }).first().waitFor({ timeout: 20000 });
    const body = page.getByLabel(/^Logs of /);
    const geo = () =>
      body.evaluate((el) => ({ top: el.scrollTop, max: el.scrollHeight - el.clientHeight, page: window.scrollY, fits: document.documentElement.scrollHeight <= window.innerHeight + 1 }));
    // following: the newest line is in view once the log has placed it (a frame or two later)
    await page
      .waitForFunction(() => {
        const el = document.querySelector('[aria-label^="Logs of "]');
        return el.scrollHeight - el.clientHeight - el.scrollTop < 32;
      }, null, { timeout: 5000 })
      .catch(() => {});
    let g = await geo();
    expect(g.max > 200, `the log does not scroll inside itself (overflow ${g.max}px)`);
    expect(g.max - g.top < 32, `not following the newest line: ${JSON.stringify(g)}`);
    // the panel fills the screen: the page itself has nothing to scroll
    expect(g.fits, "the page is taller than the screen with the log open");
    // a wheel over the log moves the log, not the page; mobile WebKit has no wheel, so there the
    // log is moved the way a swipe moves it, and its scroll must not chain on to the page
    if (b === "ios") {
      expect((await body.evaluate((el) => getComputedStyle(el).overscrollBehaviorY)) === "contain", "the log's scroll chains on to the page");
      await body.evaluate((el) => el.scrollBy(0, -600));
    } else {
      const box = await body.boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.wheel(0, -600);
    }
    await page.waitForFunction(() => {
      const el = document.querySelector('[aria-label^="Logs of "]');
      return el.scrollHeight - el.clientHeight - el.scrollTop > 100;
    });
    g = await geo();
    expect(g.page === 0, `the page scrolled with the log (scrollY ${g.page})`);
    // scrolled up: it stops following, and says how to get back
    const jump = page.getByRole("button", { name: "Jump to latest" });
    await jump.waitFor();
    const held = (await geo()).top;
    const more = `/while-up-${label}-${Date.now()}`;
    await hit(`${shop}.test`, more);
    await page.getByText(more, { exact: false }).first().waitFor({ timeout: 20000 });
    expect(Math.abs((await geo()).top - held) < 2, "a new line pulled the log down while you were reading");
    await shot("logs-scrolled-up");
    await jump.click();
    await jump.waitFor({ state: "detached" });
    // following again: the next line shows at the bottom by itself
    const next = `/after-jump-${label}-${Date.now()}`;
    await hit(`${shop}.test`, next);
    await page.getByText(next, { exact: false }).first().waitFor({ timeout: 20000 });
    await page.waitForFunction(() => {
      const el = document.querySelector('[aria-label^="Logs of "]');
      return el.scrollHeight - el.clientHeight - el.scrollTop < 32;
    });
    expect((await geo()).page === 0, "the page scrolled");
  });

  // that the API answers a Developer with names only is proven in Rust (envs_api.rs)
  await check(`${label}: a Developer sees env names, never values`, async () => {
    await page.goto(`${BASE}/apps/${shop}/env`);
    await page.getByText("Names only").waitFor();
    await page.getByText("STRIPE_KEY").waitFor();
    expect((await page.getByRole("button", { name: /^(Reveal |Add Env)/ }).count()) === 0, "a Reveal or Add button for a Developer");
    expect(!(await page.content()).includes("sk_test_"), "a secret on the page");
    await axe(page, "env (developer)");
    await shot("env-developer");
  });

  await check(`${label}: a Developer is told a required name is missing, and who can add it`, async () => {
    await page.goto(`${BASE}/apps/${scratch}`);
    const banner = page.getByRole("status").or(page.getByRole("alert")).filter({ hasText: "Missing MAILER_KEY" });
    await banner.waitFor();
    await banner.getByText("Ask an Admin").waitFor();
    expect((await page.getByRole("button", { name: /^Add / }).count()) === 0, "an Add action for a Developer");
  });

  await check(`${label}: a Developer reads the activity feed, without where people signed in from`, async () => {
    // that the API leaves out IPs and token ids for a Developer is proven in Rust
    // (roles::developers_read_the_activity_feed_without_where_people_signed_in_from)
    await page.goto(`${BASE}/activity`);
    await page.getByText(new RegExp(`carlo@example\\.com deployed ${shop}`)).first().waitFor();
    await axe(page, "activity (developer)");
    await page.goto(`${BASE}/people`);
    await page.getByText("Your sessions only").waitFor();
    expect((await page.getByRole("button", { name: "Invite someone" }).count()) === 0, "a Developer may invite");
    await axe(page, "people (developer)");
  });

  // the rest is the Owner's
  await check(`${label}: the Owner signs in`, async () => {
    await signOut(page);
    await signIn(page, OWNER);
  }, { always: true });

  await check(`${label}: a multi-service app's env: All lists every service's variables and edits the right one`, async () => {
    const blog = `blog-${b}`;
    const owner = await login(OWNER);
    const seedWeb = await apiAs(owner, "PUT", `apps/${blog}-web/envs`, {
      set: [{ key: "WEB_ONLY", value: `web-${b}`, target: "production" }],
    });
    expect(seedWeb.status === 200, `seed web env: ${seedWeb.text}`);
    const seedDb = await apiAs(owner, "PUT", `apps/${blog}-db/envs`, {
      set: [{ key: "DB_ONLY", value: `db-${b}`, target: "production" }],
    });
    expect(seedDb.status === 200, `seed db env: ${seedDb.text}`);

    await page.goto(`${BASE}/apps/${blog}/env`);
    const pick = page.getByRole("group", { name: "Which service" });
    await pick.getByRole("button", { name: "All" }).waitFor();
    expect((await pick.getByRole("button", { name: "All" }).getAttribute("aria-pressed")) === "true", "All is not the default");
    const list = page.getByRole("list", { name: "production variables" });
    await list.getByText("WEB_ONLY", { exact: true }).waitFor();
    await list.getByText("DB_ONLY", { exact: true }).waitFor();
    // each row carries the service that owns the variable
    expect((await list.getByText("web", { exact: true }).count()) >= 1, "web's service label missing");
    expect((await list.getByText("db", { exact: true }).count()) >= 1, "db's service label missing");
    // and its Logs color circle (service order: web = 0, db = 1) on the rows and the service pills
    const rowDots = await list.locator(".chip .svc-dot").evaluateAll((els) => els.map((el) => el.getAttribute("data-svc")));
    expect(rowDots.includes("0") && rowDots.includes("1"), `row service dots: ${rowDots.join(", ")}`);
    const pillDots = await pick.locator(".pill .svc-dot").evaluateAll((els) => els.map((el) => el.getAttribute("data-svc")));
    expect(pillDots.join(",") === "0,1", `service pill dots: ${pillDots.join(", ")}`);

    await page.getByRole("button", { name: "Reveal WEB_ONLY for web" }).click();
    await list.getByText(`web-${b}`, { exact: true }).waitFor();

    await page.getByRole("button", { name: "Edit DB_ONLY for db" }).click();
    const edit = page.getByRole("dialog");
    await edit.getByLabel("New value").fill(`db-${b}-2`);
    await edit.getByRole("button", { name: "Save" }).click();
    await edit.waitFor({ state: "detached" });
    const gotDb = await apiAs(owner, "GET", `apps/${blog}-db/envs/DB_ONLY?target=production`);
    expect(gotDb.json.value === `db-${b}-2`, `db value: ${gotDb.text}`);
    const gotWeb = await apiAs(owner, "GET", `apps/${blog}-web/envs/WEB_ONLY?target=production`);
    expect(gotWeb.json.value === `web-${b}`, `web value changed: ${gotWeb.text}`);

    await axe(page, "multi-service env all");
    await shot("stack-env-all");

    // on All the sheet asks for the service: nothing is assumed, and nothing saves without it
    await page.getByRole("button", { name: "Add Env" }).click();
    const ask = page.getByRole("dialog");
    await ask.getByLabel("Name", { exact: true }).fill("web_added");
    await ask.getByLabel("Value").fill(`all-${b}`);
    expect((await ask.getByLabel("Service").inputValue()) === "", "All assumes a service");
    expect(await ask.getByRole("button", { name: "Save" }).isDisabled(), "saves without a service");
    await axe(page, "add env (all services)");
    await shot("env-add-all");
    await ask.getByLabel("Service").selectOption({ label: "web" });
    await ask.getByRole("button", { name: "Save" }).click();
    await ask.waitFor({ state: "detached" });
    const onWeb = await apiAs(owner, "GET", `apps/${blog}-web/envs/WEB_ADDED?target=production`);
    expect(onWeb.json.value === `all-${b}`, `added to web: ${onWeb.text}`);
    const onDb = await apiAs(owner, "GET", `apps/${blog}-db/envs/WEB_ADDED?target=production`);
    expect(onDb.status === 404, `also added to db: ${onDb.status}`);

    // a picked service is the one it adds to
    await pick.getByRole("button", { name: "db", exact: true }).click();
    await page.getByRole("list", { name: "production variables" }).getByText("DB_ONLY", { exact: true }).waitFor();
    expect((await page.getByText("WEB_ONLY", { exact: true }).count()) === 0, "web's variable under db");
    await page.getByRole("button", { name: "Add Env" }).click();
    const add = page.getByRole("dialog");
    await add.getByLabel("Value").waitFor();
    expect((await add.getByLabel("Service").evaluate((el) => el.selectedOptions[0].text)) === "db", "the service on screen is not the one chosen");
    expect((await add.getByLabel("Name", { exact: true }).inputValue()) === "", "the last variable is still in the sheet");
    await add.getByLabel("Name").fill("DB_ADDED");
    await add.getByLabel("Value").fill(`added-${b}`);
    await add.getByRole("button", { name: "Save" }).click();
    await add.waitFor({ state: "detached" });
    const addedDb = await apiAs(owner, "GET", `apps/${blog}-db/envs/DB_ADDED?target=production`);
    expect(addedDb.json.value === `added-${b}`, `added value: ${addedDb.text}`);
    const addedWeb = await apiAs(owner, "GET", `apps/${blog}-web/envs/DB_ADDED?target=production`);
    expect(addedWeb.status === 404, `also added to web: ${addedWeb.status} ${addedWeb.text}`);
    // choosing another service there shows that service's list after saving, with the new row
    await page.getByRole("button", { name: "Add Env" }).click();
    await add.getByLabel("Service").selectOption({ label: "web" });
    await add.getByLabel("Name").fill("WEB_FROM_DB");
    await add.getByLabel("Value").fill("x");
    await add.getByRole("button", { name: "Save" }).click();
    await page.getByRole("list", { name: "production variables" }).getByText("WEB_FROM_DB", { exact: true }).waitFor();
    expect((await pick.getByRole("button", { name: "web", exact: true }).getAttribute("aria-pressed")) === "true", "still on db's list");
    await page.goto(`${BASE}/`);
    await row(shop).waitFor();
  });

  await check(`${label}: a pasted .env is looked over, saved to one service, and applied with a restart`, async () => {
    const blog = `blog-${b}`;
    const owner = await login(OWNER);
    const seed = await apiAs(owner, "PUT", `apps/${blog}-web/envs`, {
      set: [{ key: "APP_MODE", value: `old-secret-${b}`, target: "production" }],
    });
    expect(seed.status === 200, `seed: ${seed.text}`);
    await page.goto(`${BASE}/apps/${blog}/env`);
    await page.getByRole("button", { name: "Add Env" }).click();
    const dialog = page.getByRole("dialog");
    const name = dialog.getByLabel("Name", { exact: true });
    // one NAME=value fills both fields, and a name read at build time goes to build
    await name.fill(`VITE_TITLE="My app"`);
    expect((await name.inputValue()) === "VITE_TITLE" && (await dialog.getByLabel("Value").inputValue()) === "My app", "NAME=value is not split");
    expect((await dialog.getByLabel("When it's read").inputValue()) === "build", "VITE_ is not a build value");

    await name.fill(`# my app\nexport APP_MODE=new-${b}\nVITE_API=https://api.example.com\nDROP_ME=1\nnot a variable\nTWICE=1\nTWICE=2 # note\nCERT="-----BEGIN-----\nab==\n-----END-----"\n`);
    const list = dialog.getByRole("list", { name: "Pasted variables" });
    await list.getByText("CERT", { exact: true }).waitFor();
    await dialog.getByText("Skipped line 5: not NAME=value. TWICE is there twice: the last one counts.").waitFor();
    expect(await dialog.getByRole("button", { name: "Save 5" }).isDisabled(), "saves a paste without a service");
    // which ones replace a value is known once the service is; the value itself never shows
    await dialog.getByLabel("Service").selectOption({ label: "db" });
    expect((await list.getByText("replaces the current value").count()) === 0, "db has no APP_MODE to replace");
    await dialog.getByLabel("Service").selectOption({ label: "web" });
    await list.getByRole("listitem").filter({ hasText: "APP_MODE" }).getByText("replaces the current value").waitFor();
    expect((await list.getByText("replaces the current value").count()) === 1, "a new name is said to replace a value");
    expect(!(await page.content()).includes(`old-secret-${b}`), "the current value is on the page");
    await list.getByRole("button", { name: /^build: when VITE_API/ }).click();
    await list.getByRole("button", { name: /^runtime: when VITE_API/ }).waitFor();
    await dialog.getByRole("button", { name: "Leave out DROP_ME" }).click();
    await axe(page, "review a pasted .env");
    await shot("env-paste-review");

    // the server's refusal stays in the sheet, with everything still there
    await page.route("**/v1/apps/*/envs", (r) => (r.request().method() === "PUT" ? r.fulfill({ status: 400, json: { error: { code: "bad_request", message: "Too many variables." } } }) : r.continue()));
    const logged = page.waitForEvent("console", (m) => m.text().includes("400"));
    await dialog.getByRole("button", { name: "Save 4" }).click();
    await dialog.getByText("Too many variables.").waitFor();
    // the browser logs the refusal made above: the one error that is meant to be there
    await logged;
    s.problems.pop();
    await page.unroute("**/v1/apps/*/envs");
    await dialog.getByRole("button", { name: "Save 4" }).click();
    await dialog.waitFor({ state: "detached" });
    const got = async (key, app = "web") => (await apiAs(owner, "GET", `apps/${blog}-${app}/envs/${key}?target=production`)).json;
    expect((await got("APP_MODE")).value === `new-${b}`, "APP_MODE is not replaced");
    expect((await got("TWICE")).value === "2", "the last TWICE did not win");
    expect((await got("CERT")).value === "-----BEGIN-----\nab==\n-----END-----", "the value over several lines is not whole");
    expect((await got("VITE_API")).scope === "runtime", "the changed scope is not saved");
    expect((await got("DROP_ME")).value === undefined, "a variable that was left out is saved");
    expect((await got("CERT", "db")).value === undefined, "also saved to db");

    // what comes next is in view, and nothing restarted by itself
    const next = page.getByRole("status").filter({ hasText: "Restart needed" });
    await next.getByText(/^(web|web and db|db and web) keeps? the old values/).waitFor();
    const box = await next.boundingBox();
    expect(box && box.y >= 0 && box.y + box.height <= page.viewportSize().height, "Restart needed is out of view");
    const kept = await page.evaluate(() => JSON.stringify([location.href, { ...localStorage }, { ...sessionStorage }]));
    expect(!kept.includes(`new-${b}`), "a value is in the address or the browser's storage");
    await next.getByRole("button", { name: "Restart" }).click();
    await dialog.getByRole("button", { name: "Restart and apply" }).click();
    await dialog.getByText("Done", { exact: true }).waitFor({ timeout: 60000 });
    await dialog.getByRole("button", { name: "Close" }).click();
    await page.getByText("Restart needed").waitFor({ state: "detached" });
    await page.goto(`${BASE}/`);
    await row(shop).waitFor();
  });

  await check(`${label}: the Owner rolls back from the history, with a confirm sheet`, async () => {
    await page.goto(`${BASE}/apps/${shop}`);
    await page.getByRole("heading", { name: "Deploy history" }).waitFor();
    await page.getByRole("button", { name: "Roll back" }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("heading", { name: /Roll back to/ }).waitFor();
    await shot("rollback-sheet");
    await dialog.getByRole("button", { name: "Roll back" }).click();
    await dialog.getByText("Done", { exact: true }).waitFor({ timeout: 60000 });
    await dialog.getByRole("button", { name: "Close" }).click();
    await dialog.waitFor({ state: "detached" });
  });

  await check(`${label}: Restart goes through and the app keeps answering`, async () => {
    await page.getByRole("button", { name: "Restart" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: "Restart" }).click();
    await dialog.getByText("Done", { exact: true }).waitFor({ timeout: 60000 });
    await dialog.getByRole("button", { name: "Close" }).click();
    const status = await hit(`${shop}.test`, "/");
    expect(status === 200, `the app answered ${status}`);
  });

  if (label === "webkit-iphone") {
    await check(`${label}: dragging a sheet down by its handle dismisses it (frames saved)`, async () => {
      await page.getByRole("button", { name: "Restart" }).click();
      const sheet = page.locator(".sheet");
      await sheet.getByRole("heading", { name: /Restart/ }).waitFor();
      // wait until the sheet has settled: the same position for 5 frames in a row
      await page.waitForFunction(
        () => {
          const y = document.querySelector(".sheet").getBoundingClientRect().y;
          window.__still = window.__y === y ? (window.__still || 0) + 1 : 0;
          window.__y = y;
          return window.__still >= 5;
        },
        null,
        { polling: "raf" },
      );
      const last = (await sheet.boundingBox()).y;
      const h = await page.locator(".sheet-handle").boundingBox();
      const x = h.x + h.width / 2;
      let y = h.y + h.height / 2;
      await page.mouse.move(x, y);
      await page.mouse.down();
      await shot("drag-0");
      for (let i = 1; i <= 3; i++) {
        for (let k = 0; k < 8; k++) await page.mouse.move(x, (y += 12));
        const top = (await sheet.boundingBox()).y;
        expect(top > last + i * 60, `the sheet follows the finger (top ${top}, opened at ${last})`);
        await shot(`drag-${i}`);
      }
      await page.mouse.up();
      await page.getByRole("dialog").waitFor({ state: "detached" });
      await shot("drag-4-dismissed");
    });
  }

  await check(`${label}: the Owner reveals a value, changes it, and applies it with a restart`, async () => {
    await page.goto(`${BASE}/apps/${shop}/env`);
    const eye = page.getByRole("button", { name: "Reveal STRIPE_KEY" });
    expect((await eye.getAttribute("aria-pressed")) === "false", "a hidden value's eye says it is shown");
    await eye.click();
    await page.getByText(`sk_test_${b}_1`).waitFor();
    expect((await page.getByRole("button", { name: "Hide STRIPE_KEY" }).getAttribute("aria-pressed")) === "true", "a shown value's eye says it is hidden");
    await page.getByRole("button", { name: "Edit STRIPE_KEY" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("New value").fill(`sk_test_${b}_2`);
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByText("Restart needed").waitFor();
    await axe(page, "env (owner, restart needed)");
    await shot("env-restart-needed");
    await page.getByRole("status").filter({ hasText: "Restart needed" }).getByRole("button", { name: "Restart" }).click();
    await dialog.getByRole("button", { name: "Restart and apply" }).click();
    await dialog.getByText("Done", { exact: true }).waitFor({ timeout: 60000 });
    await dialog.getByRole("button", { name: "Close" }).click();
    await page.getByText("Restart needed").waitFor({ state: "detached" });
    // the new value is the one stored
    const owner = await login(OWNER);
    const v = await apiAs(owner, "GET", `apps/${shop}/envs/STRIPE_KEY?target=production`);
    expect(v.json.value === `sk_test_${b}_2`, `stored: ${v.text}`);
  });

  await check(`${label}: a rename keeps the value without reading it, and a name in use is refused`, async () => {
    const owner = await login(OWNER);
    const seed = await apiAs(owner, "PUT", `apps/${shop}/envs`, {
      set: [{ key: "MAIL_KEY", value: `mail-secret-${b}`, target: "production" }, { key: "VITE_NAME", value: "Shop", scope: "build", target: "production" }],
    });
    expect(seed.status === 200, `seed: ${seed.text}`);
    await page.goto(`${BASE}/apps/${shop}/env`);
    const answers = [];
    const keep = async (r) => r.url().includes("/envs") && answers.push(await r.text().catch(() => ""));
    page.on("response", keep);
    await page.getByRole("button", { name: "Edit MAIL_KEY" }).click();
    const dialog = page.getByRole("dialog");
    const name = dialog.getByLabel("Name", { exact: true });
    expect(await dialog.getByRole("button", { name: "Save" }).isDisabled(), "saves an edit that changes nothing");
    await name.fill("STRIPE_KEY");
    await dialog.getByText("Already set for production. Pick another name.").waitFor();
    expect(await dialog.getByRole("button", { name: "Save" }).isDisabled(), "saves over a name in use");
    await name.fill("MAILER_TOKEN");
    await dialog.getByText("Your app must read the new name.").waitFor();
    await axe(page, "rename an env");
    await shot("env-rename");
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    const list = page.getByRole("list", { name: "production variables" });
    await list.getByText("MAILER_TOKEN", { exact: true }).waitFor();
    expect((await list.getByText("MAIL_KEY", { exact: true }).count()) === 0, "the old name is still there");
    await page.getByRole("status").filter({ hasText: "Restart needed" }).waitFor();
    expect(answers.length > 0 && !answers.join().includes(`mail-secret-${b}`), "the value came to the browser");
    const got = await apiAs(owner, "GET", `apps/${shop}/envs/MAILER_TOKEN?target=production`);
    expect(got.json.value === `mail-secret-${b}` && got.json.scope === "runtime", `renamed: ${got.text}`);
    // changing only when it is read keeps the value too
    await page.getByRole("button", { name: "Edit VITE_NAME" }).click();
    await dialog.getByLabel("When it's read").selectOption("runtime");
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    const scoped = await apiAs(owner, "GET", `apps/${shop}/envs/VITE_NAME?target=production`);
    expect(scoped.json.value === "Shop" && scoped.json.scope === "runtime", `scope: ${scoped.text}`);
    // production to both, then to previews only: the sheet says who goes without, the value stays
    await page.getByRole("button", { name: "Edit MAILER_TOKEN" }).click();
    const target = dialog.getByLabel("For");
    await target.selectOption("preview");
    await dialog.getByText("Production will have no MAILER_TOKEN.").waitFor();
    await target.selectOption("all");
    await dialog.getByText("Production will have no MAILER_TOKEN.").waitFor({ state: "detached" });
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    page.off("response", keep);
    expect(!answers.join().includes(`mail-secret-${b}`), "the value came to the browser");
    const both = await apiAs(owner, "GET", `apps/${shop}/envs/MAILER_TOKEN?target=all`);
    expect(both.json.value === `mail-secret-${b}`, `moved: ${both.text}`);
    // STRIPE_KEY has a production value: one for both next to it, renamed and moved in one save, is refused
    await apiAs(owner, "PUT", `apps/${shop}/envs`, { set: [{ key: "STRIPE_KEY", value: "for-both", target: "all" }] });
    await page.reload();
    await page.getByRole("button", { name: "Edit VITE_NAME" }).click();
    await target.selectOption("all");
    await name.fill("STRIPE_KEY");
    await dialog.getByText("STRIPE_KEY is already set for both. Pick another.").waitFor();
    expect(await dialog.getByRole("button", { name: "Save" }).isDisabled(), "saves over a name in use");
    await axe(page, "move an env");
    await shot("env-move");
    await name.fill("SHOP_NAME");
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    const once = await apiAs(owner, "GET", `apps/${shop}/envs/SHOP_NAME?target=all`);
    expect(once.json.value === "Shop", `renamed and moved: ${once.text}`);
    await page.goto(`${BASE}/activity`);
    await page.getByText(`carlo@example.com renamed env values on ${shop}`).first().waitFor();
    await apiAs(owner, "PUT", `apps/${shop}/envs`, { remove: [{ key: "MAILER_TOKEN" }, { key: "SHOP_NAME" }, { key: "STRIPE_KEY", target: "all" }] });
  });

  await check(`${label}: a preview is kept longer from the Previews tab`, async () => {
    await page.goto(`${BASE}/apps/${shop}/previews`);
    await page.getByText(`pr-7.${shop}.test`).waitFor();
    await page.getByRole("button", { name: "Extend preview pr-7" }).click();
    const dialog = page.getByRole("dialog");
    const keep = dialog.getByLabel("Keep it for");
    // it has 7 days: 3 days would shorten it, so the sheet says so and offers nothing to press
    await keep.selectOption({ label: "3 days from now" });
    await dialog.getByText("It already lives longer than that.").waitFor();
    expect(await dialog.getByRole("button", { name: "Extend" }).isDisabled(), "Extend is pressable for a shorter time");
    await keep.selectOption({ label: "30 days from now" });
    await dialog.getByText(/^Until /).waitFor();
    await axe(page, "extend a preview");
    await shot("preview-extend");
    await dialog.getByRole("button", { name: "Extend" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByText(/expires in 30d/).waitFor();
    const st = await apiAs(await login(OWNER), "GET", "status");
    const pv = st.json.apps.find((a) => a.name === `${shop}--pr-7`);
    expect(pv && Date.parse(pv.expires_at) > Date.now() + 29 * 86_400_000, `expiry: ${pv?.expires_at}`);
  });

  await check(`${label}: a name the .env.schema requires is added from its notice`, async () => {
    await page.goto(`${BASE}/apps/${scratch}`);
    await page.getByText("Missing MAILER_KEY").waitFor();
    await axe(page, "overview (missing required name)");
    await shot("missing-overview");
    await page.getByRole("button", { name: "Add MAILER_KEY" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("heading", { name: "Add MAILER_KEY" }).waitFor();
    expect((await dialog.getByLabel("Name").inputValue()) === "MAILER_KEY", "the name is filled in");
    expect((await dialog.getByLabel("For").inputValue()) === "production", "for production");
    await dialog.getByLabel("Value").fill(`mk_${b}`);
    await dialog.getByRole("button", { name: "Save" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByText("Missing MAILER_KEY").waitFor({ state: "detached" });
    const v = await apiAs(await login(OWNER), "GET", `apps/${scratch}/envs/MAILER_KEY?target=production`);
    expect(v.json.value === `mk_${b}`, `stored: ${v.text}`);
    // a preview's missing name is on the Preview side of Env, naming the preview
    await page.goto(`${BASE}/apps/${shop}/env`);
    await page.getByRole("group", { name: "Environment" }).getByRole("button", { name: /^Preview/ }).click();
    const banner = page.getByRole("status").or(page.getByRole("alert")).filter({ hasText: "Missing SENTRY_DSN" });
    await banner.getByText("pr-7 runs without it").waitFor();
    expect((await page.getByText("Missing DATABASE_URL").count()) === 0, "a name with a preview value is called missing");
    // the pills fade to their new colors: scan once nothing is moving
    await page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
    await axe(page, "env preview (missing required name)");
    await shot("missing-env-preview");
    // a preview's own page opens on its Preview side
    await page.goto(`${BASE}/apps/${shop}--pr-7/env`);
    const side = page.getByRole("group", { name: "Environment" }).getByRole("button", { name: /^Preview/ });
    await side.waitFor();
    expect((await side.getAttribute("aria-pressed")) === "true", "a preview's Env does not open on Preview");
  });

  await check(`${label}: a preview is deleted from the Previews tab`, async () => {
    await page.goto(`${BASE}/apps/${shop}/previews`);
    // who can open previews here (ADR 0043)
    await page.getByTestId("preview-access").getByText(/Access: Sign-in required/).waitFor();
    await page.getByText(`pr-7.${shop}.test`).waitFor();
    await axe(page, "previews");
    await shot("previews");
    await page.getByRole("button", { name: "Delete preview pr-7" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: "Delete preview" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByRole("list", { name: "Recently removed previews" }).getByText("pr-7").waitFor();
    const st = await apiAs(await login(OWNER), "GET", "status");
    expect(!st.json.apps.some((a) => a.name === `${shop}--pr-7`), "the preview is still there");
  });

  await check(`${label}: the Owner invites someone and makes them an Admin`, async () => {
    const sam = `sam-${b}@example.com`;
    await page.goto(`${BASE}/people`);
    await page.getByRole("button", { name: "Invite someone" }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Email").fill(sam);
    const password = await dialog.getByLabel("Password").inputValue();
    await dialog.getByRole("button", { name: "Invite" }).click();
    await dialog.getByText(`${sam} can sign in`).waitFor();
    await dialog.getByRole("button", { name: "Done" }).click();
    expect(password.length >= 12, `password ${password}`);
    expect(!!(await login(sam, undefined, password)), "the invited account cannot sign in with the password shown");
    await page.getByRole("button", { name: new RegExp(`^Manage ${sam} .*Developer$`) }).click();
    await dialog.getByLabel("Role").selectOption("admin");
    await dialog.getByRole("button", { name: "Save role" }).click();
    await page.getByRole("button", { name: new RegExp(`^Manage ${sam} .*Admin$`) }).waitFor();
    await axe(page, "people (owner)");
    await shot("people");
  });

  await check(`${label}: an API key is made, rolled and deleted; each old secret stops working`, async () => {
    const keyLabel = `ci-${b}`;
    await page.goto(`${BASE}/people`);
    await page.getByRole("button", { name: "New API key" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Label").fill(keyLabel);
    await dialog.getByRole("button", { name: "Create key" }).click();
    // the key the dialog shows (next to its Copy button)
    const shown = async () => (await dialog.getByRole("definition").filter({ has: page.getByRole("button", { name: /^Copy/ }) }).first().textContent()).match(/cbk_[0-9a-f]+/)?.[0];
    const first = await shown();
    await dialog.getByRole("button", { name: "Done" }).click();
    expect((await apiAs(first, "GET", "whoami")).status === 200, "the new key does not work");
    await page.getByRole("button", { name: `Roll ${keyLabel}` }).click();
    await dialog.getByRole("button", { name: "Roll key" }).click();
    const second = await shown();
    await dialog.getByRole("button", { name: "Done" }).click();
    expect(second !== first, "rolling gave the same secret");
    expect((await apiAs(first, "GET", "whoami")).status === 401, "the rolled-away secret still works");
    expect((await apiAs(second, "GET", "whoami")).status === 200, "the new secret does not work");
    await page.getByRole("button", { name: `Delete ${keyLabel}` }).click();
    await dialog.getByText(/Last used|Never used/).waitFor();
    await dialog.getByRole("button", { name: "Delete key" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByRole("button", { name: `Delete ${keyLabel}` }).waitFor({ state: "detached" });
    expect((await apiAs(second, "GET", "whoami")).status === 401, "the deleted key still works");
  });

  await check(`${label}: a session is signed out from People and its token stops working`, async () => {
    const token = await login(DEV, `ci-runner-${b}`);
    expect((await apiAs(token, "GET", "whoami")).status === 200, "the CLI session does not work");
    await page.goto(`${BASE}/people`);
    const out = page.getByRole("button", { name: `Sign out crabploy CLI · ci-runner-${b} of ${DEV}` });
    await out.click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: "Sign out" }).click();
    await out.waitFor({ state: "detached" });
    expect((await apiAs(token, "GET", "whoami")).status === 401, "the signed-out session still works");
  });

  await check(`${label}: the activity feed says what happened in plain words, and filters`, async () => {
    await page.goto(`${BASE}/activity`);
    // earlier than the first page of everything, so on Deploys
    await page.getByRole("button", { name: "Deploys" }).click();
    await page.getByText(new RegExp(`carlo@example\\.com rolled back ${shop}`)).first().waitFor();
    await page.getByRole("button", { name: "Everything" }).click();
    await page.getByText(new RegExp(`carlo@example\\.com extended preview pr-7 of ${shop}`)).first().waitFor();
    await page.getByText(new RegExp(`carlo@example\\.com deleted preview pr-7 of ${shop}`)).first().waitFor();
    await page.getByRole("button", { name: "Access" }).click();
    await page.getByText(/carlo@example\.com signed in/).first().waitFor();
    expect((await page.getByText(new RegExp(`rolled back ${shop}`)).count()) === 0, "Access shows deploys");
    await page.getByRole("button", { name: "Everything" }).click();
    await page.getByRole("button", { name: "Filter by app or person" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("App").selectOption(shop);
    await dialog.getByRole("button", { name: "Show" }).click();
    await page.getByText(`app ${shop}`).waitFor();
    await page.getByText(new RegExp(`rolled back ${shop}`)).first().waitFor();
    await axe(page, "activity (owner)");
    await shot("activity");
  });

  await check(`${label}: the apps list, the app page, logs and sign-in pass the accessibility scan`, async () => {
    await page.goto(`${BASE}/`);
    await row(shop).waitFor();
    await axe(page, "apps");
    await page.goto(`${BASE}/apps/${shop}`);
    await page.getByRole("heading", { name: "Deploy history" }).waitFor();
    await axe(page, "app overview");
    await page.goto(`${BASE}/apps/${shop}/logs`);
    await page.getByText("Live ·", { exact: false }).waitFor({ timeout: 20000 });
    await axe(page, "logs");
  });

  await check(`${label}: Destroy needs the app's name typed, Escape closes, focus returns`, async () => {
    await page.goto(`${BASE}/apps/${scratch}`);
    const open = page.getByRole("button", { name: "Destroy" });
    // by keyboard: a tapped button never takes focus in Safari, so focus return is a keyboard matter
    await open.focus();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("heading", { name: `Destroy ${scratch}?` }).waitFor();
    const go = dialog.getByRole("button", { name: "Destroy" });
    expect(await go.isDisabled(), "Destroy is enabled before the name is typed");
    await shot("destroy-sheet");
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
    expect(await open.evaluate((el) => el === document.activeElement), "focus did not return to the Destroy button");
  });

  if (label === "chromium-desktop") {
    await check(`${label}: destroying an app after typing its name`, async () => {
      await page.getByRole("button", { name: "Destroy" }).click();
      const dialog = page.getByRole("dialog");
      await dialog.getByLabel(new RegExp(`Type ${scratch} to confirm`)).fill(scratch);
      await dialog.getByRole("button", { name: "Destroy" }).click();
      await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
      await row(scratch).waitFor({ state: "detached" });
    });
  }

  await check(`${label}: the Server screen shows the machine's CPU and memory over time, and memory by app`, async () => {
    // The daemon keeps one point a minute, and a line needs two: a fresh test daemon has had no
    // second minute yet. The real answer is used, with its latest point repeated one minute
    // earlier, so the screen draws now; how the sampler collects them is proven in Rust
    // (dashboard::the_sampler_sees_the_machine_and_each_apps_cpu_and_memory).
    // (The latest point is not always the last slot: that one is empty until its minute is sampled.)
    const pad = (a) => {
      const i = a.findLastIndex((v) => v != null);
      return i > 0 && a[i - 1] == null ? a.with(i - 1, a[i]) : a;
    };
    await page.route("**/v1/metrics*", async (route) => {
      const r = await route.fetch();
      const m = await r.json();
      m.host.cpu = pad(m.host.cpu);
      m.host.mem = pad(m.host.mem);
      for (const a of Object.values(m.apps)) Object.assign(a, { cpu: pad(a.cpu), mem: pad(a.mem) });
      // not what else happens to run on this machine
      m.host.mem_total = 8 * 2 ** 30;
      m.host.mem_used = 5 * 2 ** 30;
      m.host.cache = 2 * 2 ** 30;
      m.host.docker = { engine: 180 * 2 ** 20, ports: 610 * 2 ** 20, port_helpers: 200, engine_cache: 1.7 * 2 ** 30, builds: 240 * 2 ** 20, others: [{ name: "old-wiki", mem: 700 * 2 ** 20 }, { name: "uptime-checker-with-a-rather-long-name-1", mem: 160 * 2 ** 20 }] };
      await route.fulfill({ response: r, json: m });
    });
    await page.goto(`${BASE}/server`);
    // the sparkline's name carries its latest value, low and high once there is data
    const cpu = page.getByRole("img", { name: /^CPU, (last 24 hours|since \d\d:\d\d): now \d/ });
    await cpu.waitFor({ timeout: 30000 });
    await page.getByRole("img", { name: /^Memory in use, (last 24 hours|since \d\d:\d\d): now \d/ }).waitFor();
    await page.getByRole("meter", { name: "Disk in use" }).waitFor();
    // one slice per app: a multi-service app's services together under its name (the biggest
    // apps get their own slice; blog's two services make it one of them)
    const byApp = page.getByRole("list", { name: "Memory by app" });
    await byApp.getByText(`blog-${b}`, { exact: true }).waitFor();
    expect((await byApp.getByText(`blog-${b}-web`).count()) === 0, "a service of blog as an app of its own");
    // "Docker" opens to say what is inside: other containers by name, builds, Docker itself
    const docker = byApp.getByRole("button", { name: /^Docker 2 other containers/ });
    const inside = page.getByRole("list", { name: "Inside Docker" });
    expect(!(await inside.isVisible()), "Docker's parts show before a tap");
    await docker.click();
    await inside.getByText("old-wiki", { exact: true }).waitFor();
    await axe(page, "server, Docker open");
    await docker.scrollIntoViewIfNeeded();
    await shot("server-docker");
    // the crosshair answers the keyboard
    await cpu.focus();
    await page.keyboard.press("ArrowLeft");
    await page.getByRole("status").filter({ hasText: /%/ }).first().waitFor();
    await axe(page, "server");
    await shot("server");
    // the Apps list carries each app's memory (its CPU line, one point per 30 minutes, needs an
    // hour of samples before it is a line)
    await page.goto(`${BASE}/`);
    await row(shop).getByText(/^\d+(\.\d)? (KB|MB)$/).waitFor();
    await axe(page, "apps with usage");
    await page.unroute("**/v1/metrics*");
  });

  await check(`${label}: the Server clean-up shows what goes, removes only that, and runs daily when turned on`, async () => {
    await page.goto(`${BASE}/server`);
    const section = page.getByRole("list", { name: "Clean up" });
    await section.getByRole("button", { name: "Turn on the daily clean-up" }).click();
    await section.getByRole("button", { name: "Turn off the daily clean-up" }).waitFor();
    await section.scrollIntoViewIfNeeded();
    await axe(page, "clean up");
    await shot("clean");
    await section.getByRole("button", { name: "Clean up", exact: true }).click();
    const dialog = page.getByRole("dialog");
    expect(!(await dialog.getByRole("checkbox", { name: /^Stopped containers/ }).isChecked()), "stopped containers are picked before anyone asks");
    await dialog.getByText(/^Show all 3/).click();
    await dialog.getByText("ghcr.io/example/shop:1.4.0").waitFor();
    await axe(page, "clean up, the sheet");
    await shot("clean-sheet");
    await dialog.getByRole("checkbox", { name: /^Stopped containers/ }).check();
    await dialog.getByRole("button", { name: /^Free about/ }).click();
    await dialog.getByText("2 of 3").waitFor();
    await axe(page, "clean up, running");
    await shot("clean-running");
    // closed and reloaded, it is still followed; the build cache has no count, only a clock
    s.clean.status.progress = { ...s.clean.status.progress, step: "build_cache", at: 0, secs: 47 };
    await page.reload();
    await section.getByText("Clearing build cache · 0:47").waitFor();
    await section.getByRole("button", { name: "Show" }).click();
    await dialog.getByText("0:47").waitFor();
    await axe(page, "clean up, the build cache");
    await shot("clean-running-cache");
    s.clean.finish = true;
    await dialog.getByText("Freed 6.0 GB").waitFor();
    expect(JSON.stringify(s.clean.asked) === JSON.stringify({ images: ["i1", "i2", "i3"], containers: ["c1"], build_cache: true }), `asked for ${JSON.stringify(s.clean.asked)}`);
    await axe(page, "clean up, done");
    await shot("clean-done");
    await dialog.getByRole("button", { name: "Close" }).click();
    await section.getByText("1 to look at").waitFor();
  });

  await check(`${label}: the main pane scrolls on its own while the nav stays put`, async () => {
    await page.goto(`${BASE}/server`);
    await page.getByRole("heading", { name: "Server", level: 1 }).waitFor();
    const main = page.getByRole("main");
    await main.evaluate((el) => el.scrollTo(0, 300));
    const m = await main.evaluate((el) => ({
      top: el.scrollTop, clientH: el.clientHeight, scrollH: el.scrollHeight,
      pageH: document.documentElement.scrollHeight, winY: window.scrollY, innerH: window.innerHeight,
      overflow: getComputedStyle(el).overflowY,
    }));
    expect(m.overflow === "auto", `main pane overflow ${m.overflow}`);
    expect(m.scrollH > m.clientH, "the Server screen is not taller than the pane");
    expect(m.top > 0, `the main pane did not scroll (scrollTop ${m.top})`);
    expect(m.pageH <= m.innerH + 1, `the document scrolls too (scrollHeight ${m.pageH} > ${m.innerH})`);
    expect(m.winY === 0, `the window scrolled (scrollY ${m.winY})`);
    if (label === "chromium-desktop") {
      const side = page.getByRole("complementary", { name: "Sections" });
      const sb = await side.boundingBox();
      expect(sb && Math.abs(sb.y) <= 1 && Math.abs(sb.height - m.innerH) <= 1, `sidebar box ${JSON.stringify(sb)}`);
    } else {
      const nav = page.getByRole("navigation", { name: "Sections" });
      const nb = await nav.boundingBox();
      expect(nb && Math.abs(nb.y + nb.height - m.innerH) <= 1, `bottom nav box ${JSON.stringify(nb)}`);
    }
    // a route change starts the new screen at the top of the pane
    await page.getByRole("link", { name: /^Activity/ }).click();
    await page.getByRole("heading", { name: "Activity", level: 1 }).waitFor();
    expect((await main.evaluate((el) => el.scrollTop)) === 0, "the new screen kept the old scroll position");
  });

  // Server-wide state (it writes the daemon's server.env): one browser, so the two browsers
  // running side by side never see each other's change. Chromium, where the axe scans run.
  if (label === "chromium-desktop") await check(`${label}: the setup checklist reads the real settings, with commands to copy`, async () => {
    const list = page.getByRole("list", { name: "Server setup" });
    const item = (title) => list.getByRole("listitem").filter({ has: page.getByText(title, { exact: true }) });
    const head = page.getByRole("button", { name: /^Setup/ });
    await page.goto(`${BASE}/server`);
    await head.waitFor();
    // the numbers come first; Setup is one closed row under them
    const order = await page.evaluate(() => {
      const box = document.querySelector("#box")?.getBoundingClientRect().top ?? 0;
      const setup = document.querySelector(".setup-acc")?.getBoundingClientRect().top ?? 0;
      return setup > box;
    });
    expect(order, "Setup sits above the machine's numbers");
    // this test daemon has no domain, no sign-in providers, no backups, no GitHub App, and
    // verified emails only is off: of what is recommended, those two are missing
    await head.filter({ hasText: "2 recommended" }).waitFor();
    expect((await head.getAttribute("aria-expanded")) === "false", "Setup starts open");
    expect(!(await list.isVisible()), "a closed Setup shows its rows");
    await page.evaluate(() => {
      window.__heightTransitions = [];
      document.addEventListener("transitionrun", (e) => {
        if (e.propertyName === "grid-template-rows") window.__heightTransitions.push(e.target.id);
      }, true);
    });
    await head.click();
    await list.waitFor();
    await page.waitForFunction(() => window.__heightTransitions.includes("setup-panel"));
    // the tags: recommended, recommended with a condition, and none for the optional rows
    await item("Backups").getByText("Recommended", { exact: true }).waitFor();
    await item("Verified emails only").getByText("Recommended", { exact: true }).waitFor();
    await item("Send emails (SMTP)").getByText("Recommended if you use verified emails").waitFor();
    expect((await item("HTTPS domain").getByText(/^Recommended/).count()) === 0, "an optional row is tagged recommended");
    // a row is one line: its title and a short state; the command is behind a tap
    await item("GitHub sign-in").getByText("Not set").waitFor();
    expect(!(await item("GitHub sign-in").getByText("GITHUB_CLIENT_ID").first().isVisible()), "a closed row shows its command");
    const githubRow = item("GitHub sign-in");
    const githubButton = githubRow.getByRole("button", { expanded: false });
    const moreId = await githubButton.getAttribute("aria-controls");
    await githubButton.click();
    await githubRow.getByText("sudo crabployd auth set GITHUB_CLIENT_ID=<client id>").waitFor();
    // what GitHub's form asks for is there to copy: this server's own callback URL
    await githubRow.getByText(/\/auth\/oidc\/github\/callback$/).waitFor();
    await githubRow.getByRole("button", { name: "Copy the address" }).waitFor();
    await page.waitForFunction((id) => window.__heightTransitions.includes(id), moreId);
    await item("Backups").getByRole("button", { expanded: false }).click();
    await item("Backups").getByText("crabploy backup init").waitFor();
    await item("GitHub sign-in").getByRole("button", { name: /^Copy the command/ }).click();
    // Copied, or (without clipboard access) the command selected to copy by hand
    await page.waitForFunction(() => document.body.innerText.includes("Copied") || String(window.getSelection()).includes("GITHUB_CLIENT_ID"));
    await axe(page, "server setup");
    await item("GitHub sign-in").scrollIntoViewIfNeeded();
    await shot("setup-open");
    // set GitHub sign-in in server.env, as `crabployd auth set` does: Check again reads it; it is
    // optional, so the recommended count does not move
    serverEnv("GITHUB_CLIENT_ID=Ov23test\\nGITHUB_CLIENT_SECRET=test-secret\\n");
    try {
      await page.getByRole("button", { name: "Check again" }).click();
      // "Done:" exactly: plain "Done" also matches the "Not done:" the row says before the check
      await item("GitHub sign-in").getByText("Done:", { exact: true }).waitFor();
      expect((await item("GitHub sign-in").getByRole("button", { name: /^Copy/ }).count()) === 0, "a done row still offers its command");
      await head.filter({ hasText: "2 recommended" }).waitFor();
      await axe(page, "server setup, one done");
    } finally {
      serverEnv(null);
    }
    await page.getByRole("button", { name: "Check again" }).click();
    await item("GitHub sign-in").getByText("Not set").waitFor();
    // closing it hides the rows again
    await head.click();
    await list.waitFor({ state: "hidden" });
    await page.waitForFunction(() => window.__heightTransitions.filter((id) => id === "setup-panel").length >= 2);
    // no reminder on the Apps list
    await page.goto(`${BASE}/`);
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    expect((await page.getByText(/set up|recommended/).count()) === 0, "a setup reminder on the Apps list");
    // a Developer is refused, by the API too
    const dev = await apiAs(await login(DEV), "GET", "server/setup");
    expect(dev.status === 403, `a Developer got ${dev.status}`);
  });

  // 320px only: the dashboard has no breakpoint under 900px, so a narrower screen is strictly
  // harder, and every scan already measures the real phone width (393px)
  for (const width of [320]) await check(`${label}: long names, hosts and emails fit a ${width}px screen`, async () => {
    // the worst real shapes (a Backblaze bucket host, long app names and domains, long emails,
    // many apps), answered in place of the server's own data; the screens are the real ones
    const narrow = await s.browser.newContext({ ...opts, viewport: { width, height: 844 } });
    await standInClean(narrow);
    const p = await narrow.newPage();
    const now = new Date().toISOString();
    const long = (i) => `customer-portal-backend-${i}-production-eu-west`;
    const apps = Array.from({ length: 14 }, (_, i) => ({
      name: long(i),
      kind: "app",
      protected: false,
      domain: `${long(i)}.apps.internal-tools.example-company.com`,
      deploy_id: `d_${i}`,
      image: `registry.example-company.com/platform/${long(i)}:sha-4f9c2e81d7a3b6`,
      health: i === 0 ? "unhealthy" : "healthy",
      since: now,
      deployed_by: "very.long.first.name.last.name@engineering.example-company.com",
    }));
    await p.route("**/v1/status", (r) => r.fulfill({ json: { apps } }));
    await p.route("**/v1/apps/*/deploys", (r) =>
      r.fulfill({
        json: {
          deploys: [{ deploy_id: "d_0", image: apps[0].image, status: "live", created_at: now, live_since: now, created_by: apps[0].deployed_by }],
        },
      }),
    );
    await p.route("**/v1/backups", (r) =>
      r.fulfill({
        json: {
          configured: true,
          config: { endpoint: "https://s3.us-west-004.backblazeb2.com", bucket: "example-backups-with-a-much-longer-bucket-name", recipients: ["age1x"], interval_hours: 24 },
          objects: [],
          last_ok: Math.floor(Date.now() / 1000) - 5 * 3600,
          last_error: null,
          next_at: Math.floor(Date.now() / 1000) + 19 * 3600,
        },
      }),
    );
    await p.route("**/v1/users", (r) =>
      r.request().method() === "GET"
        ? r.fulfill({
            json: {
              users: [
                { user: OWNER, role: "owner", created_at: now, last_login: now, email: OWNER, google: false, github: false, password: true },
                { user: "very.long.first.name.last.name@engineering.example-company.com", role: "admin", created_at: now, email: "very.long.first.name.last.name@engineering.example-company.com", google: true, github: true, password: false },
              ],
            },
          })
        : r.continue(),
    );
    await signIn(p, OWNER);
    for (const [path, name, ready] of [
      ["/", "apps", () => p.getByRole("link", { name: new RegExp(`^${long(13)} `) }).waitFor()],
      [`/apps/${long(0)}`, "app page", () => p.getByRole("heading", { name: long(0), level: 1 }).waitFor()],
      ["/server", "server", () => p.getByText("example-backups-with-a-much-longer-bucket-name").waitFor()],
      ["/people", "people", () => p.getByText("very.long.first.name.last.name@engineering.example-company.com").first().waitFor()],
    ]) {
      await p.goto(`${BASE}${path}`);
      await ready();
      await layout(p, `${name} with long data`);
      if (SHOTS) await p.screenshot({ path: `${SHOTS}/${label}-${width}-long-${name.replace(" ", "-")}.png`, fullPage: true, caret: "initial" });
    }
    // a sheet titled with the long email
    await p.getByRole("button", { name: /^Manage very\.long\.first/ }).click();
    await p.getByRole("dialog").waitFor();
    await layout(p, "manage sheet with a long email");
    if (SHOTS) await p.screenshot({ path: `${SHOTS}/${label}-${width}-long-manage-sheet.png`, caret: "initial" });
    await p.keyboard.press("Escape");
    await p.getByRole("dialog").waitFor({ state: "detached" });
    // the Backups section on its own, for the record
    if (SHOTS) {
      await p.goto(`${BASE}/server`);
      await p.getByText("example-backups-with-a-much-longer-bucket-name").waitFor();
      await p.locator("section", { has: p.getByRole("heading", { name: "Backups" }) }).screenshot({ path: `${SHOTS}/${label}-${width}-long-backups.png`, caret: "initial" });
    }
    await narrow.close();
  });

  await check(`${label}: no console errors or CSP violations`, async () => {
    expect(s.problems.length === 0, s.problems.join("\n"));
  });
  await s.browser.close();
}

await Promise.all(
  [
    [webkit, phone, "webkit-iphone", "ios"],
    [chromium, desktop, "chromium-desktop", "desk"],
  ]
    .filter(([, , label]) => !BROWSER || label.startsWith(BROWSER))
    .map(runBrowser),
);

// Previews need a sign-in (ADR 0043), the whole hop in a real browser at phone size: the preview
// sends a signed-out browser to the dashboard, the person signs in, and lands back on the
// preview. Chromium maps every *.test name to this machine so the hosts are real hosts.
if (!BROWSER || BROWSER === "chromium") await check("a preview needs a sign-in, and a sign-in opens it", async () => {
  const port = new URL(PROXY).port;
  const preview = `http://pr-9.hop.test:${port}`;
  const dash = `http://deploy.test:${port}`;
  // a script gets 401, never a page or a redirect
  expect((await hit("pr-9.hop.test", "/")) === 401, "a script without a sign-in is let in");
  const browser = await chromium.launch({ args: ["--host-resolver-rules=MAP *.test 127.0.0.1"] });
  const { defaultBrowserType: _, ...iphone } = devices["iPhone 15"];
  const context = await browser.newContext(iphone);
  await standInClean(context);
  const p = await context.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(e.message));
  await p.goto(`${preview}/up?x=1`);
  // signed out: the dashboard's sign-in, on the dashboard's own host
  await p.getByLabel("Email").waitFor();
  expect(new URL(p.url()).host === `deploy.test:${port}`, `sign-in at ${p.url()}`);
  await layout(p, "preview sign-in");
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/preview-signin.png`, caret: "initial" });
  await p.getByLabel("Email").fill(OWNER);
  await p.getByLabel("Password").fill(PASSWORD);
  await p.getByRole("button", { name: "Sign in" }).click();
  // back on the preview, at the path it asked for, with the app's own answer
  await p.waitForURL(`${preview}/up?x=1`);
  const body = await p.locator("body").innerText();
  expect(!/sign-in|Sign in/.test(body), `still at a sign-in: ${body.slice(0, 80)}`);
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/preview-open.png`, caret: "initial" });
  // the next visit goes straight in (the cookie); the app never sees it
  const r = await p.goto(`${preview}/up`);
  expect(r.status() === 200 && new URL(p.url()).host === `pr-9.hop.test:${port}`, `second visit: ${r.status()} ${p.url()}`);
  // the app's Previews tab says so, on the phone
  await p.goto(`${dash}/apps/hop/previews`);
  await p.getByTestId("preview-access").getByText(/Access: Sign-in required/).waitFor();
  await axe(p, "previews: sign-in required");
  if (SHOTS) await p.screenshot({ path: `${SHOTS}/previews-sign-in-required.png`, caret: "initial" });
  expect(errors.length === 0, errors.join("\n"));
  await browser.close();
});

// Reduced motion: the sheet opens with no transition.
if (!BROWSER || BROWSER === "chromium") await check("reduced motion: the sheet opens without animation", async () => {
  const s = await session(chromium, { ...desktop, reducedMotion: "reduce" }, "reduced");
  await signIn(s.page, OWNER);
  await s.page.goto(BASE + "/apps/shop-desk");
  await s.page.getByRole("button", { name: "Restart" }).click();
  const d = s.page.locator(".sheet");
  await d.waitFor();
  const t = await d.evaluate((el) => getComputedStyle(el).transitionDuration);
  expect(t.split(",").every((x) => parseFloat(x) === 0), `transition ${t}`);
  await s.browser.close();
});

// Reduced motion: the Setup accordions open with no height transition either.
if (!BROWSER || BROWSER === "chromium") await check("reduced motion: setup accordions open without animation", async () => {
  const s = await session(chromium, { ...desktop, reducedMotion: "reduce" }, "reduced-setup");
  await signIn(s.page, OWNER);
  await s.page.goto(BASE + "/server");
  const head = s.page.getByRole("button", { name: /^Setup/ });
  await head.waitFor();
  await head.click();
  const list = s.page.getByRole("list", { name: "Server setup" });
  await list.waitFor();
  const panelDur = await s.page.evaluate((id) => getComputedStyle(document.getElementById(id)).transitionDuration, await head.getAttribute("aria-controls"));
  expect(panelDur.split(",").every((x) => parseFloat(x) === 0), `Setup transition ${panelDur}`);
  const row = list.getByRole("listitem").filter({ has: s.page.getByText("GitHub sign-in", { exact: true }) });
  const btn = row.getByRole("button", { expanded: false });
  const moreId = await btn.getAttribute("aria-controls");
  await btn.click();
  await row.getByText(/GITHUB_CLIENT_ID/).waitFor();
  const moreDur = await s.page.evaluate((id) => getComputedStyle(document.getElementById(id)).transitionDuration, moreId);
  expect(moreDur.split(",").every((x) => parseFloat(x) === 0), `row transition ${moreDur}`);
  await s.browser.close();
});

// A sheet on desktop slides up from the same centre it rests at: sampled every frame while it
// opens and closes, its horizontal centre never moves (it once came in shifted and snapped).
if (!BROWSER || BROWSER === "chromium") await check("desktop: a sheet opens and closes on the same centre", async () => {
  const s = await session(chromium, desktop, "sheet-centre");
  await signIn(s.page, OWNER);
  await s.page.goto(BASE + "/apps/shop-desk");
  await s.page.getByRole("heading", { name: "Deploy history" }).waitFor();
  const sample = () =>
    s.page.evaluate(
      () =>
        new Promise((done) => {
          const xs = [];
          const t0 = performance.now();
          const tick = () => {
            const el = document.querySelector(".sheet");
            if (el) {
              const r = el.getBoundingClientRect();
              if (r.width > 0) xs.push(r.left + r.width / 2);
            }
            if (performance.now() - t0 < 900) requestAnimationFrame(tick);
            else done(xs);
          };
          requestAnimationFrame(tick);
        }),
    );
  const opening = sample();
  await s.page.getByRole("button", { name: "Restart" }).click();
  const open = await opening;
  await s.page.locator(".sheet").waitFor();
  const rest = await s.page.locator(".sheet").evaluate((el) => {
    const r = el.getBoundingClientRect();
    return r.left + r.width / 2;
  });
  const closing = sample();
  await s.page.keyboard.press("Escape");
  const close = await closing;
  const frames = [...open, ...close];
  expect(open.length > 3, `only ${open.length} frames of the sheet opening were seen`);
  const off = frames.filter((x) => Math.abs(x - rest) > 1);
  expect(off.length === 0, `the sheet moved sideways while animating: centre at rest ${rest.toFixed(1)}px, in frames ${[...new Set(off.map((x) => x.toFixed(1)))].slice(0, 5).join(", ")}px`);
  const vw = await s.page.evaluate(() => document.documentElement.clientWidth);
  expect(Math.abs(rest - vw / 2) <= 1, `the sheet rests at ${rest.toFixed(1)}px, not the centre ${vw / 2}px`);
  await s.browser.close();
});

if (skipped) console.log(`\n${skipped} skipped (--only)`);
console.log(failures ? `\n${failures} failed` : "\nall passed");
process.exit(failures ? 1 : 0);
