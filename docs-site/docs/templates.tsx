import { For, onMount } from "solid-js"
import { withBasePath } from "@/utils/base-path"
import data from "./_data/templates"
import { copyText } from "./_components/copy"
import { cue } from "./_components/sound"

export const sidebar = true
export const toc = false
export const title = "Templates"
export const description = "Ready-made apps. Pick one, set its inputs, deploy."

const REPO = "https://github.com/Blankeos/crabploy-templates"
const STATUS = { deployed: "Deployed", validated: "Validated", review: "Review" } as const
const PAGE = 60

const NOICON = "data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 viewBox=%220 0 24 24%22 fill=%22none%22 stroke=%22black%22 stroke-width=%222%22 stroke-linecap=%22round%22 stroke-linejoin=%22round%22%3E%3Cg fill=%22none%22 stroke=%22currentColor%22 stroke-linecap=%22round%22 stroke-linejoin=%22round%22 stroke-width=%222%22%3E%3Cpath d=%22M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73zm1 .27V12%22/%3E%3Cpath d=%22M3.29 7L12 12l8.71-5M7.5 4.27l9 5.15%22/%3E%3C/g%3E%3C/svg%3E"

const STEPS = `crabploy template use directus --set DOMAIN=cms.example.com
cd directus && crabploy deploy`

const USE_OUT = `$ crabploy template use directus --set DOMAIN=cms.example.com
Directus is in directus (4 files, 3 secrets generated).
Keep .env out of git; it holds your secrets.

Next:
  cd directus
  crabploy deploy`

const FIND = `crabploy template ls postgres      # search
crabploy template info directus    # status, inputs, files`

const VARS = `[inputs.DOMAIN]
description = "Public hostname the app is served on (DNS must point at the server)"
required = true

[generate]
DIRECTUS_SECRET = "base64:64"
DB_PASSWORD = "password:32"
ADMIN_PASSWORD = "password:24"`

const DRY_RUN = `$ crabploy deploy --dry-run
{"app":"directus","dry_run":true,"ok":true,"registry_auth":false,"services":[
  {... "service":"cache","tag":"6"},
  {... "service":"database","tag":"13-master"},
  {... "domain":"cms.example.com","service":"directus","tag":"12.1.1"}]}`

const CONVERT = `bun install
git clone --depth 1 https://github.com/Dokploy/templates <a fresh empty directory>
bun run src/cli.ts convert <that directory>/blueprints templates
bun run src/cli.ts validate templates
bun test`

