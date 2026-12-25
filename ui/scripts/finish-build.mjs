// After `vite build`: precompress, record the CSP hashes of the one inline stylesheet a dependency
// injects, check the size budget, and copy the result to crates/crabployd/ui-dist, which the
// daemon embeds at compile time (ADR 0035). The Rust build needs no Node: ui-dist is committed.
import { createHash } from "node:crypto";
import { cpSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { gzipSync, constants } from "node:zlib";

const dist = new URL("../dist/", import.meta.url).pathname;
const target = new URL("../../crates/crabployd/ui-dist/", import.meta.url).pathname;
// Budget for the code (JS, CSS, HTML), gzipped, as ADR 0035 "Cost" sets it. React plus accessible
// primitives and motion are most of it; the two self-hosted fonts (~60 KB) are counted apart.
const BUDGET_GZ = 185 * 1024;

function walk(dir) {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });
}

// vaul (the bottom sheet) inserts its base CSS in a <style> element at runtime. The page's CSP
// allows inline styles only by hash, so the daemon adds exactly these hashes to style-src.
const vaul = readFileSync(new URL("../node_modules/vaul/dist/index.mjs", import.meta.url), "utf8");
const hashes = [...vaul.matchAll(/__insertCSS\(("(?:[^"\\]|\\.)*")\)/g)].map((m) => {
  const css = JSON.parse(m[1]);
  return `'sha256-${createHash("sha256").update(css).digest("base64")}'`;
});
if (hashes.length === 0) throw new Error("no inline CSS found in vaul: check the CSP hashes by hand");
// vaul appends the <style> empty and fills it a moment later; browsers check it at both moments,
// so the empty stylesheet (harmless) is allowed too.
hashes.push(`'sha256-${createHash("sha256").update("").digest("base64")}'`);
writeFileSync(join(dist, "csp-style-hashes.txt"), hashes.join(" ") + "\n");

let raw = 0;
let gz = 0;
let fonts = 0;
for (const f of walk(dist)) {
  const bytes = readFileSync(f);
  raw += bytes.length;
  if (/\.(js|css|html|svg|txt|json)$/.test(f)) {
    const z = gzipSync(bytes, { level: constants.Z_BEST_COMPRESSION });
    writeFileSync(f + ".gz", z);
    if (/\.(js|css|html)$/.test(f)) gz += z.length;
  } else if (/\.woff2$/.test(f)) {
    fonts += bytes.length; // already compressed
  }
}
const kb = (n) => `${(n / 1024).toFixed(1)} KB`;
console.log(`dashboard: code ${kb(gz)} gzipped (budget ${kb(BUDGET_GZ)}, ${BUDGET_GZ - gz} bytes left), fonts ${kb(fonts)}, ${kb(raw)} raw in all`);
if (gz > BUDGET_GZ) {
  console.error(`${gz - BUDGET_GZ} bytes over the ${kb(BUDGET_GZ)} budget of ADR 0035`);
  process.exit(1);
}

// `--check` (CI) leaves ui-dist alone so scripts/check-dist.mjs can compare it with this build.
if (process.argv.includes("--check")) process.exit(0);
rmSync(target, { recursive: true, force: true });
mkdirSync(target, { recursive: true });
cpSync(dist, target, { recursive: true });
writeFileSync(join(target, ".gitkeep"), "");
console.log(`copied ${walk(dist).length} files to ${relative(process.cwd(), target)}`);
