// What varlock itself decides about each `.env.schema` fixture, written as the golden file the
// Rust reader is checked against (crates/crabploy-appfile/tests/env_spec.rs).
//
//   node scripts/env-spec-check/varlock-oracle.mjs <fixtures dir> <golden.json>
//
// Uses varlock's own loader (the pinned version in package.json), not a re-implementation:
// the file is parsed by varlock and every item's metadata is resolved the way `varlock run` does.
// For each fixture it records:
//   names    - every item, in file order
//   keys     - the items varlock hands to the app (all but @internal ones)
//   required - the items crabploy may report as missing: required, not conditionally required,
//              not internal, and the schema gives no plain value (a function or ${ref} value is
//              resolved by `varlock run` on the deploying machine, which the server never sees)
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { internal } from 'varlock';

const [fixturesDir, goldenPath] = process.argv.slice(2);
if (!fixturesDir || !goldenPath) {
  console.error('usage: varlock-oracle.mjs <fixtures dir> <golden.json>');
  process.exit(2);
}
const here = path.dirname(fileURLToPath(import.meta.url));
const version = JSON.parse(fs.readFileSync(path.join(here, 'node_modules/varlock/package.json'), 'utf8')).version;

const out = { varlock: version, fixtures: {} };
let failed = false;
for (const name of fs.readdirSync(fixturesDir).sort()) {
  const file = path.resolve(fixturesDir, name, '.env.schema');
  if (!fs.existsSync(file)) continue;
  const graph = await internal.loadEnvGraph({ entryFilePaths: [file], skipCache: true });
  await graph.finishLoad();
  const fromFixture = (item) => item.defs.some((d) => d.source?.fullPath === file);
  const names = [];
  const keys = [];
  const required = [];
  const errors = [];
  for (const source of graph.sortedDataSources) {
    for (const e of source.errors) if (!e.isWarning) errors.push(e.message);
  }
  for (const key of graph.sortedConfigKeys) {
    const item = graph.configSchema[key];
    if (!fromFixture(item)) continue;
    await item.resolveMetadata();
    for (const e of [...item._schemaErrors, ...item.resolverSchemaErrors, ...item.decoratorSchemaErrors]) {
      if (!e.isWarning) errors.push(`${key}: ${e.message}`);
    }
    names.push(key);
    if (item.isInternal) continue;
    keys.push(key);
    const resolver = item.defs.find((d) => d.source?.fullPath === file)?.itemDef.resolver;
    const plain = resolver?.constructor?.name === 'StaticValueResolver'
      && resolver.staticValue !== undefined && resolver.staticValue !== '';
    if (item.isRequired && !item.isRequiredDynamic && !plain) required.push(key);
  }
  if (errors.length) {
    console.error(`${name}: varlock rejects the fixture (fixtures must be valid varlock files):\n  ${errors.join('\n  ')}`);
    failed = true;
    continue;
  }
  out.fixtures[name] = { names, keys, required };
}
if (failed) process.exit(1);
fs.writeFileSync(goldenPath, `${JSON.stringify(out, null, 2)}\n`);
console.log(`varlock ${version}: ${Object.keys(out.fixtures).length} fixtures -> ${goldenPath}`);
