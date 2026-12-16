import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { alertsFor, favicon, pulse, rippleFrames, tabTitle, type Alert, type Seen } from "./alerts";
import type { MachineView } from "./fleet";
import { loadNotify, route, saveNotify, type Notify } from "./notify";

export type DesktopStatus = "unsupported" | "blocked" | "ask" | "allowed";

const supported = () => typeof Notification === "function";

export interface News {
  n: number;
  alerts: Alert[];
}

export function useAlerts(machines: MachineView[], synced: boolean, onOpen: (terminal: string) => void) {
  const [notify, setNotify] = useState(loadNotify);
  const [permission, setPermission] = useState(() => (supported() ? Notification.permission : undefined));
  const desktop: DesktopStatus = !supported() ? "unsupported" : permission === "denied" ? "blocked" : permission === "granted" ? "allowed" : "ask";

  const open = useRef(onOpen);
  useEffect(() => {
    open.current = onOpen;
  });

  const seen = useRef<Seen>(undefined);
  const [spoken, setSpoken] = useState("");
  const [news, setNews] = useState<News>();
  const raised = useRef<Notification[]>([]);
  useEffect(() => {
    if (!synced) return;
    const next = alertsFor(seen.current, machines);
    seen.current = next.seen;
    if (next.alerts.length === 0) return;
    const said = next.alerts.map((a) => `${a.title}: ${a.body}`).join(". ");
    setSpoken((last) => (last.trim() === said && !last.endsWith("\u00a0") ? `${said}\u00a0` : said));
    const to = route({ visible: document.visibilityState === "visible", focused: document.hasFocus() }, notify, desktop === "allowed");
    if (to === "card") setNews((last) => ({ n: (last?.n ?? 0) + 1, alerts: next.alerts }));
    if (to !== "desktop") return;
    for (const alert of next.alerts) {
      try {
        const shown = new Notification(alert.title, { body: alert.body, tag: alert.tag, icon: favicon(alert.glyph) });
        raised.current.push(shown);
        shown.onclick = () => {
          window.focus();
          open.current(alert.terminal);
          shown.close();
        };
      } catch {
      }
    }
  }, [machines, synced, notify, desktop]);

  useLayoutEffect(() => {
    const back = () => {
      for (const shown of raised.current.splice(0)) shown.close();
    };
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
  }, []);

  const now = useMemo(() => pulse(machines), [machines]);
  const title = tabTitle(now);
  useEffect(() => {
    document.title = title;
  }, [title]);

  useEffect(() => {
    let link = document.head.querySelector<HTMLLinkElement>("link[rel=icon]");
    if (!link) {
      link = document.createElement("link");
      link.rel = "icon";
      document.head.append(link);
    }
    const icon = link;
    icon.href = favicon(now.glyph);
    const still = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
    if (now.glyph !== "working" || still) return;
    let frame = 0;
    const timer = setInterval(() => {
      frame = (frame + 1) % rippleFrames.length;
      icon.href = favicon("working", rippleFrames[frame]);
    }, 400);
    return () => clearInterval(timer);
  }, [now.glyph]);

  const onChoose = useCallback(
    (change: Partial<Notify>) => {
      void (async () => {
        if (change.desktop && desktop !== "allowed") {
          if (desktop !== "ask") return;
          const answer = await Notification.requestPermission();
          setPermission(answer);
          if (answer !== "granted") return;
        }
        setNotify((was) => {
          const now = { ...was, ...change };
          saveNotify(now);
          return now;
        });
      })();
    },
    [desktop],
  );

  return { notify, desktop, onChoose, spoken, news };
}

export function Announcer({ spoken }: { spoken: string }) {
  return (
    <p aria-live="polite" aria-atomic="true" data-announcer="" className="sr-only">
      {spoken}
    </p>
  );
}

export const blockedHint: Partial<Record<DesktopStatus, string>> = {
  blocked: "Blocked for this site: allow notifications in the browser's site settings.",
  unsupported: "This browser has no desktop alerts for a page.",
};

export function Choice({ label, checked, disabled, onChange, land, children }: { label: string; checked: boolean; disabled: boolean; onChange: (on: boolean) => void; land?: string; children: ReactNode }) {
  return (
    <button
      type="button"
      role="switch"
      data-land={land}
      aria-label={label}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="group flex w-full items-start gap-3 rounded-lg px-2.5 py-2 text-left hover:bg-neutral-800/70 focus-visible:outline-2 focus-visible:outline-sky-400 disabled:hover:bg-transparent"
    >
      <span className="min-w-0 flex-1">
        <span className="block font-medium group-disabled:text-neutral-500">{label}</span>
        <span className="mt-0.5 block text-xs leading-4 text-neutral-400">{children}</span>
      </span>
      <span
        aria-hidden="true"
        className={`mt-0.5 flex h-5 w-9 shrink-0 items-center rounded-full p-0.5 transition-colors group-disabled:opacity-40 ${checked ? "justify-end bg-sky-400" : "justify-start bg-neutral-700"}`}
      >
        <span className={`size-4 rounded-full shadow ${checked ? "bg-neutral-950" : "bg-neutral-400"}`} />
      </span>
    </button>
  );
}
