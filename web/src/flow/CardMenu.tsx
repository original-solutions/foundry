import { type PointerEvent, type MouseEvent, type ReactNode, useRef } from "react";
import { DropdownMenu } from "radix-ui";
import type { Project } from "../api";
import { prNumber } from "../factory";
import { Stop } from "../FactoryStop";
import { Modal } from "../Modal";
import { type Act, ActItems, claimPress, type Context, menu, type NewTaskFrom, SESSION_ICON, SHELL_ICON, useReturnFocus, useTerminalActions, workspaceActs } from "../TerminalMenu";
import { idOf, lookAt } from "./changes";
import { copyText } from "./CopyLink";
import type { LabelChange } from "./labels";
import { type FlowCard, issueOf, stoppable } from "./place";

const STOP_ICON = "M4 4h8v8H4z";
const OPEN_ICON = "M9 2.5h4.5V7M13.5 2.5L7.5 8.5M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3";
const CHECK_ICON = "M3.5 8.5l3 3 6-7";
const POSTPONE_ICON = "M8 2.5a5.5 5.5 0 1 0 0 11a5.5 5.5 0 0 0 0-11zM8 5v3.25l2 1.25";
const RELEASE_ICON = "M5 3.5l7 4.5-7 4.5z";
const SELECT_ICON = "M2.5 2.5h11v11h-11zM5.5 8l2 2 3-4";
const COPY_ICON = "M5.5 5.5h8.5v8.5H5.5zM10.5 5.5v-2A1.5 1.5 0 0 0 9 2H3.5A1.5 1.5 0 0 0 2 3.5V9a1.5 1.5 0 0 0 1.5 1.5h2";

export function linkActs(key: string, what: string, url: string, onOpen?: () => void): Act[] {
  return [
    {
      key: `open-${key}`,
      label: `Open ${what} on GitHub`,
      icon: OPEN_ICON,
      run: () => {
        onOpen?.();
        window.open(url, "_blank", "noopener");
      },
      group: "link",
    },
    { key: `copy-${key}`, label: `Copy link to ${what}`, icon: COPY_ICON, run: () => void copyText(url), group: "link" },
  ];
}

export type CardLink = { key: "issue" | "pr"; what: string; url: string };

export function cardLinkTargets(card: FlowCard, projects: Project[]): CardLink[] {
  if (card.kind !== "run" && card.kind !== "manual") return [];
  const issue = issueOf(card, projects);
  const pr = prNumber(card.prUrl);
  return [
    ...(issue?.url ? [{ key: "issue" as const, what: `#${issue.issue}`, url: issue.url }] : []),
    ...(pr !== undefined && card.prUrl ? [{ key: "pr" as const, what: `PR #${pr}`, url: card.prUrl }] : []),
  ];
}

function cardLinks(card: FlowCard, projects: Project[]): Act[] {
  return cardLinkTargets(card, projects).flatMap((link) => linkActs(link.key, link.what, link.url, link.key === "issue" ? () => lookAt([idOf(card)]) : undefined));
}

function fleetActs(card: FlowCard, at: Context | undefined): Act[] {
  const first = card.workspaces[0];
  const onFleet = first?.machine?.workspaces.some((w) => w.id === first.workspace.id) === true;
  return at && first?.machine && onFleet ? workspaceActs(first.workspace, first.machine, at) : [];
}

export function useFleetActs(card: FlowCard): Act[] {
  return fleetActs(card, useTerminalActions());
}

type Linked = { number: number; url: string };

export type NewWork = { ref: string; from: NewTaskFrom };

export function workFor(project: string, issue: Linked | undefined, pr: Linked | undefined): NewWork | undefined {
  if (!issue && !pr) return undefined;
  const lines = [...(issue ? [`Issue #${issue.number}: ${issue.url}`] : []), ...(pr ? [`PR #${pr.number}: ${pr.url}`] : [])];
  const task = `${lines.join("\n")}\n\n`;
  const from: NewTaskFrom = pr
    ? { project, task, name: `pr-${pr.number}`, pr: pr.number }
    : { project, task, name: `issue-${issue?.number}` };
  return { ref: issue ? `#${issue.number}` : `PR #${pr?.number}`, from };
}

export function newWorkFrom(card: FlowCard, projects: Project[]): NewWork | undefined {
  const project = projects.find((p) => p.id === card.project)?.id;
  if (card.kind === "alert" || project === undefined) return undefined;
  const found = issueOf(card, projects);
  const issue = found?.url ? { number: found.issue, url: found.url } : undefined;
  const number = prNumber(card.prUrl);
  const pr = number !== undefined && card.prUrl ? { number, url: card.prUrl } : undefined;
  return workFor(project, issue, pr);
}

export function fromActs(work: NewWork | undefined, at: Context | undefined): Act[] {
  const newTask = at?.onNewTask;
  if (!at || !newTask || !work) return [];
  const { ref, from } = work;
  return [
    { key: "from-session", label: `New Claude session for ${ref}`, icon: SESSION_ICON, run: () => newTask(from), group: "from" },
    { key: "from-shell", label: `New shell for ${ref}`, icon: SHELL_ICON, run: () => at.shellFrom({ project: from.project, name: from.name, pr: from.pr }), group: "from" },
  ];
}

