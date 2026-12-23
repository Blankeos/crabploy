// Pasted .env text, read by the rules of `crabploy env push` (parse_env_file in
// crates/crabploy/src/envs.rs). Both are held to crates/crabploy/testdata/dotenv-cases.json.
import type { EnvScope, EnvTarget } from "@/api";

export interface DotenvEntry {
  key: string;
  value: string;
  /** From a `# [build]` or `# target: preview` line above it; unset above any marker. */
  scope?: EnvScope;
  target?: EnvTarget;
}

const TARGETS: Record<string, EnvTarget> = { production: "production", prod: "production", preview: "preview", all: "all", both: "all" };

/** The scope a name gets when none is given: names a framework inlines at build time are build. */
export const defaultScope = (key: string): EnvScope => (/^(NEXT_PUBLIC_|VITE_|PUBLIC_)/.test(key) ? "build" : "runtime");

/** A quoted value up to its closing quote, and the text after it. Null when it never closes. */
function readQuoted(v: string): [value: string, rest: string] | null {
  const m = v.match(/^"((?:[^"\\]|\\[^])*)"/);
  if (m) return [m[1].replace(/\\([nr"\\])/g, (_, c) => (c === "n" ? "\n" : c === "r" ? "\r" : c)), v.slice(m[0].length)];
  const s = v.match(/^'((?:'\\''|[^'])*)'/);
  return s && [s[1].replaceAll("'\\''", "'"), v.slice(s[0].length)];
}

/** Every variable in the text, in order (a name written twice is there twice: see `lastWins`),
 *  and the numbers of the lines that are neither a variable nor a comment. */
export function parseDotenv(text: string): { entries: DotenvEntry[]; skipped: number[] } {
  const lines = text.split(/\r?\n/);
  const entries: DotenvEntry[] = [];
  const skipped: number[] = [];
  let scope: EnvScope | undefined;
  let target: EnvTarget | undefined;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line) continue;
    if (line[0] === "#") {
      const mark = line.slice(1).trim();
      const word = mark.startsWith("target:") ? mark.slice(7).trim() : "";
      if (mark === "[runtime]" || mark === "[build]") scope = mark.slice(1, -1) as EnvScope;
      else if (Object.hasOwn(TARGETS, word)) {
        target = TARGETS[word];
        scope = undefined;
      }
      continue;
    }
    const m = lines[i].match(/^\s*(?:export )?\s*([A-Za-z_]\w{0,127})\s*=\s*(.*)$/);
    if (!m) {
      skipped.push(i + 1);
      continue;
    }
    const raw = m[2];
    let value: string;
    let quoted = readQuoted(raw);
    if (!quoted && /^["']/.test(raw)) {
      // it may close on a later line; only a comment may follow it there, so a forgotten quote
      // does not swallow the variables below it
      const all = [raw, ...lines.slice(i + 1)].join("\n");
      const long = readQuoted(all);
      if (long && /^[^\S\n]*(#|\n|$)/.test(long[1])) {
        quoted = long;
        i += all.slice(0, all.length - long[1].length).split("\n").length - 1;
      }
    }
    if (quoted) value = quoted[0];
    else if (raw[0] === '"') value = raw.trim();
    else if (raw[0] === "'") value = raw.trim().slice(1);
    else value = raw.split(" #")[0].trim();
    entries.push({ key: m[1], value, scope, target });
  }
  return { entries, skipped };
}

/** One entry per name and target: the last one written, as the CLI keeps it. */
export const lastWins = <T extends { key: string; target?: EnvTarget }>(entries: T[]): T[] =>
  entries.filter((e, i) => !entries.some((x, j) => j > i && x.key === e.key && x.target === e.target));
