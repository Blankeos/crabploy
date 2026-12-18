import { createSignal, onCleanup } from "solid-js"
import { cue } from "./sound"
import { DrawnCheck, Icon } from "./icons"

/*
 * One way to copy a command, used everywhere on the landing page.
 *
 * - `copyText` uses the async clipboard API where the page allows it (https, localhost).
 * - On an insecure page (the http preview) and on older iOS Safari it falls back to a hidden textarea and
 *   `execCommand("copy")`, done the iOS-safe way (editable, 16px so the page does not zoom, selection range set).
 *   The selection is removed afterwards, so no highlight or selection handles are left on the visible text.
 * - It never leaves the visible command selected. If both methods fail, the button says so instead.
 *
 * This is the only copy button implementation on the site (hero install box, the four-step commands, the slideshow
 * windows). The two copy buttons the docs framework draws (code blocks and "Copy page") are restyled in theme.css so
 * they play the same morph: the clipboard shrinks out, the check grows in and draws itself, then it goes back.
 */

export async function copyText(text: string): Promise<boolean> {
  // The fallback must run inside the tap, so only await when the async API is really there.
  if (typeof navigator !== "undefined" && navigator.clipboard && typeof window !== "undefined" && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text)
      return true
    } catch {
      // Permission refused or no focus: try the fallback below.
    }
  }
  return legacyCopy(text)
}

function legacyCopy(text: string): boolean {
  const doc = document
  const active = doc.activeElement as HTMLElement | null
  const ta = doc.createElement("textarea")
  ta.value = text
  ta.setAttribute("aria-hidden", "true")
  ta.setAttribute("tabindex", "-1")
  ta.style.cssText =
    "position:fixed;top:0;left:0;width:2em;height:2em;padding:0;border:0;outline:0;box-shadow:none;background:transparent;opacity:0;font-size:16px;pointer-events:none;"
  doc.body.appendChild(ta)
  let ok = false
  try {
    ta.contentEditable = "true"
    ta.readOnly = false
    ta.focus({ preventScroll: true })
    ta.select()
    ta.setSelectionRange(0, text.length)
    const sel = window.getSelection()
    if (sel) {
      const r = doc.createRange()
      r.selectNodeContents(ta)
      sel.removeAllRanges()
      sel.addRange(r)
      ta.setSelectionRange(0, text.length)
    }
    ok = doc.execCommand("copy")
  } catch {
    ok = false
  } finally {
    window.getSelection()?.removeAllRanges()
    ta.blur()
    doc.body.removeChild(ta)
    if (active && typeof active.focus === "function") {
      try {
        active.focus({ preventScroll: true })
      } catch {
        // ignore
      }
    }
    window.getSelection()?.removeAllRanges()
  }
  return ok
}

export type CopyState = "idle" | "done" | "fail"

/** A copy action with a state that goes back to "idle" after about two seconds. */
export function useCopy(getText: () => string) {
  const [state, setState] = createSignal<CopyState>("idle")
  let timer: number | undefined
  onCleanup(() => window.clearTimeout(timer))
  const run = async () => {
    const text = getText().trim()
    const ok = text ? await copyText(text) : false
    setState(ok ? "done" : "fail")
    if (ok) cue("success", { emphasis: "subtle" })
    window.clearTimeout(timer)
    timer = window.setTimeout(() => setState("idle"), ok ? 2000 : 3500)
    return ok
  }
  return { state, run }
}

const LABEL: Record<CopyState, string> = { idle: "Copy", done: "Copied", fail: "Hold to copy" }

/**
 * The copy button: a clipboard icon with the word "Copy" next to it. After a successful copy the icon turns into
 * a check and the word says "Copied" for about two seconds. `variant="ghost"` is the quiet style inside terminal frames.
 */
export function CopyButton(props: { copy: { state: () => CopyState; run: () => Promise<boolean> }; variant?: "solid" | "ghost"; label?: string }) {
  const s = () => props.copy.state()
  return (
    <button
      type="button"
      class={`cp-copy ${props.variant === "ghost" ? "cp-copy--ghost" : ""}`}
      data-state={s()}
      aria-label={props.label ?? "Copy command"}
      onClick={(e) => {
        e.stopPropagation()
        void props.copy.run()
      }}
    >
      <span class="cp-copy__ico" aria-hidden="true">
        <Icon name="copy" class="cp-ico-copy" />
        <DrawnCheck class="cp-ico-check" />
      </span>
      <span class="cp-copy__label" aria-live="polite">
        <span class="cp-l cp-l--idle" aria-hidden={s() !== "idle"}>
          {LABEL.idle}
        </span>
        <span class="cp-l cp-l--done" aria-hidden={s() !== "done"}>
          {LABEL.done}
        </span>
        <span class="cp-l cp-l--fail" aria-hidden={s() !== "fail"}>
          {LABEL.fail}
        </span>
      </span>
    </button>
  )
}
