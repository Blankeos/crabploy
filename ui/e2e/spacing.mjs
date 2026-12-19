// Spacing between blocks (ui/DESIGN.md), on every screen the e2e visits. The token lint keeps
// every margin on the scale; this checks what the browser actually lays out: two blocks stacked
// in a screen, a section, a sheet, a figure or a form are never closer than the smallest block
// gap, and two lines of a row (a name, its address, its meta line) never touch. It caught a note
// sitting flush under a list and a caption touching its figure, which no rule in the CSS did.

/** Problems on the page now, as text: none means every stacked pair has room. */
export async function spacingProblems(page, screen) {
  const found = await page.evaluate(() => {
    const out = [];
    const visible = (el) => {
      const cs = getComputedStyle(el);
      if (cs.position === "absolute" || cs.position === "fixed" || cs.visibility === "hidden") return false;
      if (cs.clip === "rect(0px, 0px, 0px, 0px)" || cs.clipPath === "inset(50%)") return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };
    const name = (el) => `${el.tagName.toLowerCase()}${el.classList.length ? "." + [...el.classList].join(".") : ""} "${(el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 32)}"`;
    // block stacks: the smallest gap between blocks is --space-2 (a figure's parts, a field's
    // label and input); sections use --block-gap, screens --stack-gap
    const BLOCKS = ".page, .page-flow, .page-panel, .section, .sheet-body, .tiles, .tile, .form, .field, .signin, .signin-head, .mem-ring-wrap, .preview-dns";
    // the lines inside one row or banner: --label-gap apart, never touching
    const LINES = ".row-main, .banner-text, .row-end, .row-usage";
    const check = (box, min) => {
      // a display: contents wrapper (a fragment's element) lends its children to the box
      const kids = [];
      const take = (el) => [...el.children].forEach((c) => (getComputedStyle(c).display === "contents" ? take(c) : kids.push(c)));
      take(box);
      const shown = kids.filter(visible);
      for (let i = 1; i < shown.length; i++) {
        const a = shown[i - 1].getBoundingClientRect();
        const b = shown[i].getBoundingClientRect();
        if (b.top < a.bottom - 1) continue; // side by side, or wrapped in a row
        const gap = Math.round(b.top - a.bottom);
        if (gap < min) out.push(`${gap}px between ${name(shown[i - 1])} and ${name(shown[i])} in ${name(box).split(" ")[0]} (at least ${min}px)`);
      }
    };
    // a section spaces its label, list and note --block-gap (12) apart (ui/DESIGN.md); 8 was too
    // loose to see a note sitting 8px under its list
    document.querySelectorAll(BLOCKS).forEach((b) => visible(b) && check(b, b.matches(".section") ? 12 : 8));
    document.querySelectorAll(LINES).forEach((b) => visible(b) && check(b, 2));
    return out;
  });
  return found.map((p) => `${screen}: ${p}`);
}
