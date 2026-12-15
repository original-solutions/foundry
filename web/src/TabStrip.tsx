import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import { rows, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { useWidth } from "./media";
import { Named } from "./Now";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { SessionNameField, useRenaming } from "./SessionName";
import { TerminalMenu, useTerminalActions } from "./TerminalMenu";

interface Props {
  workspace: WorkspaceView;
  machine: MachineView;
  active: string;
  changed: Set<string>;
  apart?: boolean;
}

export function TabStrip({ workspace, machine, active, changed, apart = false }: Props) {
  const strip = useRef<HTMLDivElement>(null);
  const actions = useTerminalActions();
  const list = rows(workspace);
  const room = useWidth(strip);
  const labels = list.map((row) => `${row.terminal} ${row.title ?? ""}`).join("\n");
  useEffect(() => {
    strip.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [active, workspace.id, room, labels]);
  const canAdd = actions !== undefined && actions.here === machine.id;
  const stop = list.some((row) => row.terminal === active) ? active : list[0]?.terminal;
  const move = (event: KeyboardEvent<HTMLDivElement>) => {
    const tabs = [...event.currentTarget.querySelectorAll<HTMLElement>("a[role=tab]")];
    const at = tabs.indexOf(event.target as HTMLElement);
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: tabs.length - 1 }[event.key];
    if (at < 0 || to === undefined) return;
    event.preventDefault();
    tabs[(to + tabs.length) % tabs.length].focus();
  };
  return (
    <div
      ref={strip}
      role="tablist"
      aria-label={`Terminals in ${workspace.name}`}
      onKeyDown={move}
      className={`flex min-w-0 grow items-center gap-0.5 overflow-x-auto scroll-pr-8 [scrollbar-width:none] ${list.length < 2 ? `${apart ? "basis-0" : inline} max-md:grow-[2]` : apart ? ownRow : `${narrowRow} ${inline}`}`}
    >
      {list.map((row) => {
        const current = row.terminal === active;
        const fresh = !current && changed.has(row.terminal);
        return (
          <Tab key={row.terminal} row={row} current={current}>
            {(rename) => (
              <TerminalMenu id={row.terminal} place="tab">
                <Link
                  to="/terminals/$terminalId"
                  params={{ terminalId: row.terminal }}
                  role="tab"
                  aria-selected={current}
                  tabIndex={row.terminal === stop ? 0 : -1}
                  data-changed={fresh ? "true" : undefined}
                  onDoubleClick={rename}
                  title={`${workspace.name} / ${row.title ?? row.name}: ${row.fullLabel}`}
                  className={`flex h-7 ${list.length < 2 ? "min-w-0" : "min-w-24"} max-w-[60vw] shrink items-center gap-2 overflow-hidden rounded-md px-2 text-xs md:max-w-72 ${
                    current ? "bg-neutral-800 text-neutral-100 ring-1 ring-neutral-700" : "text-neutral-400 hover:bg-neutral-800/60 hover:text-neutral-200"
                  }`}
                >
                  <StateGlyph glyph={row.glyph} />
                  <span className={`flex min-w-0 ${list.length < 2 ? "shrink-[8] max-md:hidden" : "shrink"} ${fresh ? "font-semibold text-neutral-100" : ""}`}>
                    <Named name={row.name} title={row.title} />
                  </span>
                  {(current || fresh) && <StateLabel of={row} className={`max-w-[calc(100%-1.3125rem)] ${list.length < 2 ? "shrink-0" : "min-w-0 shrink-[8]"} truncate font-medium ${glyphText[row.glyph]}`} />}
                </Link>
              </TerminalMenu>
            )}
          </Tab>
        );
      })}
      {canAdd && (
        <DropdownMenu.Root modal={false}>
          <DropdownMenu.Trigger
            aria-label={`New in ${workspace.name}`}
            title="New session or shell in this workspace"
            className="sticky right-0 grid size-7 shrink-0 place-items-center pointer-coarse:size-10 rounded-md bg-neutral-900 text-neutral-500 hover:bg-neutral-800 hover:text-neutral-100 data-[state=open]:bg-neutral-800 data-[state=open]:text-neutral-100"
          >
            <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
              <path d="M8 3v10M3 8h10" strokeLinecap="round" />
            </svg>
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content
              align="start"
              sideOffset={4}
              collisionPadding={8}
              className="z-50 min-w-44 overflow-hidden rounded-lg border border-neutral-700 bg-neutral-900 p-1 text-sm text-neutral-200 shadow-xl shadow-black/40"
            >
              <DropdownMenu.Item onSelect={() => actions.onNewSession(workspace.id, workspace.name)} className={entry}>
                New session…
              </DropdownMenu.Item>
              <DropdownMenu.Item onSelect={() => actions.shell(workspace.id)} className={entry}>
                New shell
              </DropdownMenu.Item>
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      )}
    </div>
  );
}

function Tab({ row, current, children }: { row: Row; current: boolean; children: (rename: (() => void) | undefined) => ReactNode }) {
  const naming = useRenaming(row.terminal, "tab");
  if (!naming?.editing || !row.session) return <>{children(row.session ? naming?.start : undefined)}</>;
  return (
    <div role="tab" aria-selected={current} className="flex h-7 w-80 max-w-[85vw] shrink-0 items-center gap-2 rounded-md bg-neutral-800 px-2 text-xs ring-1 ring-neutral-700">
      <StateGlyph glyph={row.glyph} />
      <SessionNameField session={row.session} name={row.title ?? ""} onClose={naming.stop} inline className="text-xs" />
    </div>
  );
}

const inline = "basis-0 md:basis-auto md:shrink-[4]";
const ownRow = "order-last -mx-3 h-10 basis-full border-t border-neutral-800 px-2";
const narrowRow = "max-md:order-last max-md:-mx-3 max-md:h-10 max-md:basis-full max-md:border-t max-md:border-neutral-800 max-md:px-2";

const entry = "flex cursor-default select-none items-center gap-2.5 rounded-md px-2 py-1.5 outline-none data-highlighted:bg-neutral-800 data-highlighted:text-neutral-50";