export function cardActs(card: FlowCard, projects: Project[], at: Context | undefined, onStop?: () => void): Act[] {
  const shared = fleetActs(card, at);
  const from = fromActs(newWorkFrom(card, projects), at);
  if (card.kind === "ready") return from;
  return [
    ...shared.filter((act) => act.group !== "end"),
    ...from,
    ...cardLinks(card, projects),
    ...shared.filter((act) => act.group === "end"),
    ...(onStop && stoppable(card) ? [{ key: "stop", label: "Stop", icon: STOP_ICON, run: onStop, group: "end" as const, danger: true }] : []),
  ];
}

export function useCardActs(card: FlowCard, projects: Project[], onStop: () => void): Act[] {
  return cardActs(card, projects, useTerminalActions(), onStop);
}

export type LabelChoices = { high: boolean; postponed: boolean; onChange: (change: LabelChange) => void; onSelect: () => void };

type Priority = "high" | "normal";

function radioKit(value: Priority) {
  function Item({ onSelect, className, children }: { onSelect?: () => void; className?: string; children: ReactNode }) {
    return (
      <DropdownMenu.RadioItem value={value} onSelect={onSelect} className={className}>
        {children}
      </DropdownMenu.RadioItem>
    );
  }
  return { Item, Separator: DropdownMenu.Separator, Label: DropdownMenu.Label };
}

const RADIO: Record<Priority, ReturnType<typeof radioKit>> = { high: radioKit("high"), normal: radioKit("normal") };

function LabelItems({ choices }: { choices: LabelChoices }) {
  const priority: Priority = choices.high ? "high" : "normal";
  const radio = (value: Priority): Act => ({
    key: value,
    label: value === "high" ? "High priority" : "Normal priority",
    icon: value === priority ? CHECK_ICON : "",
    group: "from",
    run: () => {
      if (value !== priority) choices.onChange({ priority: value });
    },
  });
  const rest: Act[] = [
    { key: "postpone", label: choices.postponed ? "Release" : "Postpone", icon: choices.postponed ? RELEASE_ICON : POSTPONE_ICON, group: "from", run: () => choices.onChange({ postponed: !choices.postponed }) },
    { key: "select", label: "Select…", icon: SELECT_ICON, group: "from", run: choices.onSelect },
  ];
  return (
    <>
      <DropdownMenu.RadioGroup value={priority}>
        <ActItems kit={RADIO.high} acts={[radio("high")]} />
        <ActItems kit={RADIO.normal} acts={[radio("normal")]} />
      </DropdownMenu.RadioGroup>
      <ActItems acts={rest} />
    </>
  );
}

export function LabelMenuButton({ choices, children }: { choices: LabelChoices; children: string }) {
  const focus = useReturnFocus();
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger className="cursor-pointer">{children}</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="start" sideOffset={4} collisionPadding={8} className={menu} {...focus}>
          <LabelItems choices={choices} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function CardMenu({
  acts,
  choices,
  at,
  onClose,
  onEscape,
}: {
  acts: Act[];
  choices?: LabelChoices;
  at: { x: number; y: number } | undefined;
  onClose: () => void;
  onEscape: () => void;
}) {
  const focus = useReturnFocus(onEscape);
  if (!at || (acts.length === 0 && choices === undefined)) return null;
  return (
    <DropdownMenu.Root
      modal={false}
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DropdownMenu.Trigger asChild>
        <span aria-hidden="true" style={{ position: "fixed", left: at.x, top: at.y, width: 0, height: 0, pointerEvents: "none" }} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="start"
          sideOffset={0}
          collisionPadding={8}
          className={menu}
          {...focus}
        >
          <ActItems acts={acts} />
          {choices !== undefined && (
            <>
              {acts.length > 0 && <DropdownMenu.Separator className="my-1 h-px bg-neutral-800" />}
              <LabelItems choices={choices} />
            </>
          )}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function CardMenuButton({ acts }: { acts: Act[] }) {
  const focus = useReturnFocus();
  const touched = useRef(false);
  const press = (event: PointerEvent) => {
    touched.current = event.pointerType !== "mouse";
    claimPress(event);
  };
  const hold = (event: MouseEvent) => {
    if (!touched.current) return;
    claimPress(event);
    event.preventDefault();
  };
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger
        aria-label="Card actions"
        title="Card actions"
        onPointerDown={press}
        onContextMenu={hold}
        className="-my-1 shrink-0 rounded p-1 text-(--flow-muted) opacity-0 group-hover/card:opacity-100 hover:bg-(--flow-raised) hover:text-(--flow-text) focus-visible:opacity-100 pointer-coarse:p-2 pointer-coarse:opacity-100 data-[state=open]:bg-(--flow-raised) data-[state=open]:text-(--flow-text) data-[state=open]:opacity-100"
      >
        <svg viewBox="0 0 16 16" className="size-3.5" fill="currentColor" aria-hidden="true">
          <circle cx="3.5" cy="8" r="1.25" />
          <circle cx="8" cy="8" r="1.25" />
          <circle cx="12.5" cy="8" r="1.25" />
        </svg>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={menu} {...focus}>
          <ActItems acts={acts} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function StopDialog({ card, open, onOpenChange }: { card: FlowCard; open: boolean; onOpenChange: (open: boolean) => void }) {
  if (card.run === undefined || card.issue === undefined) return null;
  return (
    <Modal open={open} onOpenChange={onOpenChange} title="Stop this run" description={card.title || `#${card.issue}`}>
      <div className="mt-3">
        <Stop run={card.run.item.run} issue={card.issue} onCancel={() => onOpenChange(false)} />
      </div>
    </Modal>
  );
}
