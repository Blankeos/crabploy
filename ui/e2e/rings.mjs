// Focus rings are never cut off: on the screen or sheet in front, each field, button and link is
// focused in turn (Tab, so :focus-visible applies, plus every field directly, which WebKit's Tab
// may skip), and the box its ring draws (outline and offset, or an outer box-shadow) must sit
// inside its nearest ancestor that clips (overflow other than visible). A scroller clips what is
// drawn outside its children, so a 2px ring flush with a sheet's edge was cut in half.
// Returns the problems as text; leaves focus where it was.

/** Runs in the page. "active": the focused element's problem, or null. "fields": focus every
 *  visible field (in the sheet when one is open) and return their problems; the fields are
 *  found in one step, so a page that re-renders meanwhile cannot lose them. */
function inPage(mode) {
  const cutOf = (el) => {
    if (!el || el === document.body || el === document.documentElement) return null;
    const cs = getComputedStyle(el);
    let out = 0;
    if (cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) > 0) {
      out = Math.max(out, parseFloat(cs.outlineWidth) + parseFloat(cs.outlineOffset || "0"));
    }
    if (cs.boxShadow && cs.boxShadow !== "none") {
      for (const sh of cs.boxShadow.split(/,(?![^(]*\))/)) {
        if (/\binset\b/.test(sh)) continue;
        const n = [...sh.matchAll(/(-?\d*\.?\d+)px/g)].map((m) => parseFloat(m[1]));
        const [x = 0, y = 0, blur = 0, spread = 0] = n;
        out = Math.max(out, Math.max(Math.abs(x), Math.abs(y)) + blur + spread);
      }
    }
    if (out <= 0) return null;
    const r = el.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return null;
    const ring = { l: r.left - out, t: r.top - out, r: r.right + out, b: r.bottom + out };
    const name =
      el.id ||
      el.getAttribute("aria-label") ||
      (el.labels && el.labels[0] && el.labels[0].textContent.trim()) ||
      el.textContent.trim().slice(0, 40) ||
      el.tagName.toLowerCase();
    for (let a = el.parentElement; a && a !== document.body && a !== document.documentElement; a = a.parentElement) {
      // The shell and its main pane fill the viewport: their edges are the screen's edges, which
      // the window itself never counted as a clipping ancestor.
      if (a.classList.contains("shell") || a.classList.contains("shell-main")) continue;
      const s = getComputedStyle(a);
      if (s.overflowX === "visible" && s.overflowY === "visible") continue;
      const ar = a.getBoundingClientRect();
      const l = ar.left + a.clientLeft;
      const t = ar.top + a.clientTop;
      const cut = [
        ["left", l - ring.l],
        ["right", ring.r - (l + a.clientWidth)],
        ["top", t - ring.t],
        ["bottom", ring.b - (t + a.clientHeight)],
      ].filter(([, by]) => by > 0.5);
      if (!cut.length) return null;
      const where = typeof a.className === "string" && a.className.trim() ? `.${a.className.trim().split(/\s+/)[0]}` : a.tagName.toLowerCase();
      return `focus ring of "${name}" cut by ${where} (${cut.map(([side, by]) => `${side} ${by.toFixed(1)}px`).join(", ")})`;
    }
    return null;
  };
  if (mode === "active") return cutOf(document.activeElement);
  const root = document.querySelector('[role="dialog"]') || document;
  const fields = [...root.querySelectorAll("input, select, textarea")].filter(
    (el) => el.getClientRects().length > 0 && el.tabIndex >= 0 && !el.disabled && !el.classList.contains("sr-only") && !["hidden", "checkbox", "radio"].includes(el.type)
  );
  // WebKit scrolls a focused field into view a moment later, so a cut counts only if it is still
  // there two frames on. A field the page replaced meanwhile is judged by what it showed at once.
  const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  return (async () => {
    const problems = [];
    for (const el of fields) {
      el.focus();
      let cut = cutOf(el);
      if (cut) {
        await frame();
        if (document.activeElement === el) cut = cutOf(el);
      }
      if (cut) problems.push(cut);
    }
    return problems;
  })();
}

export async function focusRingProblems(page, screen) {
  const before = await page.evaluateHandle(() => document.activeElement);
  const problems = new Set();

  // Tab through what is in front (a sheet traps focus, so only its own controls)
  await page.evaluate(() => document.activeElement && document.activeElement.blur && document.activeElement.blur());
  const seen = new Set();
  for (let i = 0; i < 80; i++) {
    await page.keyboard.press("Tab");
    const key = await page.evaluate(() => {
      const el = document.activeElement;
      if (!el || el === document.body) return "";
      if (!el.dataset.ringKey) el.dataset.ringKey = String(Math.random());
      return el.dataset.ringKey;
    });
    if (!key || seen.has(key)) break;
    seen.add(key);
    const p = await page.evaluate(inPage, "active");
    if (p) problems.add(`${screen}: ${p}`);
  }
  for (const p of await page.evaluate(inPage, "fields")) problems.add(`${screen}: ${p}`);

  await page.evaluate((el) => {
    document.querySelectorAll("[data-ring-key]").forEach((n) => delete n.dataset.ringKey);
    if (el && el !== document.body && el.isConnected && el.focus) el.focus({ preventScroll: true });
    else if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
  }, before);
  await before.dispose();
  return [...problems];
}
