// Bottom sheet for confirmations, on vaul (Radix Dialog underneath: focus trap, aria-modal,
// labelled title, Esc and a close button, focus returns to the trigger). Vaul gives the native
// feel: a drag handle, 1:1 finger tracking, velocity fling to dismiss, a damped snap, and the
// backdrop fading with the drag; content scrolls inside without fighting the drag. Fluid
// Functionalism has no sheet primitive, so this is the one piece not built on it (ADR 0035).
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Drawer } from "vaul";

export function Sheet({
  open,
  onOpenChange,
  title,
  description,
  children,
  initialFocus,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: ReactNode;
  children: ReactNode;
  /** Focus this element only after the sheet has settled (so the keyboard does not jump it). */
  initialFocus?: React.RefObject<HTMLElement | null>;
}) {
  const reduce = usePrefersReducedMotion();
  return (
    <Drawer.Root
      open={open}
      onOpenChange={onOpenChange}
      repositionInputs={false}
      onAnimationEnd={(isOpen) => {
        if (isOpen) initialFocus?.current?.focus({ preventScroll: true });
      }}
    >
      <Drawer.Portal>
        <Drawer.Overlay className="sheet-overlay" data-reduce={reduce ? "true" : undefined} />
        <Drawer.Content
          className="sheet"
          data-reduce={reduce ? "true" : undefined}
          onOpenAutoFocus={(e) => {
            // Keep focus off the text field until the sheet settles (onAnimationEnd above).
            if (initialFocus) e.preventDefault();
          }}
        >
          <Drawer.Handle className="sheet-handle" />
          {/* Tab past the last control goes back to the first without scrolling to it (Radix's focus
              trap asks for that), which left it hidden above a scrolled sheet. Centred: WebKit's
              "nearest" leaves a control alone when only its focus ring is cut off. */}
          <div className="sheet-body" onKeyUp={(e) => e.key === "Tab" && (e.target as Element).scrollIntoView({ block: "center" })}>
            <Drawer.Title className="sheet-title">{title}</Drawer.Title>
            {description ? (
              <Drawer.Description className="sheet-desc">{description}</Drawer.Description>
            ) : (
              <Drawer.Description className="sr-only">{title}</Drawer.Description>
            )}
            {children}
          </div>
        </Drawer.Content>
      </Drawer.Portal>
    </Drawer.Root>
  );
}

export function usePrefersReducedMotion() {
  const query = "(prefers-reduced-motion: reduce)";
  const [reduce, setReduce] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const m = window.matchMedia(query);
    const on = () => setReduce(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  return reduce;
}

/** A text field the destroy sheet focuses once it has settled. */
export function useSettledFocus<T extends HTMLElement>() {
  return useRef<T>(null);
}
