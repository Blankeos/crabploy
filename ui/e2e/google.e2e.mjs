// "Continue with Google" in real browsers against the real daemon and a fake provider
// (e2e/fake-oidc.mjs): run through scripts/dashboard-google-e2e.sh. An invited email signs in and
// lands on the apps; a Google account nobody invited is sent back to the sign-in screen with a
// fixed message. No fixed sleeps.
import { chromium, devices, webkit } from "playwright";

const BASE = process.env.CRABPLOY_E2E_BASE;
const ISSUER = process.env.CRABPLOY_E2E_ISSUER;
const SHOTS = process.env.CRABPLOY_E2E_SHOTS || "/tmp/crabploy-dash-shots";
if (!BASE || !ISSUER) throw new Error("run me through scripts/dashboard-google-e2e.sh");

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
const as = (p) => fetch(`${ISSUER}/_as`, { method: "POST", body: JSON.stringify(p) });

for (const [type, opts, label] of [
  [webkit, devices["iPhone 15"], "webkit-iphone"],
  [chromium, { viewport: { width: 1280, height: 860 } }, "chromium-desktop"],
]) {
  const browser = await type.launch();
  const context = await browser.newContext(opts);
  const page = await context.newPage();
  await check(`${label}: an invited Google account signs in to the dashboard`, async () => {
    await as({ sub: "g-mia", email: "mia@example.com" });
    await page.goto(BASE + "/");
    await page.screenshot({ path: `${SHOTS}/${label}-signin-google.png`, caret: "initial" });
    await page.getByRole("link", { name: "Continue with Google" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    const me = await page.evaluate(() => fetch("/v1/me").then((r) => r.json()));
    if (me.user !== "mia@example.com") throw new Error(`signed in as ${JSON.stringify(me)}`);
    const c = (await context.cookies()).find((x) => x.name === "crabploy_session");
    if (!c?.httpOnly || c.sameSite !== "Strict") throw new Error(`cookie ${JSON.stringify(c)}`);
  });
  await check(`${label}: a Google account nobody invited is turned away, signed out`, async () => {
    await page.getByRole("button", { name: "Sign out" }).first().click();
    await page.getByRole("button", { name: "Sign in" }).waitFor();
    await as({ sub: "g-x", email: "stranger@example.com" });
    await page.getByRole("link", { name: "Continue with Google" }).click();
    await page
      .getByText("That Google account has no access to this server")
      .waitFor({ timeout: 10000 })
      .catch(async (e) => {
        throw new Error(`${e.message.split("\n")[0]}; at ${page.url()} the page says: ${(await page.locator("main").innerText()).slice(0, 300)}`);
      });
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 401) throw new Error("signed in anyway");
  });
  await check(`${label}: a password sign-in and sign-out work through the proxy on a non-default port`, async () => {
    await page.goto(BASE + "/");
    await page.getByLabel("Email").fill("carlo@example.com");
    await page.getByLabel("Password").fill("a long enough password");
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    await page.getByRole("button", { name: "Sign out" }).first().click();
    await page.getByRole("button", { name: "Sign in" }).waitFor();
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 401) throw new Error("still signed in after Sign out");
  });
  await browser.close();
}
console.log(failures ? `\n${failures} failed` : "\nall passed");
process.exit(failures ? 1 : 0);
