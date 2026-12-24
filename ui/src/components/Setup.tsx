// The server setup checklist (ADR 0043): what is set up, and the few things that are recommended.
// Every row comes from GET /v1/server/setup, which reads the real settings (server.toml,
// server.env, the store) each time; nothing is stored here. On the Server screen it is one closed
// row, "Setup", under the numbers.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Me, type ServerSetup, type SetupItem } from "@/api";
import { Button, Icon } from "@/components/ui-kit";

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

/** "Setup", closed until tapped; next to it, quietly, how many recommended items are not done. */
export function SetupAccordion({ setup, checking, load }: { setup: ServerSetup; checking: boolean; load: () => void }) {
  const [open, setOpen] = useState(false);
  const missing = setup.items.filter((i) => i.recommended && !i.done).length;
  return (
    <div className="setup-acc">
      <h2 className="setup-acc-head">
        <button type="button" className="row row-button" aria-expanded={open} aria-controls="setup-panel" onClick={() => setOpen(!open)}>
          <span className="row-main">
            <span className="row-name">Setup</span>
          </span>
          <span className="row-trail setup-state">
            {missing > 0 && `${missing} recommended`}
            <Icon name={open ? "chevron-up" : "chevron-down"} small />
          </span>
        </button>
      </h2>
      <div className="setup-panel" id="setup-panel" data-open={open || undefined} inert={!open}>
        <div className="setup-panel-body">
          <SetupList setup={setup} />
          <div className="btnrow">
            <Button tone="secondary" disabled={checking} onClick={load}>
              {checking ? "Checking…" : "Check again"}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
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
        {item.tag && <span className="row-meta">{item.tag}</span>}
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
      <div className="setup-more" id={id} data-open={open || undefined} inert={!open}>
        <div className="setup-more-clip">
          <div className="setup-more-body">
            <span className="setup-why">{item.why}</span>
            {item.value && <CopyBox label={item.value.label} what="address" text={item.value.text} />}
            {item.command && (
              <CopyBox
                label={item.command.where === "server" ? "On the server" : "On your computer"}
                what={`command for ${item.command.where === "server" ? "the server" : "your computer"}`}
                text={item.command.text}
              />
            )}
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
        </div>
      </div>
    </>
  );
}

/** A command to run or an address to paste, with a Copy button (`what` names it for a screen
 *  reader). Without a clipboard (plain HTTP), Copy selects the text instead. */
function CopyBox({ label, what, text }: { label: string; what: string; text: string }) {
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
      <span className="setup-where">{label}</span>
      <div className="setup-cmd-box">
        <pre ref={pre} className="setup-cmd-text">
          {text}
        </pre>
        <Button
          tone="ghost"
          size="sm"
          aria-label={`${copied ? "Copied" : "Copy"} the ${what}`}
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
