// The dashboard reads a pasted .env the way `crabploy env push` does: the same cases as the Rust
// test `dotenv_text_is_read_as_the_shared_cases_say`.
import { expect, test } from "bun:test";
import cases from "../../crates/crabploy/testdata/dotenv-cases.json";
import { defaultScope, lastWins, parseDotenv } from "../src/dotenv";

for (const c of cases) {
  test(c.name, () => {
    const { entries, skipped } = parseDotenv(c.text);
    expect(lastWins(entries).map((e) => [e.key, e.value, e.scope ?? null, e.target ?? null])).toEqual(c.entries as never);
    expect(skipped).toEqual(("skipped" in c && c.skipped) || []);
  });
}

test("names a framework inlines at build time default to build", () => {
  expect(["NEXT_PUBLIC_A", "VITE_A", "PUBLIC_A", "MY_VITE_A", "APP"].map(defaultScope)).toEqual(["build", "build", "build", "runtime", "runtime"]);
});
