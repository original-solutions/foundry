import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useEffect, useRef, type ReactNode } from "react";
import { rows, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { useWidth } from "./media";
import { Named } from "./Now";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { SessionNameField, useRenaming } from "./SessionName";
import { TerminalMenu, useTerminalActions } from "./TerminalMenu";

interface Props {
  /** The workspace of the terminal this bar heads, and the machine it is on. */
  workspace: WorkspaceView;
  machine: MachineView;
  /** The terminal this bar heads. */
  active: string;
  /** Tabs in the background whose state changed since they were last shown. */
  changed: Set<string>;
  /** The bar is half a split, or tight: two or more tabs take their own row at every width. */
  apart?: boolean;
}

/**
 * The tabs in a terminal's bar: its workspace's terminals, its sessions then its shells as the
 * sidebar lists them, one tab each with its live state, so its agent and its shells are one click
 * apart. The open tab says its state; a tab whose state changed while it was in the background
 * says its new state until it is shown. A double-click on a session's tab renames it in place.
 * The + at the end, which stays in sight while the tabs scroll, starts a session or a shell in
 * the workspace, on the machine serving the UI only. In a split each side's bar has its own tabs,
 * as an editor's two groups do. On a narrow screen, in a half of a split or in a tight bar, two or
 * more tabs take a row of their own under the bar; one sits in it.
 */
export function TabStrip({ workspace, machine, active, changed, apart = false }: Props) {
  const strip = useRef<HTMLDivElement>(null);
  const actions = useTerminalActions();
  const list = rows(workspace);
  // The open tab stays in sight as the strip's room changes, and as tabs come, go or get their
  // titles (a session's first prompt arrives after it), which moves it.
  const room = useWidth(strip);
  const labels = list.map((row) => `${row.terminal} ${row.title ?? ""}`).join("\n");
  useEffect(() => {
    strip.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [active, workspace.id, room, labels]);
  const canAdd = actions !== undefined && actions.here === machine.id;
  return (
    <div
      ref={strip}
      role="tablist"
      aria-label={`Terminals in ${workspace.name}`}
      // Its open tab is scrolled clear of the + held at its end.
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
                  data-changed={fresh ? "true" : undefined}
                  onDoubleClick={rename}
                  title={`${workspace.name} / ${row.title ?? row.name}: ${row.fullLabel}`}
                  className={`flex h-7 ${list.length < 2 ? "min-w-0" : "min-w-24"} max-w-[60vw] shrink items-center gap-2 overflow-hidden rounded-md px-2 text-xs md:max-w-72 ${
                    current ? "bg-neutral-800 text-neutral-100 ring-1 ring-neutral-700" : "text-neutral-400 hover:bg-neutral-800/60 hover:text-neutral-200"
                  }`}
                >
                  <StateGlyph glyph={row.glyph} />
                  {/* The name gives up its room before the state does; a lone tab on a phone, beside the workspace's name, shows only its state. */}
                  <span className={`flex min-w-0 shrink-[8] ${list.length < 2 ? "max-md:hidden" : ""} ${fresh ? "font-semibold text-neutral-100" : ""}`}>
                    <Named name={row.name} title={row.title} />
                  </span>
                  {/* Whole while the name has room to give (flex shrink is weighted by width, so a shrinking state lost its last letters); cut only when it alone is wider than the tab beside its glyph. */}
                  {(current || fresh) && <StateLabel of={row} className={`max-w-[calc(100%-1.3125rem)] shrink-0 truncate font-medium ${glyphText[row.glyph]}`} />}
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
            // Held at the strip's end while its tabs scroll, so it can always be pressed.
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

/**
 * One tab, or, while its session's name is edited here, the field in its place, as wide as a
 * name needs. `children` draws the tab and is given what starts the edit: a double-click on a
 * session's tab, and nothing on a shell's.
 */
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

/**
 * In the bar beside the workspace's name. Where the bar wraps (a narrow screen, an apart bar) an
 * even share of the room, so it never wraps onto a row of its own; elsewhere a share by how much
 * each holds, the tabs giving up more of theirs than the name does.
 */
const inline = "basis-0 md:basis-auto md:shrink-[4]";
/** Its own row under the bar, at every width, and below `md` only. */
const ownRow = "order-last -mx-3 h-10 basis-full border-t border-neutral-800 px-2";
const narrowRow = "max-md:order-last max-md:-mx-3 max-md:h-10 max-md:basis-full max-md:border-t max-md:border-neutral-800 max-md:px-2";

const entry = "flex cursor-default select-none items-center gap-2.5 rounded-md px-2 py-1.5 outline-none data-highlighted:bg-neutral-800 data-highlighted:text-neutral-50";
