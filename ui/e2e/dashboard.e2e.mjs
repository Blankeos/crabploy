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
const SHOTS = process.env.CRABPLOY_E2E_SHOTS || "/tmp/crabploy-dash-shots";
// The daemon's container, to change its server.env the way `crabployd auth set` would.
const CONTAINER = process.env.CRABPLOY_E2E_CONTAINER || "crabploy-dash-e2e";
const serverEnv = (text) =>
  execFileSync("docker", ["exec", CONTAINER, "sh", "-c", text === null ? "rm -f /tmp/dash-e2e/server.env" : `printf '${text}' > /tmp/dash-e2e/server.env`]);
if (!BASE || !PROXY || !PASSWORD) throw new Error("run me through scripts/dashboard-e2e.sh");
mkdirSync(SHOTS, { recursive: true });

let failures = 0;
async function check(name, fn) {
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

// Every screen is scanned with axe: no serious or critical WCAG 2.1 A/AA violation. The same
// scan checks the layout (below), so every screen and sheet that is scanned is measured too.
async function axe(page, screen) {
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  expect(
    bad.length === 0,
    `${screen}: ${bad.map((v) => `${v.id} (${v.impact}): ${v.nodes.slice(0, 3).map((n) => n.target.join(" ")).join(", ")}`).join("; ")}`,
  );
  await layout(page, screen);
}

// The layout on a phone: every visible text field, select and textarea is at least 16px (iOS
// Safari zooms the page into a smaller one when it gets focus), nothing makes the screen wider
// than the phone (a value or a button row running off the edge), focus rings are never cut off,
// and stacked blocks are never closer than the spacing scale allows (e2e/spacing.mjs).
async function layout(page, screen) {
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
    return { small, out };
  });
  expect(r.small.length === 0, `${screen}: form controls under 16px, iOS zooms into them: ${JSON.stringify(r.small)}`);
  expect(r.out.length === 0, `${screen}: past the screen's edge: ${r.out.slice(0, 5).join("; ")}`);
  const rings = await focusRingProblems(page, screen);
  expect(rings.length === 0, rings.slice(0, 5).join("; "));
  const gaps = await spacingProblems(page, screen);
  expect(gaps.length === 0, gaps.slice(0, 5).join("; "));
}

const expect = (cond, msg) => {
  if (!cond) throw new Error(msg);
};

