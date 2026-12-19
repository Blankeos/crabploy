// The server setup checklist (ADR 0043): what is set up and what is recommended. Every row comes
// from GET /v1/server/setup, which reads the real settings (server.toml, server.env, the store)
// each time; nothing is stored here except which list of open items you dismissed on this device.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Me, type ServerSetup, type SetupItem } from "@/api";
import { Button, Icon } from "@/components/ui-kit";
import { Link } from "@/router";

/** Owner and Admins see the checklist (the `ServerSetup` permission). */
export function seesSetup(me: Me) {
  return me.role === "owner" || me.role === "admin";
}

export function useSetup(me: Me) {
  const [setup, setSetup] = useState<ServerSetup | null>(null);
  const [checking, setChecking] = useState(false);
  const load = useCallback(() => {
    if (!seesSetup(me)) return;
    setChecking(true);
    api
      .serverSetup()
      .then(setSetup, () => setSetup(null))
      .finally(() => setChecking(false));
  }, [me]);
  useEffect(load, [load]);
  return { setup, checking, load };
}

export function setupCount(s: ServerSetup) {
  return { done: s.items.filter((i) => i.done).length, total: s.items.length };
}

/** The rows, done first is not useful: keep the server's order, which goes from most to least important. */
export function SetupList({ setup }: { setup: ServerSetup }) {
  return (
    <ul className="list" aria-label="Server setup">
      {setup.items.map((i) => (
        <li key={i.id}>
          <SetupRow item={i} />
        </li>
      ))}
    </ul>
  );
}

/** One row: its mark, a short title and a short state. A row that is not done opens on a tap to
 *  one line of why, the command to run with Copy, and the docs; a done row is just its state. */
function SetupRow({ item }: { item: SetupItem }) {
  const [open, setOpen] = useState(false);
  const id = `setup-${item.id}`;
  const head = (
    <>
      <span className="setup-mark" aria-hidden="true">
        {item.done && <Icon name="check" small />}
      </span>
      <span className="row-main">
        <span className="row-name">{item.title}</span>
      </span>
      <span className="row-trail setup-state">
        <span className="sr-only">{item.done ? "Done: " : "Not done: "}</span>
        {item.status}
        {!item.done && <Icon name={open ? "chevron-up" : "chevron-down"} small />}
      </span>
    </>
  );
  if (item.done) {
    return (
      <div className="row setup-row" data-done="true">
        {head}
      </div>
    );
  }
  return (
    <>
      <button type="button" className="row row-button setup-row" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
        {head}
      </button>
      {open && (
        <div className="setup-more" id={id}>
          <span className="setup-why">{item.why}</span>
          {item.command && <Command where={item.command.where} text={item.command.text} />}
          <span className="setup-links">
            {item.link && (
              <a className="link" href={item.link.url} target="_blank" rel="noreferrer noopener">
                {item.link.label}
              </a>
            )}
            <a className="link" href={item.docs} target="_blank" rel="noreferrer noopener">
              Docs
            </a>
          </span>
        </div>
      )}
    </>
  );
}

/** A command to run, with a Copy button. Without a clipboard (plain HTTP), Copy selects the text instead. */
function Command({ where, text }: { where: "server" | "computer"; text: string }) {
  const [copied, setCopied] = useState(false);
  const pre = useRef<HTMLPreElement>(null);
  const select = () => {
    const r = document.createRange();
    if (!pre.current) return;
    r.selectNodeContents(pre.current);
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(r);
  };
  const copy = () => {
    if (!navigator.clipboard) return select();
    navigator.clipboard.writeText(text).then(
      () => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1600);
      },
      select,
    );
  };
  return (
    <div className="setup-cmd">
      <span className="setup-where">{where === "server" ? "On the server" : "On your computer"}</span>
      <div className="setup-cmd-box">
        <pre ref={pre} className="setup-cmd-text">
          {text}
        </pre>
        <Button
          tone="ghost"
          size="sm"
          aria-label={`${copied ? "Copied" : "Copy"} the command for ${where === "server" ? "the server" : "your computer"}`}
          onClick={copy}
        >
          <Icon name={copied ? "check" : "copy"} small />
          <span aria-hidden="true">{copied ? "Copied" : "Copy"}</span>
        </Button>
        <span className="sr-only" aria-live="polite">
          {copied ? "Copied" : ""}
        </span>
      </div>
    </div>
  );
}

const DISMISS_KEY = "crabploy.setup.dismissed";

/**
 * The small "3 of 5 set up" entry on the Apps list. It goes away when everything is done, or
 * when dismissed; dismissing remembers which items were open, so a newly added item shows it again.
 */
export function SetupNudge({ me }: { me: Me }) {
  const { setup } = useSetup(me);
  const [dismissed, setDismissed] = useState(() => {
    try {
      return localStorage.getItem(DISMISS_KEY) ?? "";
    } catch {
      return "";
    }
  });
  if (!setup) return null;
  const open = setup.items.filter((i) => !i.done).map((i) => i.id);
  const key = open.join(",");
  if (open.length === 0 || dismissed === key) return null;
  const { done, total } = setupCount(setup);
  const dismiss = () => {
    try {
      localStorage.setItem(DISMISS_KEY, key);
    } catch {
      /* private mode: dismiss for this visit only */
    }
    setDismissed(key);
  };
  return (
    <div className="setup-nudge" role="status">
      <Link to="/server" className="setup-nudge-link">
        <span className="setup-nudge-title">{`${done} of ${total} set up`}</span>
        <Icon name="chevron-right" small />
      </Link>
      <button type="button" className="iconbtn" aria-label="Hide the setup reminder" title="Hide" onClick={dismiss}>
        <Icon name="x" />
      </button>
    </div>
  );
}
