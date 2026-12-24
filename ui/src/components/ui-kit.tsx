// The dashboard's components, after the doop canvas (StatusDot, Chip, Button, Banner, TopBar,
// IconButton, SearchField, FilterPill, SectionLabel, Brand). Styles live in styles/app.css.
import { Fragment, type ButtonHTMLAttributes, type ComponentProps, type ReactNode } from "react";
import { ICONS, type IconName } from "@/icon-paths";

export type Tone = "ok" | "warn" | "off" | "bad";

export function Icon({ name, small, label }: { name: IconName; small?: boolean; label?: string }) {
  return (
    <svg
      className={small ? "icon-sm" : "icon"}
      viewBox="0 0 24 24"
      aria-hidden={label ? undefined : true}
      role={label ? "img" : undefined}
      aria-label={label}
      dangerouslySetInnerHTML={{ __html: ICONS[name] }}
    />
  );
}

export function StatusDot({ tone }: { tone: Tone }) {
  return <span className="dot" data-tone={tone} aria-hidden="true" />;
}

/** The service's color circle, the same palette Logs uses (index in the app's service list). */
export function ServiceDot({ index }: { index: number }) {
  return <span className="svc-dot" data-svc={index % 4} aria-hidden="true" />;
}

export function Chip({
  tone = "neutral",
  mono,
  svc,
  children,
}: {
  tone?: Tone | "neutral";
  mono?: boolean;
  svc?: number;
  children: ReactNode;
}) {
  return (
    <span className="chip" data-tone={tone} data-mono={mono ? "true" : undefined}>
      {svc !== undefined && <ServiceDot index={svc} />}
      {children}
    </span>
  );
}

type BtnProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  tone?: "primary" | "secondary" | "ghost" | "danger";
  size?: "md" | "sm";
  block?: boolean;
  /** A quiet button that opens something destructive: red text. Its confirm button is `tone="danger"`. */
  danger?: boolean;
};

export function Button({ tone = "primary", size = "md", block, danger, className, ...rest }: BtnProps) {
  return (
    <button
      type="button"
      className={["btn", className].filter(Boolean).join(" ")}
      data-tone={tone === "primary" ? undefined : tone}
      data-size={size === "md" ? undefined : size}
      data-block={block ? "true" : undefined}
      data-danger={danger || undefined}
      {...rest}
    />
  );
}

export function IconButton({ icon, label, onClick, href, pressed }: { icon: IconName; label: string; onClick?: () => void; href?: string; pressed?: boolean }) {
  if (href) {
    return (
      <a className="iconbtn" href={href} target="_blank" rel="noreferrer noopener" aria-label={label} title={label}>
        <Icon name={icon} />
      </a>
    );
  }
  return (
    <button type="button" className="iconbtn" aria-label={label} title={label} aria-pressed={pressed} onClick={onClick}>
      <Icon name={icon} />
    </button>
  );
}

/** Every dropdown: the native select with the app's own chevron, as far from the edge as its text. */
export function Select(props: ComponentProps<"select">) {
  return (
    <span className="select">
      <select {...props} />
      <Icon name="chevron-down" small />
    </span>
  );
}

export function Banner({
  tone = "bad",
  title,
  children,
  action,
  actionLabel,
  onAction,
}: {
  tone?: "bad" | "warn" | "ok";
  title: string;
  children?: ReactNode;
  action?: string;
  /** The action's accessible name when its visible word is short ("Add" → "Add STRIPE_KEY"). */
  actionLabel?: string;
  onAction?: () => void;
}) {
  return (
    <div className="banner" data-tone={tone === "bad" ? undefined : tone} role={tone === "bad" ? "alert" : "status"}>
      <div className="banner-text">
        <div className="banner-title">{title}</div>
        {children && <div className="banner-body">{children}</div>}
      </div>
      {action && (
        <button type="button" className="banner-act" aria-label={actionLabel} onClick={onAction}>
          {action}
        </button>
      )}
    </div>
  );
}

