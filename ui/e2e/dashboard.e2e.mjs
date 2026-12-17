// The dashboard in real browsers against a real daemon: run through scripts/dashboard-e2e.sh,
// which starts the daemon in the Linux test container and deploys, for each browser, `shop-<b>`
// (v1, v2, then a v3 that never goes live) and `scratch-<b>`, so neither browser sees what the
// other changed. Chromium on a desktop and WebKit as an iPhone with touch.
// No fixed sleeps: every wait is on something the page shows.
import { chromium, devices, webkit } from "playwright";
import { mkdirSync } from "node:fs";
import { request } from "node:http";

const BASE = process.env.CRABPLOY_E2E_BASE;
const PROXY = process.env.CRABPLOY_E2E_PROXY;
const PASSWORD = process.env.CRABPLOY_E2E_PASSWORD;
const SHOTS = process.env.CRABPLOY_E2E_SHOTS || "/tmp/crabploy-dash-shots";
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
    if (m.text().startsWith("CSP ") && m.text().includes("web-inspector://")) return;
    problems.push(`console: ${m.text()} (${m.location().url})`);
  });
  page.on("pageerror", (e) => problems.push(`page error: ${e.message}`));
  return { browser, context, page, problems, label };
}

async function signIn(page, user) {
  await page.goto(BASE + "/");
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in" }).click();
  await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
}

async function signOut(page) {
  await page.goto(BASE + "/");
  await page.getByRole("button", { name: "Sign out" }).first().click();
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
  const row = (name) => page.getByRole("link", { name: new RegExp(`^${name}\\b`) });
  const s = await session(browserType, opts, label);
  const { page, context } = s;
  // caret: "initial" so the screenshot does not insert its own caret-hiding style (a CSP report)
  const shot = (n) => page.screenshot({ path: `${SHOTS}/${label}-${n}.png`, fullPage: false, caret: "initial" });

  await check(`${label}: the page is served with a strict CSP`, async () => {
    const r = await page.goto(BASE + "/");
    const csp = r.headers()["content-security-policy"] || "";
    expect(csp.includes("script-src 'self'") && !csp.includes("unsafe"), `CSP: ${csp}`);
  });

  await check(`${label}: a Developer signs in, sees the apps and what needs them`, async () => {
    await signIn(page, "dev");
    await row(shop).waitFor();
    await page.getByText(/\d+ apps? needs? you/).waitFor();
    const cookies = await context.cookies();
    const c = cookies.find((x) => x.name === "crabploy_session");
    expect(c && c.httpOnly && c.sameSite === "Strict", `cookie flags: ${JSON.stringify(c)}`);
    expect(!(await page.evaluate(() => document.cookie)).includes("crabploy_session"), "page scripts can read the session");
    await shot("apps");
  });

  await check(`${label}: the failed deploy says what Crabploy knows and quotes the app verbatim`, async () => {
    await row(shop).click();
    await page.getByText(/didn't go live/).waitFor();
    await page.getByText("The previous version kept serving.", { exact: false }).waitFor();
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

  await check(`${label}: the Owner rolls back from the history, with a confirm sheet`, async () => {
    await signOut(page);
    await signIn(page, "carlo");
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

  await check(`${label}: no console errors or CSP violations`, async () => {
    expect(s.problems.length === 0, s.problems.join("\n"));
  });
  await s.browser.close();
}

// Reduced motion: the sheet opens with no transition.
await check("reduced motion: the sheet opens without animation", async () => {
  const s = await session(chromium, { ...desktop, reducedMotion: "reduce" }, "reduced");
  await signIn(s.page, "carlo");
  await s.page.goto(BASE + "/apps/shop-desk");
  await s.page.getByRole("button", { name: "Restart" }).click();
  const d = s.page.locator(".sheet");
  await d.waitFor();
  const t = await d.evaluate((el) => getComputedStyle(el).transitionDuration);
  expect(t.split(",").every((x) => parseFloat(x) === 0), `transition ${t}`);
  await s.browser.close();
});

console.log(failures ? `\n${failures} failed` : "\nall passed");
process.exit(failures ? 1 : 0);
