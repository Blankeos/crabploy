// CI: the committed crates/crabployd/ui-dist must be what `bun run build` makes from ui/ now.
// Plain files must match byte for byte; a .gz must unzip to its file (gzip headers differ by OS).
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { gunzipSync } from "node:zlib";

const fresh = new URL("../dist/", import.meta.url).pathname;
const committed = new URL("../../crates/crabployd/ui-dist/", import.meta.url).pathname;
const list = (dir) =>
  readdirSync(dir, { recursive: true })
    .map(String)
    .filter((p) => statSync(join(dir, p)).isFile() && p !== ".gitkeep")
    .sort();

const a = list(fresh);
const b = list(committed);
const problems = [];
for (const p of new Set([...a, ...b])) {
  if (!a.includes(p)) problems.push(`${p}: committed but no longer built`);
  else if (!b.includes(p)) problems.push(`${p}: built but not committed`);
  else if (p.endsWith(".gz")) {
    const src = readFileSync(join(fresh, p.slice(0, -3)));
    if (!gunzipSync(readFileSync(join(committed, p))).equals(src)) problems.push(`${p}: does not unzip to ${p.slice(0, -3)}`);
  } else if (!readFileSync(join(fresh, p)).equals(readFileSync(join(committed, p)))) problems.push(`${p}: differs`);
}
if (problems.length) {
  console.error(`${relative(process.cwd(), committed)} is out of date. Run 'just ui-build' and commit it.\n` + problems.join("\n"));
  process.exit(1);
}
console.log(`ui-dist matches a fresh build (${a.length} files)`);