async function session(browserType, opts, label) {
  const browser = await browserType.launch();
  const context = await browser.newContext(opts);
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
  return { browser, context, page, problems, label };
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

for (const [browserType, opts, label, b] of [
  [webkit, phone, "webkit-iphone", "ios"],
  [chromium, desktop, "chromium-desktop", "desk"],
]) {
  const shop = `shop-${b}`;
  const scratch = `scratch-${b}`;
  // an app's row (its name is followed by a space: "shop-ios Running ...", not "shop-ios--pr-7")
  const row = (name) => page.getByRole("link", { name: new RegExp(`^${name} `) });
  const s = await session(browserType, opts, label);
  const { page, context } = s;
  // caret: "initial" so the screenshot does not insert its own caret-hiding style (a CSP report)
  const shot = (n) => page.screenshot({ path: `${SHOTS}/${label}-${n}.png`, fullPage: false, caret: "initial" });

  await check(`${label}: the page is served with a strict CSP`, async () => {
    const r = await page.goto(BASE + "/");
    const csp = r.headers()["content-security-policy"] || "";
    expect(csp.includes("script-src 'self'") && !csp.includes("unsafe"), `CSP: ${csp}`);
  });

  await check(`${label}: the sign-in screen passes the accessibility scan`, async () => {
    await page.goto(BASE + "/");
    await page.getByLabel("Email").waitFor();
    await axe(page, "sign in");
  });

  await check(`${label}: a Developer signs in, sees the apps and what needs them`, async () => {
    await signIn(page, DEV);
    await row(shop).waitFor();
    await page.getByText(/\d+ apps? needs? you/).waitFor();
    const cookies = await context.cookies();
    const c = cookies.find((x) => x.name === "crabploy_session");
    expect(c && c.httpOnly && c.sameSite === "Strict", `cookie flags: ${JSON.stringify(c)}`);
    expect(!(await page.evaluate(() => document.cookie)).includes("crabploy_session"), "page scripts can read the session");
    await shot("apps");
  });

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
    await page.locator(".logline-s", { hasText: "db" }).first().waitFor();
    await axe(page, "multi-service logs");
    await shot("stack-logs");
    await pick.getByRole("button", { name: "db" }).click();
    // the switch clears the view first: web's lines go, then db's own come back
    await page.getByText(`web-ready-${b}`).waitFor({ state: "detached", timeout: 10000 });
    await page.getByText(`db-ready-${b}`).waitFor({ timeout: 20000 });
    expect((await page.getByText(`web-ready-${b}`).count()) === 0, "web's lines under db");
    // one service at a time: no service column
    expect((await page.locator(".logline-s").count()) === 0, "a service column with one service");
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
    await page.getByText("Your app said", { exact: false }).waitFor();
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
    const body = page.locator(".term-body");
    const geo = () =>
      body.evaluate((el) => ({ top: el.scrollTop, max: el.scrollHeight - el.clientHeight, page: window.scrollY, fits: document.documentElement.scrollHeight <= window.innerHeight + 1 }));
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
      const el = document.querySelector(".term-body");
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
      const el = document.querySelector(".term-body");
      return el.scrollHeight - el.clientHeight - el.scrollTop < 32;
    });
    expect((await geo()).page === 0, "the page scrolled");
  });

  await check(`${label}: a Developer sees env names, never values, not even in the network answer`, async () => {
    const answer = page.waitForResponse((r) => r.url().includes(`/v1/apps/${shop}/envs`) && r.request().method() === "GET");
    await page.goto(`${BASE}/apps/${shop}/env`);
    const json = await (await answer).json();
    expect(json.envs.length >= 2, `env names: ${JSON.stringify(json)}`);
    expect(json.envs.every((e) => !("value" in e)), `values in the answer: ${JSON.stringify(json)}`);
    expect(!JSON.stringify(json).includes("sk_test_"), "a secret in the answer");
    await page.getByText("Names only").waitFor();
    await page.getByText("STRIPE_KEY").waitFor();
    expect((await page.getByRole("button", { name: /^Reveal / }).count()) === 0, "a Reveal button for a Developer");
    expect(!(await page.content()).includes("sk_test_"), "a secret on the page");
    await axe(page, "env (developer)");
    await shot("env-developer");
  });

  await check(`${label}: a Developer is told a required name is missing, and who can add it`, async () => {
    await page.goto(`${BASE}/apps/${scratch}`);
    const banner = page.locator(".banner", { hasText: "Missing MAILER_KEY" });
    await banner.waitFor();
    await banner.getByText("Ask an Admin").waitFor();
    expect((await page.getByRole("button", { name: /^Add / }).count()) === 0, "an Add action for a Developer");
  });

  await check(`${label}: a Developer reads the activity feed, without where people signed in from`, async () => {
    const answer = page.waitForResponse((r) => r.url().includes("/v1/audit"));
    await page.goto(`${BASE}/activity`);
    const json = await (await answer).json();
    expect(json.entries.length > 0, "an empty feed");
    expect(json.entries.every((e) => !e.ip && !e.token_id), "IPs or token ids for a Developer");
    await page.getByText(new RegExp(`carlo@example\\.com deployed ${shop}`)).first().waitFor();
    await axe(page, "activity (developer)");
    await page.goto(`${BASE}/people`);
    await page.getByText("Your sessions only").waitFor();
    expect((await page.getByRole("button", { name: "Invite someone" }).count()) === 0, "a Developer may invite");
    await axe(page, "people (developer)");
  });

  await check(`${label}: the Owner rolls back from the history, with a confirm sheet`, async () => {
    await signOut(page);
    await signIn(page, OWNER);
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
    await page.getByRole("button", { name: "Apply" }).click();
    await dialog.getByRole("button", { name: "Restart and apply" }).click();
    await dialog.getByText("Done", { exact: true }).waitFor({ timeout: 60000 });
    await dialog.getByRole("button", { name: "Close" }).click();
    await page.getByText("Restart needed").waitFor({ state: "detached" });
    // the new value is the one stored
    const owner = await login(OWNER);
    const v = await apiAs(owner, "GET", `apps/${shop}/envs/STRIPE_KEY?target=production`);
    expect(v.json.value === `sk_test_${b}_2`, `stored: ${v.text}`);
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
    const banner = page.locator(".banner", { hasText: "Missing SENTRY_DSN" });
    await banner.getByText("pr-7 runs without it").waitFor();
    expect((await page.getByText("Missing DATABASE_URL").count()) === 0, "a name with a preview value is called missing");
    // the pills fade to their new colors: scan once nothing is moving
    await page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
    await axe(page, "env preview (missing required name)");
    await shot("missing-env-preview");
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
    const first = (await dialog.locator(".secret-value .mono").textContent()).trim();
    await dialog.getByRole("button", { name: "Done" }).click();
    expect((await apiAs(first, "GET", "whoami")).status === 200, "the new key does not work");
    await page.getByRole("button", { name: `Roll ${keyLabel}` }).click();
    await dialog.getByRole("button", { name: "Roll key" }).click();
    const second = (await dialog.locator(".secret-value .mono").textContent()).trim();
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
    await page.getByText(new RegExp(`carlo@example\\.com rolled back ${shop}`)).first().waitFor();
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
    // the crosshair answers the keyboard
    await cpu.focus();
    await page.keyboard.press("ArrowLeft");
    await page.locator(".spark-tip").first().waitFor();
    await axe(page, "server");
    await shot("server");
    // the Apps list carries each app's memory (its CPU line, one point per 30 minutes, needs an
    // hour of samples before it is a line)
    await page.goto(`${BASE}/`);
    await row(shop).locator(".row-usage").getByText(/^\d+(\.\d)? (KB|MB)$/).waitFor();
    await axe(page, "apps with usage");
  });

  await check(`${label}: the setup checklist reads the real settings, with commands to copy`, async () => {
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
    await head.click();
    await list.waitFor();
    // the tags: recommended, recommended with a condition, and none for the optional rows
    await item("Backups").getByText("Recommended", { exact: true }).waitFor();
    await item("Verified emails only").getByText("Recommended", { exact: true }).waitFor();
    await item("Email").getByText("Recommended if you use verified emails").waitFor();
    expect((await item("HTTPS domain").getByText(/^Recommended/).count()) === 0, "an optional row is tagged recommended");
    // a row is one line: its title and a short state; the command is behind a tap
    await item("GitHub sign-in").getByText("Not set").waitFor();
    expect((await item("GitHub sign-in").getByText("GITHUB_CLIENT_ID").count()) === 0, "a closed row shows its command");
    await item("GitHub sign-in").getByRole("button", { expanded: false }).click();
    await item("GitHub sign-in").getByText("sudo crabployd auth set GITHUB_CLIENT_ID=<client id>").waitFor();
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
    // no reminder on the Apps list
    await page.goto(`${BASE}/`);
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    expect((await page.getByText(/set up|recommended/).count()) === 0, "a setup reminder on the Apps list");
    // a Developer is refused, by the API too
    const dev = await apiAs(await login(DEV), "GET", "server/setup");
    expect(dev.status === 403, `a Developer got ${dev.status}`);
  });

  await check(`${label}: an old /dashboard/ link signs in and lands on the apps`, async () => {
    const fresh = await s.browser.newContext(opts);
    const p = await fresh.newPage();
    await p.goto(`${BASE}/dashboard/`);
    // a focused field: its text is 16px, so iOS keeps the page at its size (no zoom-in)
    await p.getByLabel("Email").focus();
    await layout(p, "sign-in with a focused field");
    await p.screenshot({ path: `${SHOTS}/${label}-focused-input.png`, caret: "initial" });
    await p.getByLabel("Email").fill(OWNER);
    await p.getByLabel("Password").fill(PASSWORD);
    await p.getByRole("button", { name: "Sign in" }).click();
    await p.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    expect(new URL(p.url()).pathname === "/", `ended on ${p.url()}`);
    await fresh.close();
  });

  for (const width of [390, 320]) await check(`${label}: long names, hosts and emails fit a ${width}px screen`, async () => {
    // the worst real shapes (a Backblaze bucket host, long app names and domains, long emails,
    // many apps), answered in place of the server's own data; the screens are the real ones
    const narrow = await s.browser.newContext({ ...opts, viewport: { width, height: 844 } });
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
      await p.screenshot({ path: `${SHOTS}/${label}-${width}-long-${name.replace(" ", "-")}.png`, fullPage: true, caret: "initial" });
    }
    // a sheet titled with the long email
    await p.getByRole("button", { name: /^Manage very\.long\.first/ }).click();
    await p.getByRole("dialog").waitFor();
    await layout(p, "manage sheet with a long email");
    await p.screenshot({ path: `${SHOTS}/${label}-${width}-long-manage-sheet.png`, caret: "initial" });
    await p.keyboard.press("Escape");
    await p.getByRole("dialog").waitFor({ state: "detached" });
    // the Backups section on its own, for the record
    await p.goto(`${BASE}/server`);
    await p.getByText("example-backups-with-a-much-longer-bucket-name").waitFor();
    await p.locator("section", { has: p.getByRole("heading", { name: "Backups" }) }).screenshot({ path: `${SHOTS}/${label}-${width}-long-backups.png`, caret: "initial" });
    await narrow.close();
  });

  await check(`${label}: no console errors or CSP violations`, async () => {
    expect(s.problems.length === 0, s.problems.join("\n"));
  });
  await s.browser.close();
}