export default function Page() {
  let root: HTMLDivElement | undefined

  onMount(() => {
    if (!root) return
    root.classList.add("tp--js")
    const items = [...root.querySelectorAll<HTMLElement>(".tp-item")]
    const q = root.querySelector<HTMLInputElement>("[data-q]")!
    const cat = root.querySelector<HTMLSelectElement>("[data-cat]")!
    const st = root.querySelector<HTMLSelectElement>("[data-st]")!
    const more = root.querySelector<HTMLButtonElement>("[data-more]")!
    const count = root.querySelector<HTMLElement>("[data-count]")!
    const none = root.querySelector<HTMLElement>("[data-none]")!
    const text = new Map(items.map((li) => [li, (li.querySelector("a")!.textContent ?? "").toLowerCase()]))
    const said = root.querySelector<HTMLElement>("[data-said]")!
    let shown = PAGE

    const apply = () => {
      const term = q.value.trim().toLowerCase()
      let matched = 0
      for (const li of items) {
        const ok =
          (!term || text.get(li)!.includes(term)) &&
          (!cat.value || li.dataset.cat === cat.value) &&
          (!st.value || li.dataset.st === st.value)
        li.hidden = !ok || matched >= shown
        if (ok) matched++
      }
      count.textContent = `${Math.min(shown, matched)} of ${matched}`
      more.hidden = matched <= shown
      none.hidden = matched !== 0
    }
    const reset = () => {
      shown = PAGE
      apply()
    }
    q.addEventListener("input", reset)
    cat.addEventListener("change", reset)
    st.addEventListener("change", reset)
    more.addEventListener("click", () => {
      shown += PAGE
      apply()
    })
    apply()

    // one listener for every card's command
    root.querySelector(".tp-grid")!.addEventListener("click", async (e) => {
      const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("[data-use]")
      if (!btn) return
      const ok = await copyText(`crabploy template use ${btn.dataset.use}`)
      if (ok) cue("success", { emphasis: "subtle" })
      btn.dataset.state = ok ? "done" : "fail"
      said.textContent = ok ? `Copied: crabploy template use ${btn.dataset.use}` : "Could not copy"
      window.setTimeout(() => {
        delete btn.dataset.state
        said.textContent = ""
      }, 2000)
    })
  })

  const c = data.counts

  return (
    <div class="tp" ref={root}>
      <style>{css}</style>

      <h1 class="tp-h1">Templates</h1>
      <p class="tp-lede">
        {c.total} ready-made apps. One command downloads one app, with its secrets made for you.
      </p>

      <h2 class="tp-h2">Use one</h2>
      <pre class="tp-code"><code>{STEPS}</code></pre>
      <p class="tp-note">
        Log in first (<code>crabploy login</code>). <code>DOMAIN</code> needs a DNS record pointing at your server.{" "}
        <a href={withBasePath("/domains")}>No domain yet?</a>
      </p>
      <p class="tp-note">Not sure what a template needs? Leave <code>--set</code> out: it writes nothing and prints the command to run.</p>
      <pre class="tp-code"><code>{FIND}</code></pre>

      <h2 class="tp-h2">Inputs and secrets</h2>
      <table class="tp-table">
        <thead>
          <tr><th>In <code>vars.toml</code></th><th>What it is</th></tr>
        </thead>
        <tbody>
          <tr><td><code>[inputs.NAME]</code></td><td>A value only you can give, like a domain. You give it with <code>--set</code>.</td></tr>
          <tr><td><code>[generate]</code></td><td>A secret Crabploy creates once and keeps: <code>password:N</code>, <code>base64:N</code>, <code>base64url:N</code>, <code>hash:N</code>, <code>uuid</code>, or <code>jwt:SECRET:{"{"}payload{"}"}</code>, a token signed with another generated secret.</td></tr>
        </tbody>
      </table>
      <p class="tp-note">
        Both go to <code>.env</code> next to <code>crabploy.toml</code>. Keep that file out of git. To change an input later, run <code>crabploy env init --set NAME=value</code> in the folder: it keeps the secrets.
      </p>

      <h2 class="tp-h2">Example: Directus</h2>
      <p class="tp-note">App, Postgres and Redis in one folder. Its <code>vars.toml</code>:</p>
      <pre class="tp-code"><code>{VARS}</code></pre>
      <p class="tp-note">Real output from the built CLI (the dry run is shortened):</p>
      <pre class="tp-code"><code>{USE_OUT}</code></pre>
      <pre class="tp-code"><code>{DRY_RUN}</code></pre>

      <h2 class="tp-h2">Status</h2>
      <ul class="tp-legend">
        <li><span class="tp-st tp-st--deployed">Deployed</span><span><b>{c.deployed}</b> deployed for real and answered in tests: an HTTP request, or for the game relay its own TCP and UDP ports. Plain HTTP only, no TLS, no real DNS.</span></li>
        <li><span class="tp-st tp-st--validated">Validated</span><span><b>{c.validated}</b> pass <code>crabploy deploy --dry-run</code>. Not deployed.</span></li>
        <li><span class="tp-st tp-st--review">Review</span><span><b>{c.review}</b> fail the dry run or need a decision from you. Read their <code>REPORT.md</code>.</span></li>
      </ul>

      <h2 class="tp-h2" id="gallery">All {c.total}</h2>
      <div class="tp-controls">
        <input type="search" data-q placeholder="Search templates" aria-label="Search templates" class="tp-in" />
        <select data-cat aria-label="Category" class="tp-in">
          <option value="">All categories</option>
          <For each={data.categories}>{(k) => <option value={k}>{k}</option>}</For>
        </select>
        <select data-st aria-label="Status" class="tp-in">
          <option value="">Any status</option>
          <option value="deployed">Deployed</option>
          <option value="validated">Validated</option>
          <option value="review">Review</option>
        </select>
        <span class="tp-count" data-count aria-live="polite" />
        <span class="tp-sr" data-said role="status" />
      </div>
      <ul class="tp-grid">
        <For each={data.templates}>
          {(t) => (
            <li class="tp-item" data-cat={t.cat} data-st={t.st}>
              <a href={`${REPO}/tree/main/templates/${t.slug}`} target="_blank" rel="noopener noreferrer">
                <span class={t.logo ? "tp-logo" : "tp-logo tp-logo--none"} style={t.logo ? `--logo:url(${withBasePath(`/static/templates/logos/${t.slug}.svg`)})` : undefined} aria-hidden="true" />
                <b>{t.name}</b>
                <span class="tp-desc">{t.desc}</span>
                <span class="tp-meta">
                  <small>{t.cat}</small>
                  <span class={`tp-st tp-st--${t.st}`}>{STATUS[t.st]}</span>
                </span>
              </a>
              <button type="button" class="tp-use" data-use={t.slug} aria-label={`Copy the command to use ${t.name}`}>
                <code>crabploy template use <b>{t.slug}</b></code>
              </button>
            </li>
          )}
        </For>
      </ul>
      <p class="tp-none" data-none hidden>Nothing matches.</p>
      <button type="button" class="tp-more" data-more hidden>Show more</button>

      <h2 class="tp-h2">Written by hand</h2>
      <p class="tp-note">
        Most folders are converted, but not all: <b>noray-go</b>, a relay for online multiplayer games, is written by hand because Dokploy has no such app.
        It opens raw TCP and UDP ports instead of a web address; read <a href={withBasePath("/game-servers")}>Game servers and other published ports</a> before you deploy it.
      </p>

      <h2 class="tp-h2">Convert or add one</h2>
      <p class="tp-note">
        Most folders are converted from the <a href="https://github.com/Dokploy/templates" target="_blank" rel="noopener noreferrer">Dokploy templates</a> (MIT)
        by a small converter. It does not call a language model and it reports what it could not translate. To add or fix one, change the converter and open a pull request:
      </p>
      <pre class="tp-code"><code>{CONVERT}</code></pre>
      <p class="tp-note">All folders and the details are in the <a href={REPO} target="_blank" rel="noopener noreferrer">repository README<span class="tp-sr"> (opens in a new tab)</span></a>.</p>
    </div>
  )
}

