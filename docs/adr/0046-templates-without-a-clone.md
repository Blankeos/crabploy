# 0046. Use one template without cloning the repository

- Status: ✅ Accepted (2026-12-23)
- Date: 2026-12-23

## Context
Templates live in their own repository ([ADR 0022](0022-native-templates-no-haloy-importer.md)): 805 folders, about 3,500 files. Using one meant cloning all of them, finding the folder, then running `env init` and `deploy`. The CLI did not know the repository existed, and the docs gallery worked out names, categories and statuses with a script of its own.

## Decision
- **`crabploy template use <name> [folder] --set NAME=value`** is the way to use a template. It downloads that template's files, writes the folder and its `.env` (the same inputs and generated secrets as `env init`, [ADR 0044](0044-templates-generate-their-secrets.md)) and prints the next step. `template ls [words]` searches and `template info <name>` shows one.
- **The templates repository publishes a generated index** on its `index` branch, from CI on every push to `main`: `index.json` (every template: name, description, category, status) and `templates/<name>.json` (one template: inputs, the commit that last changed it, each file with its size and SHA-256). Nobody edits it, and `main` carries no generated file that can go stale.
- **Plain files over HTTPS** from `raw.githubusercontent.com`: no login, no `git`, and not GitHub's API with its 60 requests an hour. `use` reads one small entry and that template's files, at the commit the entry names, so a push in between cannot mix two versions.
- **Nothing is written until everything is right.** The files are downloaded and checked against their hashes, and the inputs are checked, in memory. A folder with anything in it is refused, and so is a path that leaves the folder.
- **The docs gallery reads the same index**, so the site and the CLI agree.
- `CRABPLOY_TEMPLATES_URL` points at a fork, a mirror or a test server with the same layout. There is no flag for it.

## Consequences
- ➕ One command and a few KB instead of a clone.
- ➕ The index format has a version. A client that meets a newer one asks for `crabploy upgrade`.
- ➖ The hashes catch a broken or mixed download, not a compromised repository: the index and the files have the same owner.
- ➖ A pushed template shows up after CI has run and GitHub's cache has expired (about five minutes).
- ➖ A folder does not follow its template afterwards. It is the user's copy: there is no update or merge command, and no lock file that suggests one.

## Alternatives considered
- **`git clone --sparse`**: still needs `git`, and fetches the tree of all 805 folders.
- **An archive per template as a release asset**: one request instead of a few, but 805 binaries to publish and nothing a person can read or link to.
- **Templates inside the binary**: 2.4 MB in every client, and a release for every template fix.
- **A committed index on `main`**: every template change would need it regenerated in the same commit, and it could not name its own commit.
- **A local cache of the index**: it is about 33 KB compressed. Not worth stale answers.
