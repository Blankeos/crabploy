// Spacing lint (ADR 0035): margins, paddings, gaps, insets and sizes in the dashboard's CSS use
// the tokens in src/styles/tokens.css, never a raw length. Run by `bun run lint:spacing` and CI.
// Allowed raw values: 0, percentages, viewport units, and widths of strokes (borders, outlines,
// box-shadow rings), which are not spacing.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const root = new URL("../src/", import.meta.url).pathname;
const TOKENS = join(root, "styles/tokens.css");
const SPACING = /^(margin|padding|gap|row-gap|column-gap|inset|top|right|bottom|left|width|height|min-width|min-height|max-width|max-height|flex-basis)(-[a-z-]+)?$/;

function files(dir) {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? files(p) : p.endsWith(".css") ? [p] : [];
  });
}

const problems = [];
for (const f of files(root)) {
  if (f === TOKENS || f.endsWith("index.css")) continue; // tokens, and Fluid's generated theme block
  const text = readFileSync(f, "utf8").replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
  text.split("\n").forEach((line, i) => {
    for (const decl of line.split(";")) {
      const m = decl.match(/([a-z-]+)\s*:\s*([^{}]+)$/);
      if (!m || !SPACING.test(m[1])) continue;
      const raw = m[2].replace(/var\([^)]*\)/g, "").match(/(?<![\w-])\d*\.?\d+(px|rem|em)\b/g);
      if (raw && raw.some((v) => parseFloat(v) !== 0)) {
        problems.push(`${relative(process.cwd(), f)}:${i + 1}: ${m[1]}: ${m[2].trim()}  (use a --space-* or --size-* token)`);
      }
    }
  });
}
// No inline spacing in components either: style={{ margin|padding|gap: ... }}
for (const f of readdirSync(join(root, "screens")).map((n) => join(root, "screens", n)).concat(
  readdirSync(join(root, "components")).filter((n) => n.endsWith(".tsx")).map((n) => join(root, "components", n)),
)) {
  readFileSync(f, "utf8").split("\n").forEach((line, i) => {
    if (/style=\{\{[^}]*(margin|padding|gap)/.test(line)) problems.push(`${relative(process.cwd(), f)}:${i + 1}: inline spacing in a component`);
  });
}

if (problems.length) {
  console.error(`spacing lint: ${problems.length} raw values outside the token scale\n` + problems.join("\n"));
  process.exit(1);
}
console.log("spacing lint: every margin, padding, gap and size uses the tokens");