const css = `
.tp { box-sizing: border-box; width: 100%; min-width: 0; padding: 1.5rem 1.1rem 3rem; --tp-ok: #2b7a49; --tp-warn: #a8650a; --tp-code: #1f1712; --tp-code-ink: #f3e8dc; --noicon: url("${NOICON}"); max-width: 64rem; line-height: 1.55; }
:is(.dark) .tp { --tp-ok: #7fd49a; --tp-warn: #f0b55c; --tp-code: #110c09; }
.tp-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
.tp-h1 { margin: 0 0 0.4rem; font-size: 2.2rem; font-weight: 750; letter-spacing: -0.02em; }
.tp-h2 { margin: 2.4rem 0 0.7rem; font-size: 1.4rem; font-weight: 700; letter-spacing: -0.01em; }
.tp-lede { margin: 0; max-width: 40rem; overflow-wrap: anywhere; color: var(--muted-foreground); font-size: 1.08rem; }
.tp-note { margin: 0.6rem 0 0; max-width: 40rem; overflow-wrap: anywhere; color: var(--muted-foreground); }
.tp code { font-family: var(--font-mono); font-size: 0.88em; }
.tp-code { max-width: 100%; margin: 0.7rem 0 0; padding: 0.95rem 1.05rem; border-radius: 14px; background: var(--tp-code); color: var(--tp-code-ink); overflow-x: auto; font-family: var(--font-mono); font-size: 0.86rem; line-height: 1.65; -webkit-overflow-scrolling: touch; }
.tp-code code { font-size: inherit; }
.tp *, .tp *::before, .tp *::after { box-sizing: border-box; }
.tp-table { display: block; max-width: 44rem; margin-top: 0.7rem; overflow-x: auto; border-collapse: collapse; font-size: 0.95rem; }
.tp-table table { border-collapse: collapse; }
.tp-table th, .tp-table td { padding: 0.55rem 0.7rem; border-bottom: 1px solid var(--border); text-align: left; vertical-align: top; }
.tp-table th { font-weight: 650; color: var(--muted-foreground); font-size: 0.85rem; }

.tp-legend { list-style: none; margin: 0.8rem 0 0; padding: 0; display: grid; gap: 0.6rem; max-width: 44rem; }
.tp-legend li { display: flex; gap: 0.8rem; align-items: baseline; }
.tp-legend .tp-st { flex: none; min-width: 5.6rem; justify-content: center; }

.tp-st { display: inline-flex; align-items: center; gap: 0.4rem; padding: 0.1rem 0.6rem; border-radius: 999px; border: 1.5px solid currentColor; font-size: 0.72rem; font-weight: 700; letter-spacing: 0.02em; white-space: nowrap; }
.tp-st::before { content: ""; width: 0.45rem; height: 0.45rem; border-radius: 50%; background: currentColor; }
.tp-st--deployed { color: var(--tp-ok); }
.tp-st--validated { color: var(--muted-foreground); }
.tp-st--validated::before { background: transparent; border: 1.5px solid currentColor; }
.tp-st--review { color: var(--tp-warn); }

.tp-controls { display: none; flex-wrap: wrap; gap: 0.6rem; align-items: center; margin: 0.4rem 0 1rem; }
.tp--js .tp-controls { display: flex; }
.tp-in { min-height: 2.6rem; padding: 0 0.8rem; border: 1.5px solid var(--border); border-radius: 12px; background: var(--card); color: var(--foreground); font: inherit; font-size: 0.95rem; }
input.tp-in { flex: 1 1 14rem; }
.tp-in:focus-visible { outline: 3px solid var(--primary); outline-offset: 2px; }
.tp-count { color: var(--muted-foreground); font-size: 0.9rem; }

.tp-grid { list-style: none; margin: 0.8rem 0 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr)); gap: 0.7rem; }
@media (max-width: 520px) { .tp-grid { grid-template-columns: 1fr; } }
.tp-item { content-visibility: auto; contain-intrinsic-size: auto 12.4rem; }
.tp-item[hidden] { display: none; }
.tp-item { display: flex; flex-direction: column; border: 1px solid var(--border); border-radius: 16px; background: var(--card); overflow: hidden; transition: border-color 0.2s; }
.tp-item:hover { border-color: var(--primary); }
.tp-item a { flex: 1; display: grid; grid-template-columns: 2.2rem 1fr; grid-template-areas: "logo name" "desc desc" "meta meta"; gap: 0.15rem 0.7rem; align-items: center; padding: 0.85rem 0.9rem; color: var(--foreground); text-decoration: none; }
.tp-item a:hover > b { text-decoration: underline; text-underline-offset: 0.2em; }
.tp-item a:focus-visible, .tp-use:focus-visible { outline: 3px solid var(--primary); outline-offset: -3px; border-radius: 16px; }
.tp-use { display: none; align-items: center; justify-content: space-between; gap: 0.6rem; min-height: 2.75rem; padding: 0.4rem 0.9rem; border: 0; border-top: 1px solid var(--border); background: none; color: var(--muted-foreground); text-align: left; cursor: pointer; }
.tp--js .tp-use { display: flex; }
.tp-use code { min-width: 0; font-size: 0.76rem; line-height: 1.45; overflow-wrap: anywhere; }
.tp-use code b { font-weight: 400; color: var(--foreground); white-space: nowrap; }
.tp-use::after { content: "Copy"; flex: none; font-size: 0.76rem; font-weight: 650; color: var(--foreground); }
.tp-use[data-state="done"]::after { content: "Copied"; color: var(--tp-ok); }
.tp-use[data-state="fail"]::after { content: "Can't copy"; color: var(--tp-warn); }
.tp-logo { grid-area: logo; width: 2rem; height: 2rem; background: currentColor; color: var(--foreground); -webkit-mask: var(--logo) center / contain no-repeat; mask: var(--logo) center / contain no-repeat; }
.tp-logo--none { color: var(--muted-foreground); opacity: 0.7; -webkit-mask-image: var(--noicon); mask-image: var(--noicon); }
.tp-item a > b { grid-area: name; font-size: 1rem; line-height: 1.2; overflow-wrap: anywhere; }
.tp-desc { grid-area: desc; margin-top: 0.35rem; color: var(--muted-foreground); font-size: 0.86rem; line-height: 1.4; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.tp-meta { grid-area: meta; display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; margin-top: 0.45rem; }
.tp-meta small { color: var(--muted-foreground); font-size: 0.72rem; letter-spacing: 0.04em; text-transform: uppercase; }
.tp-none { margin: 1rem 0 0; color: var(--muted-foreground); }
.tp-more { display: block; margin: 1.1rem auto 0; min-height: 2.8rem; padding: 0 1.4rem; border: 1.5px solid var(--border); border-radius: 12px; background: var(--card); color: var(--foreground); font: inherit; font-weight: 600; cursor: pointer; }
.tp-more:hover { border-color: var(--primary); }
`
