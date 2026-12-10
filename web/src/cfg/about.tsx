// About: the version that runs, whether a newer one is out, and installing it when the program
// can replace itself (a restart interrupts every mux for a few seconds: only on a click).
import { useEffect, useState } from "react";
import { ago } from "../ui";
import { Card, Row, TogF } from "./ui";

interface Update {
  current: string;
  latest: string | null;
  newer: boolean;
  checked: number | null;
  error: string | null;
  can_install: boolean;
  how: string;
  checking: boolean;
  /** built from the sources of a fork: where from, and what came on that branch since */
  source?: {
    repo: string;
    branch: string;
    commit: string;
    built: string;
    behind: number | null;
    changes: string[];
    head: string | null;
    command: string;
  };
}

function SourceRows({ u }: { u: Update }) {
  const s = u.source!;
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(s.command);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      /* the command stays there to select */
    }
  };
  return (
    <>
      <Row
        label="Built from source"
        hint={`${s.repo}, branch ${s.branch}${s.commit ? `, commit ${s.commit.slice(0, 7)}` : ""}${s.built ? `, on ${s.built}` : ""}`}
      >
        {s.behind != null &&
          (s.behind > 0 ? (
            <span className="pill warn">
              {s.behind} new commit{s.behind > 1 ? "s" : ""}
            </span>
          ) : (
            <span className="pill ok">up to date</span>
          ))}
      </Row>
      {!!s.behind && s.changes.length > 0 && (
        <div className="set-row wide">
          <div>
            <div className="set-label">
              New on {s.branch} since this build
              {s.head ? ` (now at ${s.head})` : ""}
            </div>
            <ul className="hint source-changes">
              {s.changes.map((c, i) => (
                <li key={i}>{c}</li>
              ))}
            </ul>
          </div>
        </div>
      )}
      <div className="set-row wide">
        <div style={{ minWidth: 0, flex: 1 }}>
          <div className="set-label">{s.behind ? "Update" : "Build again"}</div>
          <div className="hint">
            on this machine, as root: builds the branch as it is now and starts
            it (every mux stops for a few seconds); the config stays
          </div>
          <div className="set-inline" style={{ marginTop: 6 }}>
            <code className="mono source-command">{s.command}</code>
            <button type="button" className="btn" onClick={copy}>
              {copied ? "Copied" : "Copy"}
            </button>
          </div>
        </div>
      </div>
    </>
  );
}

export function useUpdate(): [Update | null, (u: Update) => void] {
  const [u, setU] = useState<Update | null>(null);
  useEffect(() => {
    let live = true;
    const ask = async () => {
      try {
        const r = await fetch("./api/update");
        if (r.ok && live) setU((await r.json()) as Update);
      } catch {
        /* asked again later */
      }
    };
    ask();
    const t = setInterval(ask, 10 * 60 * 1000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, []);
  return [u, setU];
}

export function AboutPage() {
  const [u, setU] = useUpdate();
  const [busy, setBusy] = useState("");
  const [said, setSaid] = useState("");
  const check = async () => {
    setBusy("check");
    setSaid("");
    try {
      const r = await fetch("./api/update/check", { method: "POST" });
      if (r.ok) setU((await r.json()) as Update);
    } catch {
      setSaid("The look failed.");
    }
    setBusy("");
  };
  const install = async () => {
    if (
      !window.confirm(
        `Install version ${u?.latest} and start it now? Every mux run here stops for a few seconds.`,
      )
    )
      return;
    setBusy("install");
    setSaid("");
    try {
      const r = await fetch("./api/update/install", { method: "POST" });
      setSaid(await r.text());
      // the new version answers in a few seconds
      if (r.ok) setTimeout(() => location.reload(), 9000);
    } catch {
      setSaid("The installation failed.");
    }
    setBusy("");
  };
  const src = u?.source;
  return (
    <Card
      title="DABforge"
      note={
        src
          ? "The version that runs here, built from the sources of a fork, and what came on its branch since."
          : "The version that runs here, and newer ones."
      }
    >
      <Row
        label={`Version ${u?.current ?? "…"}`}
        hint={
          u?.checked
            ? `looked for a newer one ${ago(u.checked)}${u.error ? `: ${u.error}` : ""}`
            : u?.checking
              ? "looks for a newer one soon after it starts, then twice a day"
              : "does not look for newer versions by itself"
        }
      >
        <span className="set-inline">
          {src ? null : u?.newer ? (
            <span className="pill warn">version {u.latest} is out</span>
          ) : u?.latest ? (
            <span className="pill ok">the newest</span>
          ) : null}
          <button
            type="button"
            className="btn"
            disabled={busy !== ""}
            onClick={check}
          >
            {busy === "check" ? (
              <span className="busy">
                <span className="spin" aria-hidden="true" /> Looking…
              </span>
            ) : (
              "Look now"
            )}
          </button>
        </span>
      </Row>
      {u && src && <SourceRows u={u} />}
      {u?.newer && !src && (
        <Row
          label={`Install version ${u.latest}`}
          hint={
            u.can_install
              ? "downloaded from the releases, its signature and checksum checked; every mux run here stops for a few seconds while the new version starts"
              : u.how
          }
        >
          {u.can_install && (
            <button
              type="button"
              className="btn primary"
              disabled={busy !== ""}
              onClick={install}
            >
              {busy === "install" ? "Installing…" : "Install and restart"}
            </button>
          )}
        </Row>
      )}
      {said && (
        <div className="set-row wide">
          <div className="hint">{said}</div>
        </div>
      )}
      <Row
        label="Look for newer versions"
        hint={
          src
            ? `twice a day, at the commits of ${src.branch} on GitHub; nothing is installed without you`
            : "twice a day, at the releases on GitHub; nothing is installed without your click"
        }
      >
        <TogF p={["web", "update_check"]} def />
      </Row>
    </Card>
  );
}
