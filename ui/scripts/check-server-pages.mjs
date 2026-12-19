// The layout of the pages crabployd renders itself (GitHub setup, the CLI's sign-in approval
// page and the ones around it), on a phone. Their copies are kept by the daemon's test
// `server_pages` in crates/crabployd/tests/server-pages/; this opens each one in WebKit as an
// iPhone, light and dark, and fails when:
//   - two blocks next to each other are closer than the spacing scale allows: 8px between any
//     two, 16px between a button (or a form) and text;
//   - a text field is under 16px (iOS zooms into it) or a button is under 44px tall;
//   - anything is wider than the screen, or a command does not wrap inside its block;
//   - a command has no Copy button, or pressing it neither copies (it says "Copied") nor
//     selects the command.
// Usage: node scripts/check-server-pages.mjs [pages dir] [--shots <dir>]
import { chromium, devices, webkit } from "playwright";
import { createServer } from "node:http";
import { mkdirSync, readFileSync, readdirSync, existsSync } from "node:fs";
import { join, resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const shotsAt = args.indexOf("--shots");
const shots = shotsAt >= 0 ? resolve(args[shotsAt + 1]) : null;
const pagesDir = resolve(args.find((a, i) => !a.startsWith("--") && i !== shotsAt + 1) ?? join(here, "../../crates/crabployd/tests/server-pages"));
const fontsDir = join(here, "../../crates/crabployd/ui-dist/fonts");
if (shots) mkdirSync(shots, { recursive: true });

const pages = readdirSync(pagesDir).filter((f) => f.endsWith(".html")).sort();
if (pages.length === 0) throw new Error(`no pages in ${pagesDir}`);

// The pages ask for the dashboard's fonts at /fonts/, like on a server.
const server = createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const file = path.startsWith("/fonts/") ? join(fontsDir, path.slice(7)) : join(pagesDir, path.slice(1));
  if (!file.startsWith(fontsDir) && !file.startsWith(pagesDir)) return res.writeHead(403).end();
  if (!existsSync(file)) return res.writeHead(404).end();
  res.writeHead(200, { "content-type": file.endsWith(".woff2") ? "font/woff2" : "text/html; charset=utf-8" });
  res.end(readFileSync(file));
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

// In the page: every problem, as text.
function problems() {
  const out = [];
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== "hidden";
  };
  const name = (el) => `${el.tagName.toLowerCase()}${el.className ? "." + el.className : ""} "${(el.textContent || el.placeholder || "").trim().slice(0, 40)}"`;
  const control = (el) => el.matches("form, button, .button, input, .actions");
  const text = (el) => el.matches("p, h1, h2, ul, ol, pre, .code, .cmd");
  for (const box of document.querySelectorAll("main, main form, main .actions")) {
    const kids = [...box.children].filter(visible);
    for (let i = 1; i < kids.length; i++) {
      const a = kids[i - 1].getBoundingClientRect();
      const b = kids[i].getBoundingClientRect();
      if (b.top < a.bottom - 1) continue; // side by side
      const gap = Math.round(b.top - a.bottom);
      const min = (control(kids[i - 1]) && text(kids[i])) || (text(kids[i - 1]) && control(kids[i])) ? 16 : 8;
      if (gap < min) out.push(`${gap}px between ${name(kids[i - 1])} and ${name(kids[i])} (at least ${min}px)`);
    }
  }
  for (const el of document.querySelectorAll("input:not([type=hidden]), select, textarea")) {
    const px = parseFloat(getComputedStyle(el).fontSize);
    if (px < 16) out.push(`${name(el)} is ${px}px: iOS zooms into a field under 16px`);
  }
  for (const el of document.querySelectorAll("button, .button")) {
    const h = el.getBoundingClientRect().height;
    if (visible(el) && h < 44) out.push(`${name(el)} is ${Math.round(h)}px tall (at least 44px)`);
  }
  for (const cmd of document.querySelectorAll(".cmd")) {
    if (!cmd.querySelector("button.copy")) out.push(`${name(cmd)} has no Copy button`);
    const pre = cmd.querySelector("pre");
    if (pre && pre.scrollWidth > pre.clientWidth + 1) out.push(`${name(cmd)} does not wrap inside its block`);
  }
  const doc = document.documentElement;
  if (doc.scrollWidth > window.innerWidth) out.push(`the page is ${doc.scrollWidth}px wide on a ${window.innerWidth}px screen`);
  for (const el of document.querySelectorAll("main *")) {
    const r = el.getBoundingClientRect();
    if (visible(el) && r.right > window.innerWidth + 1) {
      out.push(`${name(el)} runs off the screen (right edge ${Math.round(r.right)}px)`);
      break;
    }
  }
  return out;
}

let failures = 0;
for (const [type, opts, label] of [
  [webkit, devices["iPhone 15"], "iphone"],
  [chromium, { viewport: { width: 320, height: 640 } }, "narrow"],
]) {
  const browser = await type.launch();
  // dark changes only colour variables, not the layout: measure it only when taking screenshots
  for (const scheme of shots ? ["light", "dark"] : ["light"]) {
    const context = await browser.newContext({ ...opts, colorScheme: scheme });
    const page = await context.newPage();
    for (const file of pages) {
      await page.goto(`${base}/${file}`);
      await page.evaluate(() => document.fonts.ready);
      const found = await page.evaluate(problems);
      // a page without its <main> would measure nothing and pass
      if (!(await page.locator("main").count())) found.push("no <main>: nothing on this page was measured");
      // the first command's Copy button: "Copied" with a clipboard, else the command selected
      const copy = page.locator(".cmd .copy").first();
      if (label === "iphone" && scheme === "light" && (await copy.count())) {
        await copy.click();
        const ok = await page
          .waitForFunction(() => {
            const b = document.querySelector(".cmd .copy");
            const code = b.parentNode.querySelector("code").textContent;
            return b.textContent === "Copied" || String(window.getSelection()) === code;
          }, null, { timeout: 3000 })
          .then(() => true, () => false);
        if (!ok) found.push("pressing Copy neither copied nor selected the command");
        await page.reload();
        await page.evaluate(() => document.fonts.ready);
      }
      const what = `${file.replace(/\.html$/, "")} (${label}, ${scheme})`;
      if (found.length) {
        failures++;
        console.log(`FAIL ${what}\n     ${found.join("\n     ")}`);
      } else console.log(`ok   ${what}`);
      if (shots && label === "iphone") await page.screenshot({ path: join(shots, `${file.replace(/\.html$/, "")}-${scheme}.png`), fullPage: true });
    }
    await context.close();
  }
  await browser.close();
}
server.close();
if (failures) {
  console.log(`\n${failures} page(s) with layout problems`);
  process.exit(1);
}
