import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useRef, type MouseEvent } from "react";
import { machineQuery } from "./api";
import { branchOf, locate, type MachineView } from "./fleet";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { TerminalPane } from "./TerminalPane";

export const BoardPeeking = createContext<{ peeked?: string; peek: (terminal: string) => void } | undefined>(undefined);

export const usePeeking = () => useContext(BoardPeeking);

export function peekOnClick(peeking: ReturnType<typeof usePeeking>, terminal: string) {
  if (!peeking) return undefined;
  return (event: MouseEvent) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    peeking.peek(terminal);
  };
}

export const PEEKS = { "data-peeks": "" } as const;

export function BoardPeek({ terminal, machines, onClose }: { terminal: string; machines: MachineView[]; onClose: () => void }) {
  const { data: here } = useQuery(machineQuery);
  const panel = useRef<HTMLElement>(null);
  const found = locate(machines, terminal);
  const opener = useRef<Element | null>(null);
  const shown = found !== undefined;
  useEffect(() => {
    if (!shown) return;
    opener.current = document.activeElement;
    panel.current?.querySelector<HTMLElement>("a[href], button")?.focus();
  }, [terminal, shown]);
  useEffect(
    () => () => {
      const back = opener.current;
      const lost = document.activeElement === null || document.activeElement === document.body;
      if (lost && back instanceof HTMLElement && back.isConnected) back.focus();
    },
    [],
  );
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    const onKeyInside = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !(event.target instanceof Node) || !panel.current?.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    const onPress = (event: PointerEvent) => {
      const target = event.target as Element | null;
      if (panel.current?.contains(target) || target?.closest?.("[data-peeks]")) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keydown", onKeyInside, true);
    document.addEventListener("pointerdown", onPress);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keydown", onKeyInside, true);
      document.removeEventListener("pointerdown", onPress);
    };
  }, [onClose]);
  if (!found) return null;
  return (
    <aside
      ref={panel}
      aria-label={`Peek at ${found.name} in ${found.workspace.name}`}
      className="absolute inset-y-0 right-0 z-30 flex w-full flex-col border-l border-neutral-800 bg-neutral-950 shadow-2xl shadow-black/60 md:w-peek"
    >
      <div className="flex items-center gap-3 border-b border-neutral-800 px-4 py-2.5">
        <p className={`flex shrink-0 items-center gap-2 text-xs font-medium ${glyphText[found.glyph]}`}>
          <StateGlyph glyph={found.glyph} />
          <StateLabel of={found} />
        </p>
        <p className="min-w-0 flex-1 truncate text-sm">
          <span className="text-neutral-400">{found.workspace.name} /</span> <span className="font-semibold text-neutral-50">{found.name}</span>
          <span className="ml-2 font-mono text-[11px] text-neutral-500">
            {found.workspace.project} · {branchOf(found.workspace)}
            {machines.length > 1 && ` · ${found.machine.name}`}
          </span>
        </p>
        <Link
          to="/terminals/$terminalId"
          params={{ terminalId: terminal }}
          aria-label="Open terminal"
          title="Open the full terminal"
          className="grid size-7 shrink-0 place-items-center rounded-md text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100"
        >
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M9.5 2.5h4v4M13.5 2.5L9 7M6.5 13.5h-4v-4M2.5 13.5L7 9" />
          </svg>
        </Link>
        <button type="button" aria-label="Close peek" title="Close (Esc)" onClick={onClose} className="grid size-7 shrink-0 place-items-center rounded-md text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
            <path d="M4 4l8 8M12 4l-8 8" />
          </svg>
        </button>
      </div>
      <div className="min-h-0 flex-1">
        <TerminalPane
          id={terminal}
          running={undefined}
          name={found.name}
          command={!found.session}
          glyph={found.glyph}
          here={found.machine.id === here}
          workspace={found.session ? found.workspace.id : undefined}
          changesOf={found.workspace.id}
        />
      </div>
    </aside>
  );
}