export function TopBar({
  title,
  sub,
  onBack,
  trail,
}: {
  title: string;
  sub?: ReactNode;
  onBack?: () => void;
  trail?: ReactNode;
}) {
  return (
    <header className="topbar">
      {onBack && (
        <div className="topbar-back">
          <IconButton icon="chevron-left" label="Back" onClick={onBack} />
        </div>
      )}
      <div className="topbar-text">
        <h1 className="topbar-title">{title}</h1>
        {sub && <div className="topbar-sub">{sub}</div>}
      </div>
      {trail && <div className="topbar-trail">{trail}</div>}
    </header>
  );
}

export function SearchField({
  value,
  onChange,
  placeholder,
  label,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  label: string;
}) {
  return (
    <label className="search">
      <Icon name="search" />
      <span className="sr-only">{label}</span>
      <input type="search" value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
    </label>
  );
}

export function FilterPill({
  on,
  label,
  count,
  svc,
  onClick,
}: {
  on: boolean;
  label: string;
  count?: number;
  /** For a service pill: its index in the app's service list, for the Logs color circle. */
  svc?: number;
  onClick: () => void;
}) {
  return (
    <button type="button" className="pill" aria-pressed={on} onClick={onClick}>
      {svc !== undefined && <ServiceDot index={svc} />}
      {label}
      {count !== undefined && <span className="pill-count">{count}</span>}
    </button>
  );
}

/** A row of [`Facts`]: the label, then its value. `false` or `null` leaves the row out. */
export type Fact = [label: ReactNode, value: ReactNode] | false | null | undefined;

/** Facts about one thing, a label and its value per row (Backups, an app's details). Every such
 *  list in the dashboard is this one, so the rhythm is the same everywhere: one row gap, label
 *  and value on one baseline, and a long value (a bucket host, an image, an email) wraps. */
export function Facts({ rows, label }: { rows: Fact[]; label?: string }) {
  return (
    <dl className="facts" aria-label={label}>
      {rows.filter((r): r is [ReactNode, ReactNode] => !!r).map(([k, v], i) => (
        <Fragment key={i}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </Fragment>
      ))}
    </dl>
  );
}

/** A section of a screen (ui/DESIGN.md): its label, an optional quiet note at the label's end, and
 *  its blocks one `--block-gap` apart. Sections are `--section-gap` apart. Every titled part of a
 *  screen is one of these, so a label, a list and the note under it are spaced the same everywhere. */
export function Section({ id, title, note, label, children }: { id: string; title: ReactNode; note?: ReactNode; label?: string; children: ReactNode }) {
  return (
    <section className="section" aria-labelledby={label ? undefined : id} aria-label={label}>
      <SectionLabel note={note}>
        <span id={id}>{title}</span>
      </SectionLabel>
      {children}
    </section>
  );
}

/** A figure (ui/DESIGN.md): what it measures, the number now in large type with its unit small
 *  beside it, then what draws it (a meter, a sparkline) and one quiet line under that. `wide`
 *  spans the whole row of figures. */
export function Figure({ label, value, note, wide, children }: { label: string; value: string | null; note?: ReactNode; wide?: boolean; children?: ReactNode }) {
  // "12.5%" → 12.5 and %, "540 KB" → 540 and KB: the number reads first, the unit stays quiet
  const m = value?.match(/^([<>~]?[\d.,]+)\s*(.*)$/);
  return (
    <div className="tile" data-wide={wide || undefined}>
      <span className="tile-label">{label}</span>
      <span className="tile-figure">
        {value === null ? "–" : m ? <>{m[1]}{m[2] && <span className="tile-unit">{m[2]}</span>}</> : value}
      </span>
      {children}
      {note && <span className="tile-note">{note}</span>}
    </div>
  );
}

export function SectionLabel({ children, note }: { children: ReactNode; note?: ReactNode }) {
  return (
    <h2 className="label">
      <span>{children}</span>
      {note && <span className="label-note">{note}</span>}
    </h2>
  );
}

export function Brand({ name }: { name?: string }) {
  return (
    <div className="brand">
      <picture>
        <source srcSet="/img/crabploy-mark-red-dark.svg" media="(prefers-color-scheme: dark)" />
        <img src="/img/crabploy-mark-red.svg" alt="Crabploy" width={32} height={20} />
      </picture>
      {name && <span className="brand-name">{name}</span>}
    </div>
  );
}
