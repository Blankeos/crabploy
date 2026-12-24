// "Continue with Google" and "Continue with GitHub" in real browsers against the real daemon and
// a fake provider that plays both (e2e/fake-oidc.mjs): run through scripts/dashboard-google-e2e.sh.
// An invited email signs in and lands on the apps; an account nobody invited is sent back to the
// sign-in screen with a fixed message. The sign-in screen with both buttons passes the
// accessibility scan. Then `crabploy login --google` and `--github` with the real CLI, pressing the
// button on the approval page: only a real browser fills in the headers the server checks there.
// No fixed sleeps.
import { spawn } from "node:child_process";
import AxeBuilder from "@axe-core/playwright";
import { chromium, devices, webkit } from "playwright";
import { focusRingProblems } from "./rings.mjs";

const BASE = process.env.CRABPLOY_E2E_BASE;
const ISSUER = process.env.CRABPLOY_E2E_ISSUER;
const CLI = process.env.CRABPLOY_E2E_CLI;
const CLI_CONFIG = process.env.CRABPLOY_E2E_CLI_CONFIG;
const SHOTS = process.env.CRABPLOY_E2E_SHOTS || "/tmp/crabploy-dash-shots";
if (!BASE || !ISSUER || !CLI || !CLI_CONFIG) throw new Error("run me through scripts/dashboard-google-e2e.sh");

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
const signOut = async (page) => {
  await page.goto(BASE + "/");
  await page.getByRole("button", { name: "Your account" }).click();
  await page.getByRole("button", { name: "Sign out of this device" }).click();
};
const scan = async (page, what) => {
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  if (bad.length) throw new Error(`${what}: ${bad.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`).join("; ")}`);
  // every visible field is 16px or more (iOS zooms into a smaller one), nothing wider than the screen
  const small = await page.evaluate(() =>
    [...document.querySelectorAll("input, select, textarea")]
      .filter((el) => el.getClientRects().length > 0 && !el.classList.contains("sr-only") && !["checkbox", "radio", "hidden"].includes(el.type))
      .filter((el) => parseFloat(getComputedStyle(el).fontSize) < 16)
      .map((el) => el.id || el.name),
  );
  if (small.length) throw new Error(`${what}: fields under 16px: ${small.join(", ")}`);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  if (wide > 1) throw new Error(`${what}: ${wide}px wider than the screen`);
  const rings = await focusRingProblems(page, what);
  if (rings.length) throw new Error(rings.slice(0, 5).join("; "));
};
const api = async (method, path, token, body) => {
  const r = await fetch(`${BASE}/v1/${path}`, {
    method,
    headers: { "content-type": "application/json", ...(token ? { authorization: `Bearer ${token}` } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { status: r.status, json: await r.json().catch(() => ({})) };
};
const as = (p) => fetch(`${ISSUER}/_as`, { method: "POST", body: JSON.stringify(p) });
const asGithub = (p) => fetch(`${ISSUER}/_as_github`, { method: "POST", body: JSON.stringify(p) });
const turnedTo = async (page, text) =>
  page
    .getByText(text)
    .waitFor({ timeout: 10000 })
    .catch(async (e) => {
      throw new Error(`${e.message.split("\n")[0]}; at ${page.url()} the page says: ${(await page.locator("main").innerText()).slice(0, 300)}`);
    });

// `crabploy login` as a person runs it: `url` is the link it prints, `done` how it ended.
function cliLogin(flag, configDir) {
  const child = spawn(CLI, ["login", BASE, flag, "--no-browser", "--json"], {
    env: { PATH: process.env.PATH, CRABPLOY_CONFIG_DIR: configDir, HOSTNAME: "e2e-laptop" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "";
  let err = "";
  child.stdout.on("data", (d) => (out += d));
  const done = new Promise((resolve) => child.on("close", (code) => resolve({ code, out, err })));
  const url = new Promise((resolve, reject) => {
    child.stderr.on("data", (d) => {
      err += d;
      const m = err.match(/(http\S+\/login\/device\?code=\S+)\s/);
      if (m) resolve(m[1]);
    });
    child.on("error", reject);
    child.on("close", () => reject(new Error(`the CLI ended without a link: ${out}${err}`)));
  });
  return { url, done, stop: () => child.kill() };
}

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
    await signOut(page);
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
  await check(`${label}: the sign-in screen offers Google and GitHub and passes the accessibility scan`, async () => {
    await page.goto(BASE + "/");
    await page.getByRole("link", { name: "Continue with GitHub" }).waitFor();
    await page.getByRole("link", { name: "Continue with Google" }).waitFor();
    await page.screenshot({ path: `${SHOTS}/${label}-signin-providers.png`, caret: "initial" });
    const rings = await focusRingProblems(page, "sign in");
    if (rings.length) throw new Error(rings.slice(0, 5).join("; "));
    const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
    const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
    if (bad.length) throw new Error(bad.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`).join("; "));
  });
  await check(`${label}: an invited GitHub account signs in to the dashboard`, async () => {
    await asGithub({ id: 5, email: "gus@example.com" });
    await page.getByRole("link", { name: "Continue with GitHub" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    const me = await page.evaluate(() => fetch("/v1/me").then((r) => r.json()));
    if (me.user !== "gus@example.com") throw new Error(`signed in as ${JSON.stringify(me)}`);
  });
  await check(`${label}: a GitHub account nobody invited is turned away, signed out`, async () => {
    await signOut(page);
    await page.getByRole("button", { name: "Sign in" }).waitFor();
    await asGithub({ id: 99, email: "stranger@example.com" });
    await page.getByRole("link", { name: "Continue with GitHub" }).click();
    await turnedTo(page, "That GitHub account has no access to this server");
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 401) throw new Error("signed in anyway");
  });
  await check(`${label}: a password sign-in and sign-out work through the proxy on a non-default port`, async () => {
    await page.goto(BASE + "/");
    await page.getByLabel("Email").fill("carlo@example.com");
    await page.getByLabel("Password").fill("a long enough password");
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    await signOut(page);
    await page.getByRole("button", { name: "Sign in" }).waitFor();
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 401) throw new Error("still signed in after Sign out");
  });
  await check(`${label}: Your account links Google, changes the password, and removes Google`, async () => {
    // a person of their own per browser, with a password, invited by the Owner
    const pia = `pia-${label}@example.com`;
    const first = "pia's first password";
    const owner = (await api("POST", "login", null, { email: "carlo@example.com", password: "a long enough password" })).json.token;
    const made = await api("POST", "users", owner, { email: pia, role: "developer", password: first });
    if (made.status !== 201) throw new Error(`invite: ${JSON.stringify(made)}`);
    // another session of hers (the CLI, say): a password change signs it out
    const cli = (await api("POST", "login", null, { email: pia, password: first })).json.token;

    await page.goto(BASE + "/");
    await page.getByLabel("Email").fill(pia);
    await page.getByLabel("Password").fill(first);
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    await page.getByRole("button", { name: "Your account" }).click();
    await page.getByRole("heading", { name: "Your account", level: 1 }).waitFor();
    await page.getByText("Not linked yet", { exact: false }).first().waitFor();
    await scan(page, "account");

    // Link Google: the provider's sign-in ties it to her account by email
    await as({ sub: `g-pia-${label}`, email: pia });
    await page.getByRole("button", { name: "Link Google" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    await page.goto(BASE + "/account");
    await page.getByRole("button", { name: "Remove Google" }).waitFor();
    // what the row says, not its decorative logo: Google signs her in now
    await page.getByText("Linked · signs you in").first().waitFor();
    await page.screenshot({ path: `${SHOTS}/${label}-account.png`, fullPage: true, caret: "initial" });

    // change the password: this device stays signed in, the other session is signed out
    await page.getByRole("button", { name: "Change password" }).click();
    const sheet = page.getByRole("dialog");
    await sheet.getByLabel("Current password").fill(first);
    await sheet.getByLabel("New password", { exact: true }).fill("pia's second password");
    await sheet.getByLabel("New password again").fill("pia's second password");
    await scan(page, "change password sheet");
    await sheet.getByLabel("New password again").focus();
    await page.screenshot({ path: `${SHOTS}/${label}-account-password-focused.png`, caret: "initial" });
    await page.screenshot({ path: `${SHOTS}/${label}-account-password.png`, caret: "initial" });
    await sheet.getByRole("button", { name: "Change password" }).click();
    await page.getByText("Your other sessions were signed out").waitFor();
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 200) throw new Error("this device was signed out");
    if ((await api("GET", "whoami", cli)).status !== 401) throw new Error("the other session still works");
    if ((await api("POST", "login", null, { email: pia, password: first })).status !== 401) throw new Error("the old password still works");

    // remove Google: it no longer signs her in
    await page.getByRole("button", { name: "Remove Google" }).click();
    await sheet.getByRole("button", { name: "Remove Google" }).click();
    await page.getByText("Off · does not sign you in").waitFor();
    await sheet.waitFor({ state: "hidden" });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: `${SHOTS}/${label}-account-dark.png`, fullPage: true, caret: "initial" });
    await scan(page, "account, dark");
    await page.emulateMedia({ colorScheme: "light" });
    await signOut(page);
    await as({ sub: `g-pia-${label}`, email: pia });
    await page.getByRole("link", { name: "Continue with Google" }).click();
    await page.getByText("Google sign-in is turned off for your account", { exact: false }).waitFor({ timeout: 10000 });
    if ((await page.evaluate(() => fetch("/v1/me").then((r) => r.status))) !== 401) throw new Error("Google signed her in anyway");
  });
  await check(`${label}: a GitHub-only account cannot remove its only way in`, async () => {
    await page.goto(BASE + "/");
    await asGithub({ id: 5, email: "gus@example.com" });
    await page.getByRole("link", { name: "Continue with GitHub" }).click();
    await page.getByRole("heading", { name: "Apps", level: 1 }).waitFor();
    await page.goto(BASE + "/account");
    await page.getByRole("button", { name: "Set a password" }).waitFor();
    await page.getByRole("button", { name: "Remove GitHub" }).click();
    await page.getByRole("dialog").getByText("GitHub is your only way in").waitFor();
    await page.screenshot({ path: `${SHOTS}/${label}-account-only-way.png`, caret: "initial" });
    await page.getByRole("dialog").getByRole("button", { name: "OK" }).click();
    await signOut(page);
  });
  for (const [flag, name, email] of [
    ["--google", "Google", "mia@example.com"],
    ["--github", "GitHub", "gus@example.com"],
  ]) {
    await check(`${label}: crabploy login ${flag} finishes from the approval page`, async () => {
      await as({ sub: "g-mia", email: "mia@example.com" });
      await asGithub({ id: 5, email: "gus@example.com" });
      const login = cliLogin(flag, `${CLI_CONFIG}/${label}${flag}`);
      // a browser that has never been here, like the one the CLI opens
      const fresh = await browser.newContext(opts);
      try {
        const tab = await fresh.newPage();
        await tab.goto(await login.url);
        const button = tab.getByRole("button", { name: `Continue with ${name}`, exact: true });
        const logo = await button.locator("svg").boundingBox();
        if (logo?.width !== 20 || logo.height !== 20) throw new Error(`the ${name} logo is not on the button: ${JSON.stringify(logo)}`);
        await button.click();
        await turnedTo(tab, "You're signed in");
        const r = await login.done;
        if (r.code !== 0 || !r.out.includes(`"user":"${email}"`)) throw new Error(`the CLI ended with ${r.code}: ${r.out}${r.err}`);
      } finally {
        login.stop();
        await fresh.close();
      }
    });
  }
  await browser.close();
}
console.log(failures ? `\n${failures} failed` : "\nall passed");
process.exit(failures ? 1 : 0);
