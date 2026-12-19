// Where to go after signing in, when a preview sent the browser here (ADR 0043). The daemon's
// /preview-access sends a signed-out browser to `/?next=/preview-access?to=...`; the sign-in
// (password here, or a round trip through Google or GitHub) then comes back to it. Only that one
// path is ever followed, so `next` can never send anyone to another site.
const KEY = "crabploy.next";
const ALLOWED = "/preview-access?";

/** Keep `?next=` from this page's address for after the sign-in. Call before the first render. */
export function captureNext() {
  const next = new URLSearchParams(window.location.search).get("next");
  if (next && next.startsWith(ALLOWED)) {
    try {
      sessionStorage.setItem(KEY, next);
    } catch {
      // storage off: the person lands on the dashboard instead
    }
  }
}

/** The kept place, once (it is removed). */
export function takeNext(): string | null {
  try {
    const next = sessionStorage.getItem(KEY);
    sessionStorage.removeItem(KEY);
    return next && next.startsWith(ALLOWED) ? next : null;
  } catch {
    return null;
  }
}