// Previews need a sign-in (ADR 0043), the whole hop in a real browser at phone size: the preview
// sends a signed-out browser to the dashboard, the person signs in, and lands back on the
// preview. Chromium maps every *.test name to this machine so the hosts are real hosts.
await check("a preview needs a sign-in, and a sign-in opens it", async () => {
  const port = new URL(PROXY).port;
  const preview = `http://pr-9.hop.test:${port}`;
  const dash = `http://deploy.test:${port}`;
  // a script gets 401, never a page or a redirect
  expect((await hit("pr-9.hop.test", "/")) === 401, "a script without a sign-in is let in");
  const browser = await chromium.launch({ args: ["--host-resolver-rules=MAP *.test 127.0.0.1"] });
  const { defaultBrowserType: _, ...iphone } = devices["iPhone 15"];
  const context = await browser.newContext(iphone);
  const p = await context.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(e.message));
  await p.goto(`${preview}/up?x=1`);
  // signed out: the dashboard's sign-in, on the dashboard's own host
  await p.getByLabel("Email").waitFor();
  expect(new URL(p.url()).host === `deploy.test:${port}`, `sign-in at ${p.url()}`);
  await layout(p, "preview sign-in");
  await p.screenshot({ path: `${SHOTS}/preview-signin.png`, caret: "initial" });
  await p.getByLabel("Email").fill(OWNER);
  await p.getByLabel("Password").fill(PASSWORD);
  await p.getByRole("button", { name: "Sign in" }).click();
  // back on the preview, at the path it asked for, with the app's own answer
  await p.waitForURL(`${preview}/up?x=1`);
  const body = await p.locator("body").innerText();
  expect(!/sign-in|Sign in/.test(body), `still at a sign-in: ${body.slice(0, 80)}`);
  await p.screenshot({ path: `${SHOTS}/preview-open.png`, caret: "initial" });
  // the next visit goes straight in (the cookie); the app never sees it
  const r = await p.goto(`${preview}/up`);
  expect(r.status() === 200 && new URL(p.url()).host === `pr-9.hop.test:${port}`, `second visit: ${r.status()} ${p.url()}`);
  // the app's Previews tab says so, on the phone
  await p.goto(`${dash}/apps/hop/previews`);
  await p.getByTestId("preview-access").getByText(/Access: Sign-in required/).waitFor();
  await axe(p, "previews: sign-in required");
  await p.screenshot({ path: `${SHOTS}/previews-sign-in-required.png`, caret: "initial" });
  expect(errors.length === 0, errors.join("\n"));
  await browser.close();
});

// Reduced motion: the sheet opens with no transition.
await check("reduced motion: the sheet opens without animation", async () => {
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

// A sheet on desktop slides up from the same centre it rests at: sampled every frame while it
// opens and closes, its horizontal centre never moves (it once came in shifted and snapped).
await check("desktop: a sheet opens and closes on the same centre", async () => {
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

console.log(failures ? `\n${failures} failed` : "\nall passed");
process.exit(failures ? 1 : 0);
