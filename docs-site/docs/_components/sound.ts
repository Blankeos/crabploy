/**
 * Quiet interaction sounds for the landing page, synthesized live by cuelume (vendored, MIT: see
 * docs-site/scripts/vendor-cuelume.mjs). The rules:
 *
 * - A sound only ever answers something the visitor did: a copy, a tab, a step of the show, the pause button.
 * - The show's own sounds (keystrokes, "Deployed", "That's all") stay silent until the visitor has used the show's
 *   controls or turned sound on with the speaker button: a page never starts making noise by itself.
 * - One speaker button turns all of it off (or on again); the choice is remembered in localStorage.
 * - Nothing is loaded up front: the 8 KB module is fetched on the visitor's first pointer or key press, and if it fails
 *   to load, or the browser has no Web Audio, every call is a silent no-op.
 * - Reduced motion is taken as a wish for a calmer page: everything is quieter and the keystrokes are left out.
 */

type Cue = "tap" | "type" | "select" | "toggle" | "open" | "close" | "success" | "navigate" | "ready"
type Options = {
  volume?: number
  emphasis?: "subtle" | "normal" | "strong"
  direction?: "forward" | "back"
  key?: "printable" | "space" | "delete" | "enter"
  input?: "mouse" | "touch" | "pen" | "keyboard"
}
type Cuelume = {
  play: (name: Cue, options?: Options) => void
  setEnabled: (on: boolean) => void
  setVolume: (v: number) => void
  unlock: () => Promise<boolean>
}

const SRC = "/static/vendor/cuelume-0.2.10.js"
const KEY = "crabploy.sound"
/** The page's overall level: interaction sounds are a texture, never a feature. */
const VOLUME = 0.5
const CALM = 0.25

let mod: Promise<Cuelume | null> | null = null
let memory: boolean | undefined
let demoOn = false
let lastDemo = ""
let lastDemoAt = 0
const watchers = new Set<() => void>()

const calm = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches

/** Sound is on unless the visitor turned it off (the default). */
export function soundOn(): boolean {
  if (memory !== undefined) return memory
  try {
    return localStorage.getItem(KEY) !== "off"
  } catch {
    return true
  }
}

function load(): Promise<Cuelume | null> {
  if (!mod) {
    const src = SRC
    mod = import(/* @vite-ignore */ src).then(
      (m: Cuelume) => {
        m.setVolume(calm() ? CALM : VOLUME)
        m.setEnabled(soundOn())
        return m
      },
      () => null,
    )
  }
  return mod
}

/** A sound for something the visitor just did. Never throws, never waits. */
export function cue(name: Cue, options?: Options) {
  if (!soundOn()) return
  void load().then((m) => m?.play(name, options))
}

/** The show's own sounds: only once the visitor has used the show or turned sound on. */
export function demoCue(name: Cue, options?: Options) {
  if (!demoOn || !soundOn() || !mod) return
  if (name === "type" && calm()) return
  // one moment can be reached by two paths (a step finished by hand, then by its own script): sound it once
  const now = performance.now()
  if (name !== "type" && name === lastDemo && now - lastDemoAt < 400) return
  lastDemo = name
  lastDemoAt = now
  void mod.then((m) => m?.play(name, options))
}

/** The visitor used the show (a step, the arrows, pause): its own sounds may play from now on. */
export function wakeDemo() {
  if (demoOn) return
  demoOn = true
  void load()
  watchers.forEach((f) => f())
}

export function demoAwake(): boolean {
  return demoOn
}

/** The speaker button. Call it from the click itself, so the browser lets audio start. */
export function setSound(on: boolean) {
  memory = on
  try {
    localStorage.setItem(KEY, on ? "on" : "off")
  } catch {
    // storage blocked: the choice lasts for this page
  }
  if (on) demoOn = true
  void load().then((m) => {
    if (!m) return
    m.setEnabled(on)
    if (on) {
      void m.unlock().then(() => m.play("toggle"))
    }
  })
  watchers.forEach((f) => f())
}

export function onSoundChange(f: () => void): () => void {
  watchers.add(f)
  return () => watchers.delete(f)
}

/** Fetch the module on the visitor's first press (pointer or key), so the first sound is not late. */
export function warmOnFirstPress() {
  if (typeof window === "undefined") return
  const go = () => {
    window.removeEventListener("pointerdown", go, true)
    window.removeEventListener("keydown", go, true)
    if (soundOn()) void load()
  }
  window.addEventListener("pointerdown", go, true)
  window.addEventListener("keydown", go, true)
}
