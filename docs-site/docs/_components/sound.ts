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
 * - Reduced motion is taken as a wish for a calmer page: everything is quieter, and the keystrokes and the ticks of
 *   output lines are left out.
 * - Terminal output: a very light tick per line, throttled so a burst streams rather than rattles; a warm note for a
 *   success line, a mallet fifth for a warning. A deploy that lands plays a short rising motif ("tun tununun"); the
 *   end of the show plays a fuller one. The motif is the one sound not from cuelume (it has no custom notes): a few
 *   soft oscillator notes, made here.
 */

type Cue = "tap" | "type" | "select" | "toggle" | "open" | "close" | "success" | "navigate" | "ready" | "warning" | "error"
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

/** The visitor used the show (a step, the arrows, pause): its own sounds may play from now on. Call it from the
 *  visitor's own click or key, so the motif's audio can start. */
export function wakeDemo() {
  if (soundOn()) motifAudio()
  if (demoOn) return
  demoOn = true
  void load()
  watchers.forEach((f) => f())
}

// ---- output lines ---------------------------------------------------------------------------------------------

let ticks: number[] = []
const TICK_GAP = 90 // ms: never two ticks closer than this
const TICK_WINDOW = 700 // ms: and no more than TICK_MAX of them in this long
const TICK_MAX = 4

/** A line of terminal output appeared in the show (once the visitor opted in). */
export function demoLine(kind: "out" | "ok" | "warn" | "bad") {
  if (!demoOn || !soundOn() || !mod) return
  if (kind === "out") {
    if (calm()) return
    const now = performance.now()
    ticks = ticks.filter((t) => now - t < TICK_WINDOW)
    if (ticks.length >= TICK_MAX || (ticks.length && now - ticks[ticks.length - 1] < TICK_GAP)) return
    ticks.push(now)
    void mod.then((m) => m?.play("select", { emphasis: "subtle", volume: 0.18 }))
  } else if (kind === "ok") void mod.then((m) => m?.play("ready", { emphasis: "subtle", volume: 0.45 }))
  else if (kind === "warn") void mod.then((m) => m?.play("warning", { emphasis: "subtle", volume: 0.4 }))
  else void mod.then((m) => m?.play("error", { emphasis: "subtle", volume: 0.4 }))
}

// ---- the done motif ---------------------------------------------------------------------------------------------

let fctx: AudioContext | null = null
/** The motif's own audio, made (and resumed) from a click or key of the visitor's. */
function motifAudio(): AudioContext | null {
  try {
    if (!fctx) {
      const C = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
      if (!C) return null
      fctx = new C()
    }
    if (fctx.state === "suspended") void fctx.resume().catch(() => undefined)
    return fctx
  } catch {
    return null
  }
}

const NOTE = { G4: 392, C5: 523.25, E5: 659.25, G5: 783.99, C6: 1046.5, E6: 1318.51 }
/** "tun tununun": one held note, then three quick ones resolving upward. The end of the show: a fuller version that
 *  lands on a soft chord. [frequencies, start s, length s] */
export const MOTIFS = {
  short: [
    [[NOTE.C5], 0, 0.24],
    [[NOTE.E5], 0.27, 0.09],
    [[NOTE.G5], 0.36, 0.09],
    [[NOTE.C6], 0.45, 0.55],
  ],
  full: [
    [[NOTE.G4], 0, 0.26],
    [[NOTE.C5], 0.29, 0.09],
    [[NOTE.E5], 0.38, 0.09],
    [[NOTE.G5], 0.47, 0.09],
    [[NOTE.C6, NOTE.E6, NOTE.G5], 0.57, 0.9],
  ],
} as const

/** The motif for a deploy that went live ("short") or the end of the show ("full"). Never loud; silent until opted in. */
export function demoMotif(which: keyof typeof MOTIFS) {
  if (!demoOn || !soundOn()) return
  const c = fctx
  if (!c || c.state !== "running") return
  try {
    const out = c.createGain()
    out.gain.value = (calm() ? CALM : VOLUME) * 0.16
    const soft = c.createBiquadFilter()
    soft.type = "lowpass"
    soft.frequency.value = 2600
    soft.connect(out).connect(c.destination)
    const t0 = c.currentTime + 0.02
    for (const [freqs, at, len] of MOTIFS[which]) {
      for (const f of freqs) {
        for (const [type, mult, level] of [["triangle", 1, 1], ["sine", 2, 0.22]] as const) {
          const o = c.createOscillator()
          o.type = type
          o.frequency.value = f * mult
          const g = c.createGain()
          const start = t0 + at
          g.gain.setValueAtTime(0, start)
          g.gain.linearRampToValueAtTime(level / freqs.length ** 0.5, start + 0.008)
          g.gain.exponentialRampToValueAtTime(0.0001, start + len + 0.25)
          o.connect(g).connect(soft)
          o.start(start)
          o.stop(start + len + 0.3)
        }
      }
    }
  } catch {
    // never let a sound get in the way
  }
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
  if (on) {
    demoOn = true
    motifAudio()
  } else void fctx?.suspend().catch(() => undefined)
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
