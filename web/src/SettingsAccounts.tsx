import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { AlertDialog, DropdownMenu } from "radix-ui";
import { useEffect, useId, useRef, useState, type ButtonHTMLAttributes, type CSSProperties, type DragEvent, type KeyboardEvent, type ReactNode, type SyntheticEvent } from "react";
import { CheckIcon, ChevronIcon, GripIcon, InfoIcon, PlusIcon } from "./accountIcons";
import { AddAccount, AddClaudeAccount, outlined, useAntigravitySignIn, Words, type AddAccountOpen, type AddProvider } from "./AddAccount";
import { EffortPicker } from "./EffortPicker";
import {
  antigravityOn,
  installsClis,
  dots,
  fullOrder,
  grokAccounts,
  grokOn,
  groupAccounts,
  isKey,
  moved,
  olderForAntigravity,
  olderForGrok,
  providerLabel,
  removeAccount,
  saveDefaults,
  saveOrder,
  sendAction,
  sessionDefaults,
  tones,
  withAction,
  withDefaults,
  withOrder,
  words,
  type AccountAction,
  type Identity,
  type SignIn,
} from "./accounts";
import type { AnyRecord } from "./api";
import { ANTIGRAVITY_OPEN, CODEX_OPEN, GROK_OPEN } from "./generated/limits";
import type { AccountKind, AccountRecord, AccountSettings, AgentHeld, IdentityKey, SessionDefaults } from "./generated/wire";
import { useLanding } from "./landing";
import { lostFocus } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { LockedReason } from "./SettingsFactory";
import { pageAction, type PageProps } from "./SettingsRow";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { defaultsCopy, effortHelp, spotOn } from "./settingSpots";

const edge = "linear-gradient(var(--set-border), var(--set-border))";

const mainStyle: CSSProperties = {
  background: `${edge} left top / calc(100% - 4px) 1px no-repeat, ${edge} left top / 1px 100% no-repeat, var(--set-bg)`,
};

function terminalOf(records: AnyRecord[], signin: SignIn): string | undefined {
  const session = signin.record.at_limit?.session;
  if (!session) return undefined;
  for (const record of records) {
    if (record.kind === "session" && !record.deleted && record.owner === signin.machine && record.body.id === session) return record.body.terminal;
  }
  return undefined;
}

function SectionHead({ id, title, sub, children }: { id?: string; title: string; sub?: string; children?: ReactNode }) {
  return (
    <div className="mb-[-0.5px] box-content flex w-[calc(100%-28px)] items-end gap-4 border-b border-(--set-border) pb-2 max-md:h-auto! max-md:flex-wrap" style={{ height: sub ? 40.5 : 23.5 }}>
      <div className="flex flex-1 flex-col items-start gap-0.5">
        <h3 id={id} className="text-[13px] font-semibold whitespace-nowrap text-(--set-text)">{title}</h3>
        {sub && <p className="text-[12px] whitespace-nowrap text-(--set-dim)">{sub}</p>}
      </div>
      {children}
    </div>
  );
}

interface Option {
  value: string;
  label: string;
}

export const menu = `z-50 flex min-w-40 flex-col rounded-md bg-(--set-card) p-1 font-flow shadow-lg ${outlined}`;
export const menuItem = "flex cursor-default items-center gap-2 rounded px-2 py-1.5 text-[12px] text-(--set-text) outline-none select-none data-highlighted:bg-(--set-raised) data-[state=checked]:font-semibold";

const defaultControl = `flex h-8 w-40 items-center gap-2 rounded-md bg-(--set-card) px-2.5 text-left aria-disabled:opacity-50 ${outlined}`;

function DefaultShell({ id, label, sub, reason, land, children }: { id: string; label: string; sub: string; reason?: string; land?: string; children: ReactNode }) {
  return (
    <div data-land={land} className={`mb-[-0.5px] box-content flex ${reason ? "min-h-[59.5px]" : "h-[59.5px]"} w-[calc(100%-28px)] items-center gap-6 border-b border-(--set-border) py-3 max-md:h-auto max-md:flex-wrap max-md:gap-3`}>
      <div className="flex flex-1 flex-col items-start gap-[3px]">
        <p id={`${id}-label`} className="text-[13px] font-medium whitespace-nowrap text-(--set-text)">
          {label}
        </p>
        <p className="w-full text-[12px] leading-[17px] text-(--set-dim)">{sub}</p>
      </div>
      <div className="flex w-[340px] flex-col items-end max-md:w-auto">
        {children}
        <LockedReason reason={reason} className="pt-1 text-right max-md:text-left" />
      </div>
    </div>
  );
}

function DefaultModel({ sub, model, onChoose, pending, reason }: { sub: string; model: string; onChoose: (model: string) => void; pending: boolean; reason?: string }) {
  const id = useId();
  return (
    <DefaultShell id={id} label={defaultsCopy.model.label} sub={sub} reason={reason} land="model">
      <ModelPicker
        model={model}
        onModel={onChoose}
        disabled={pending}
        trigger={() => (
          <button type="button" aria-disabled={pending || undefined} aria-labelledby={`${id}-label ${id}-value`} className={defaultControl}>
            <span id={`${id}-value`} className="flex-1 truncate text-[12px] text-(--set-text)">
              {model}
            </span>
            <ChevronIcon className="text-(--set-muted)" />
          </button>
        )}
      />
    </DefaultShell>
  );
}

function DefaultEffort({ sub, effort, onChoose, pending, reason }: { sub: string; effort: string; onChoose: (effort: string) => void; pending: boolean; reason?: string }) {
  const id = useId();
  return (
    <DefaultShell id={id} label={defaultsCopy.effort.label} sub={sub} reason={reason} land="effort">
      <EffortPicker
        aria-labelledby={`${id}-label`}
        aria-disabled={pending}
        value={effort}
        onChange={(next) => !pending && onChoose(next)}
        onKeyDown={ignoreWhile(pending, menuKeys)}
        onMouseDown={ignoreWhile(pending)}
        className={`h-8 w-40 rounded-md bg-(--set-card) text-[12px] text-(--set-text) ${outlined}`}
      />
    </DefaultShell>
  );
}

function DefaultRow({ label, sub, value, current, options, onChoose, pending, reason }: { label: string; sub: string; value: string; current: string; options: Option[]; onChoose: (value: string) => void; pending: boolean; reason?: string }) {
  const id = useId();
  return (
    <DefaultShell id={id} label={label} sub={sub} reason={reason}>
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger asChild onPointerDown={ignoreWhile(pending)} onKeyDown={ignoreWhile(pending, menuKeys)}>
          <button type="button" aria-disabled={pending || undefined} aria-labelledby={`${id}-label ${id}-value`} className={defaultControl}>
            <span id={`${id}-value`} className="flex-1 text-[12px] text-(--set-text)">
              {value}
            </span>
            <ChevronIcon className="text-(--set-muted)" />
          </button>
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} aria-label={label} className={menu} style={{ minWidth: "var(--radix-dropdown-menu-trigger-width)" }}>
            <DropdownMenu.RadioGroup value={current} onValueChange={onChoose}>
              {options.map((option) => (
                <DropdownMenu.RadioItem key={option.value} value={option.value} className={menuItem}>
                  <span className="flex-1">{option.label}</span>
                  <DropdownMenu.ItemIndicator className="flex">
                    <CheckIcon className="text-(--set-accent-text)" />
                  </DropdownMenu.ItemIndicator>
                </DropdownMenu.RadioItem>
              ))}
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    </DefaultShell>
  );
}

const menuKeys = ["Enter", " ", "ArrowDown", "ArrowUp"];

function ignoreWhile(pending: boolean, keys?: string[]) {
  return (e: SyntheticEvent) => {
    if (pending && (!keys || ("key" in e && keys.includes(String(e.key))))) e.preventDefault();
  };
}

function RowButton({ children, danger, pending, onClick, ...rest }: { children: string; danger?: boolean; pending?: boolean } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      {...rest}
      aria-disabled={pending || undefined}
      onClick={(e) => {
        ignoreWhile(pending ?? false)(e);
        if (!e.defaultPrevented) onClick?.(e);
      }}
      className={`flex h-7 items-center rounded-md px-2.5 text-[12px] font-medium whitespace-nowrap aria-disabled:opacity-50 ${danger ? "text-(--set-err)" : "text-(--set-text)"} ${outlined}`}>
      {children}
    </button>
  );
}

const removeWords = (kind: AccountKind) =>
  isKey(kind)
    ? "Foundry deletes this key on every machine that has it. An offline machine deletes it when it next joins. To stop the key now, revoke it with its vendor."
    : "Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched.";

function RemoveButton({ email, consequence, onConfirm, pending }: { email: string; consequence: string; onConfirm: () => void; pending: boolean }) {
  return (
    <AlertDialog.Root>
      <AlertDialog.Trigger asChild>
        <RowButton danger pending={pending}>
          Remove
        </RowButton>
      </AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="fixed inset-0 z-50 bg-(--set-scrim)" />
        <AlertDialog.Content className={`fixed top-1/2 left-1/2 z-50 flex w-[min(400px,calc(100vw-24px))] -translate-x-1/2 -translate-y-1/2 flex-col gap-2 rounded-lg bg-(--set-card) p-5 font-flow leading-[normal] shadow-xl ${outlined}`}>
          <AlertDialog.Title className="text-[14px] font-semibold text-(--set-text)">{`Remove ${email}?`}</AlertDialog.Title>
          <AlertDialog.Description className="text-[12px] leading-[17px] text-(--set-muted)">{consequence}</AlertDialog.Description>
          <div className="mt-2 flex justify-end gap-2">
            <AlertDialog.Cancel asChild>
              <RowButton>Cancel</RowButton>
            </AlertDialog.Cancel>
            <AlertDialog.Action asChild>
              <RowButton danger pending={pending} onClick={onConfirm}>
                Remove
              </RowButton>
            </AlertDialog.Action>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

function PlanChip({ plan, disabled }: { plan: string | undefined; disabled?: boolean }) {
  if (!plan) return null;
  return (
    <span data-testid="account-plan" className={`flex rounded px-1.5 py-0.5 font-flow-mono text-[10px] whitespace-nowrap ${disabled ? "bg-(--set-raised) text-(--set-muted)" : "bg-(--set-accent-wash) text-(--set-accent-text)"}`}>
      {plan}
    </span>
  );
}

function Chip({ signin }: { signin: SignIn }) {
  const status = signin.record.status;
  return (
    <span data-testid="machine-chip" className={`flex h-6 items-center gap-1.5 rounded-[5px] bg-(--set-raised) px-2 ${outlined}`}>
      <span className="font-flow-mono text-[11px] whitespace-nowrap text-(--set-text)">{signin.name}</span>
      <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${dots[status]}`} />
      <span className={`text-[11px] whitespace-nowrap ${tones[status]}`}>{words[status]}</span>
    </span>
  );
}

function signInLines(identity: Identity, provider: AddProvider): { signin: SignIn; text: string }[] {
  if (isKey(identity.kind)) return [];
  const signedOut = identity.signins.find((s) => s.record.status === "signed_out");
  const failed = provider === "codex" ? identity.signins.find((s) => s.record.status === "failed") : undefined;
  return [...(signedOut ? [{ signin: signedOut, text: `Signed out on ${signedOut.name}.` }] : []), ...(failed ? [{ signin: failed, text: `Failed on ${failed.name}.` }] : [])];
}

function StatusLine({ identity, provider, records, onSignIn }: { identity: Identity; provider: AddProvider; records: AnyRecord[]; onSignIn: (machine: string) => void }) {
  const atLimit = identity.signins.find((s) => s.record.status === "at_limit");
  const link = "text-[11px] font-medium whitespace-nowrap";
  const terminal = atLimit && terminalOf(records, atLimit);
  return (
    <>
      {atLimit && (
        <div data-testid="status-line" className="flex items-center gap-1 text-(--set-warn) max-md:flex-wrap">
          <span className="text-[11px] whitespace-nowrap max-md:whitespace-normal">{`Hit its usage limit on ${atLimit.name} during session ${atLimit.record.at_limit?.name ?? ""}. Starts on ${atLimit.name} stop until a model turn completes.`}</span>
          {terminal && (
            <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className={link}>
              Try again
            </Link>
          )}
        </div>
      )}
      {signInLines(identity, provider).map(({ signin, text }) => (
        <div key={signin.record.id} data-testid="status-line" className="flex items-center gap-1 text-(--set-err) max-md:flex-wrap">
          <span className="text-[11px] whitespace-nowrap max-md:whitespace-normal">{text}</span>
          <button type="button" onClick={() => onSignIn(signin.machine)} className={link}>
            Sign in again
          </button>
        </div>
      ))}
    </>
  );
}

function hasLine(identity: Identity, provider: AddProvider): boolean {
  return identity.signins.some((s) => s.record.status === "at_limit") || signInLines(identity, provider).length > 0;
}

function another(identity: Identity, provider: AddProvider, machines: string[]): { words: string; open: AddAccountOpen } | undefined {
  const held = identity.signins.map((s) => s.machine);
  if (machines.every((m) => held.includes(m))) return undefined;
  const open = { provider, held, email: identity.email };
  if (identity.kind === "api_key" || identity.kind === "endpoint") return { words: "Add to another machine", open: { ...open, method: identity.kind, id: identity.identity.replace(/^key\//, "") } };
  return identity.signins.every((s) => s.record.status === "ready") ? { words: "Sign in on another machine", open } : undefined;
}

interface Reorder {
  dragging: boolean;
  start: (identity: IdentityKey) => void;
  end: () => void;
  drop: (target: IdentityKey) => boolean;
  step: (identity: IdentityKey, by: -1 | 1) => void;
}

function AccountRow({ identity, provider, position, machines, records, reorder, act, pending, reason, onAdd }: { identity: Identity; provider: AddProvider; position: number; machines: string[]; records: AnyRecord[]; reorder: Reorder; act: (action: AccountAction) => void; pending: boolean; reason?: string; onAdd: (open: AddAccountOpen) => void }) {
  const line = hasLine(identity, provider);
  const more = another(identity, provider, machines);
  return (
    <li
      onDragOver={(e: DragEvent) => {
        if (reorder.dragging) e.preventDefault();
      }}
      onDrop={(e: DragEvent) => {
        if (reorder.drop(identity.identity)) e.preventDefault();
      }}
      className={`mb-[-0.5px] box-content flex w-[calc(100%-28px)] items-start gap-3 max-md:flex-wrap border-b border-(--set-border) p-3.5 last:mb-0 last:min-h-0 last:border-b-0 ${line ? "min-h-[97.5px]" : "min-h-[76.5px]"}`}
    >
      <div className="flex w-10 items-center gap-1.5 pt-0.5">
        <button
          type="button"
          draggable={!pending}
          aria-disabled={pending || undefined}
          aria-label="Drag to reorder"
          className="flex cursor-grab active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-50"
          onDragStart={(e: DragEvent<HTMLButtonElement>) => {
            reorder.start(identity.identity);
            e.dataTransfer?.setData("text/plain", identity.email);
            const row = e.currentTarget.closest("li");
            if (row) e.dataTransfer?.setDragImage(row, 0, 0);
          }}
          onDragEnd={reorder.end}
          onKeyDown={(e: KeyboardEvent) => {
            const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
            if (by === 0) return;
            e.preventDefault();
            if (pending) return;
            reorder.step(identity.identity, by);
          }}
        >
          <GripIcon className="text-(--set-dim)" />
        </button>
        <span data-testid="account-position" className="font-flow-mono text-[11px] whitespace-nowrap text-(--set-dim)">
          {position}
        </span>
      </div>
      <div className="flex min-w-0 flex-1 flex-col items-start gap-2">
        <div className="flex items-center gap-2 max-md:flex-wrap">
          <span data-testid="account-email" className="font-flow-mono text-[13px] font-semibold whitespace-nowrap text-(--set-text) max-md:whitespace-normal max-md:break-all">
            {identity.email}
          </span>
          <PlanChip plan={identity.plan} />
        </div>
        <div className="flex items-center gap-1.5 max-md:flex-wrap">
          {identity.signins.map((s) => (
            <Chip key={s.record.id} signin={s} />
          ))}
          {more && (
            <button type="button" onClick={() => onAdd(more.open)} className="text-[11px] font-medium whitespace-nowrap text-(--set-accent-text)">
              {more.words}
            </button>
          )}
        </div>
        <StatusLine identity={identity} provider={provider} records={records} onSignIn={(machine) => onAdd({ provider, selected: machine, email: identity.email })} />
        <LockedReason reason={reason} className="max-md:w-full" />
      </div>
      <div className="flex items-center gap-2 max-md:w-full max-md:pl-[52px]">
        <RowButton pending={pending} data-landing={identity.identity} onClick={() => act("disable")}>
          Disable
        </RowButton>
        <RemoveButton email={identity.email} consequence={removeWords(identity.kind)} pending={pending} onConfirm={() => act("remove")} />
      </div>
    </li>
  );
}

function DisabledRow({ identity, act, pending, reason }: { identity: Identity; act: (action: AccountAction) => void; pending: boolean; reason?: string }) {
  return (
    <li className={`flex w-full items-center gap-3 p-3.5 ${reason ? "flex-wrap" : "max-md:flex-wrap"}`}>
      <div className="flex min-w-0 flex-1 items-center gap-2 pl-[52px] opacity-50 max-md:flex-wrap">
        <span className="font-flow-mono text-[13px] font-semibold whitespace-nowrap text-(--set-text) max-md:whitespace-normal max-md:break-all">{identity.email}</span>
        <PlanChip plan={identity.plan} disabled />
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className="size-1.5 rounded-[3px] bg-(--set-dim)" />
          <span className="text-[11px] whitespace-nowrap text-(--set-muted)">Disabled</span>
        </span>
      </div>
      <div className="flex items-center gap-2 max-md:w-full max-md:pl-[52px]">
        <RowButton pending={pending} data-landing={identity.identity} onClick={() => act("enable")}>
          Enable
        </RowButton>
        <RemoveButton email={identity.email} consequence={removeWords(identity.kind)} pending={pending} onConfirm={() => act("remove")} />
      </div>
      <LockedReason reason={reason} className="w-full pl-[52px]" />
    </li>
  );
}

function Refusal({ message, className }: { message: string; className: string }) {
  return (
    <p role="alert" className={`text-[12px] text-(--set-err) ${className}`}>
      {message}
    </p>
  );
}

interface Edit {
  where: "defaults" | AddProvider;
  next: AccountSettings;
  send: () => Promise<void>;
}

interface Refused {
  where: Edit["where"];
  message: string;
}

interface Sent {
  seq: number;
  accounts: AccountSettings;
}

function useEdits(seq: number, saved: AccountSettings | undefined) {
  const [sent, setSent] = useState<Sent>();
  const [refusal, setRefusal] = useState<Refused>();
  const busy = useRef(false);
  if (sent !== undefined && sent.seq !== seq) setSent(undefined);
  const shown = sent?.seq === seq ? sent.accounts : saved;
  const edit = useMutation({
    mutationFn: (e: Edit) => e.send(),
    onMutate: (e: Edit) => {
      const before = sent;
      setRefusal(undefined);
      setSent({ seq, accounts: e.next });
      return { before };
    },
    onError: (error, e, context) => {
      setSent(context?.before);
      setRefusal({ where: e.where, message: error.message });
    },
    onSettled: () => {
      busy.current = false;
    },
  });
  const apply = (e: Edit) => {
    if (busy.current) return;
    busy.current = true;
    edit.mutate(e);
  };
  return { shown, refusal, apply, pending: edit.isPending };
}

const table = `flex w-full flex-col items-start overflow-hidden rounded-lg bg-(--set-card) ${outlined}`;

interface SectionProps {
  provider: AddProvider;
  accounts: AccountRecord[] | undefined;
  nameOf: (machine: string) => string;
  records: AnyRecord[];
  shown: AccountSettings | undefined;
  fleet: string[];
  editable: boolean;
  held: boolean;
  reason?: string;
  refusal: Refused | undefined;
  apply: (edit: Edit) => void;
  onAct: (identity: IdentityKey) => void;
  onAdd: (open: AddAccountOpen) => void;
  children?: ReactNode;
}

function ProviderSection({ provider, accounts, nameOf, records, shown, fleet, editable, held, reason, refusal, apply, onAct, onAdd, children }: SectionProps) {
  const { enabled, disabled } = groupAccounts(accounts, shown, nameOf, provider);
  const [dragging, setDragging] = useState<IdentityKey>();
  const keys = [...enabled, ...disabled].map((i) => i.identity);
  const reorderTo = (from: IdentityKey, to: IdentityKey) => {
    if (!editable) return;
    const order = moved(fullOrder(shown, keys, provider), from, to);
    if (order) apply({ where: provider, next: withOrder(shown, order, provider), send: () => saveOrder(order, provider) });
  };
  const reorder: Reorder = {
    dragging: dragging !== undefined,
    start: setDragging,
    end: () => setDragging(undefined),
    drop: (target) => {
      if (dragging === undefined) return false;
      setDragging(undefined);
      reorderTo(dragging, target);
      return true;
    },
    step: (identity, by) => {
      const at = enabled.findIndex((i) => i.identity === identity);
      const target = enabled[at + by];
      if (at !== -1 && target) reorderTo(identity, target.identity);
    },
  };
  const act = (identity: IdentityKey) => (action: AccountAction) => {
    onAct(identity);
    apply({ where: provider, next: withAction(shown, action, identity, provider), send: () => sendAction(action, identity, provider) });
  };
  const label = providerLabel(provider);
  return (
    <section className="flex w-full flex-col items-start">
      <SectionHead title={label} sub="Preferred where signed in, top to bottom">
        {children}
      </SectionHead>
      <div className="flex w-full flex-col items-start pt-3">
        {refusal?.where === provider && <Refusal message={refusal.message} className="pb-3" />}
        {enabled.length > 0 && (
          <ul aria-label={`${label} accounts`} className={table}>
            {enabled.map((identity, at) => (
              <AccountRow key={identity.identity} identity={identity} provider={provider} position={at + 1} machines={fleet} records={records} reorder={reorder} act={act(identity.identity)} pending={held} reason={reason} onAdd={onAdd} />
            ))}
          </ul>
        )}
        {disabled.length > 0 && (
          <>
            <div className="flex pt-5 pb-2">
              <p className="font-flow-mono text-[10px] tracking-[1px] whitespace-nowrap text-(--set-dim) uppercase">Disabled</p>
            </div>
            <ul aria-label={provider === "claude" ? "Disabled accounts" : `Disabled ${label} accounts`} className={table}>
              {disabled.map((identity) => (
                <DisabledRow key={identity.identity} identity={identity} act={act(identity.identity)} pending={held} reason={reason} />
              ))}
            </ul>
          </>
        )}
      </div>
    </section>
  );
}

const antigravityHelp = "Each machine uses the one Google account that Antigravity is signed in to there. To change it, run `/logout` in an Antigravity session, then sign in again.";

function agyWords(agent: AgentHeld | "missing") {
  if (agent === "missing") return { words: "Not installed", dot: "bg-(--set-dim)" };
  const { signed_in } = agent;
  if (signed_in === undefined) return { words: "Not known yet", dot: "bg-(--set-dim)" };
  return signed_in ? { words: "Signed in", dot: "bg-(--set-ok)" } : { words: "Signed out", dot: "bg-(--set-err)" };
}

function AntigravityRow({ name, agent, older, onSignIn }: { name: string; agent: AgentHeld | "missing"; older: boolean; onSignIn: () => void }) {
  const { words, dot } = agyWords(agent);
  const offered = agent === "missing" || agent.signed_in === false;
  return (
    <li className="flex w-full items-center gap-3 border-b border-(--set-border) p-3.5 last:border-b-0 max-md:flex-wrap">
      <div className="flex min-w-0 flex-1 items-center gap-2 max-md:flex-wrap">
        <span className="font-flow-mono text-[13px] font-semibold text-(--set-text) max-md:break-all">{name}</span>
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${dot}`} />
          <span className="text-[11px] whitespace-nowrap text-(--set-muted)">{words}</span>
        </span>
      </div>
      {older ? <p className="text-[12px] leading-[17px] text-(--set-dim) max-md:w-full">{olderForAntigravity(name)}</p> : offered && <RowButton onClick={onSignIn}>Sign in</RowButton>}
    </li>
  );
}

function AntigravitySection({ state, machines, here }: Pick<PageProps, "state" | "machines" | "here">) {
  const { signIn, dialog } = useAntigravitySignIn({ here });
  const heading = useId();
  const rows = machines.flatMap(({ id, name, status }) => {
    const on = antigravityOn(state, here, id);
    const installs = status === "online" && on === "missing" && installsClis(state, here, id);
    const unread = typeof on === "object" ? on : undefined;
    const agent = state.held[id]?.agents?.find((held) => held.provider === "antigravity") ?? (installs ? ("missing" as const) : unread);
    return agent ? [{ id, name, agent }] : [];
  });
  return (
    <section aria-labelledby={heading} className="flex w-full flex-col items-start">
      <SectionHead id={heading} title={providerLabel("antigravity")} />
      <p className="w-full pt-2 text-[12px] leading-[17px] text-(--set-dim)">
        <Words>{antigravityHelp}</Words>
      </p>
      {rows.length > 0 && (
        <div className="flex w-full flex-col items-start pt-3">
          <ul aria-label={`${providerLabel("antigravity")} machines`} className={table}>
            {rows.map(({ id, name, agent }) => (
              <AntigravityRow key={id} name={name} agent={agent} older={antigravityOn(state, here, id) === "older"} onSignIn={() => signIn({ id, name })} />
            ))}
          </ul>
        </div>
      )}
      {dialog}
    </section>
  );
}

function GrokRow({ account, machine, older, onSignIn, onLeaving }: { account: AccountRecord; machine: string; older: boolean; onSignIn: () => void; onLeaving: (leaving: boolean) => void }) {
  const remove = useMutation({
    mutationFn: () => removeAccount(account.owner, account.id),
    onMutate: () => onLeaving(true),
    onError: () => onLeaving(false),
  });
  return (
    <li className={`flex w-full items-center gap-3 border-b border-(--set-border) p-3.5 last:border-b-0 ${remove.error ? "flex-wrap" : "max-md:flex-wrap"}`}>
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
        <span className="min-w-0 text-[13px] font-semibold break-words text-(--set-text)">{account.email}</span>
        <span className="font-flow-mono text-[11px] whitespace-nowrap text-(--set-muted)">{machine}</span>
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${dots[account.status]}`} />
          <span className={`text-[11px] whitespace-nowrap ${tones[account.status]}`}>{words[account.status]}</span>
        </span>
      </div>
      {older ? (
        <p className="text-[12px] leading-[17px] text-(--set-dim) max-md:w-full">{olderForGrok(machine)}</p>
      ) : (
        <div className="flex items-center gap-2">
          <RowButton onClick={onSignIn}>Sign in again</RowButton>
          <RemoveButton email={account.email} consequence={`Its folder on ${machine} stays, with its sign-in and conversations. Running sessions are not touched.`} pending={remove.isPending} onConfirm={() => remove.mutate()} />
        </div>
      )}
      {remove.error && <Refusal message={remove.error.message} className="w-full" />}
    </li>
  );
}

function GrokSection({ state, machines, here, onAdd, onGone }: Pick<PageProps, "state" | "machines" | "here"> & { onAdd: (open: AddAccountOpen) => void; onGone: () => void }) {
  const heading = useId();
  const leaving = useRef(new Set<string>());
  const rows = machines
    .flatMap(({ id, name }) => grokAccounts(state.accounts, id).map((account) => ({ account, name })))
    .sort((a, b) => a.account.email.localeCompare(b.account.email) || a.name.localeCompare(b.name));
  const label = providerLabel("grok");
  useEffect(() => {
    const gone = [...leaving.current].filter((id) => !rows.some(({ account }) => account.id === id));
    for (const id of gone) leaving.current.delete(id);
    if (gone.length > 0 && lostFocus()) onGone();
  });
  return (
    <section aria-labelledby={heading} className="flex w-full flex-col items-start">
      <SectionHead id={heading} title={label} />
      <div className="flex w-full flex-col items-start pt-3">
        {rows.length === 0 ? (
          <p className="text-[12px] leading-[17px] text-(--set-dim)">{`No ${label} accounts`}</p>
        ) : (
          <ul aria-label={`${label} accounts`} className={table}>
            {rows.map(({ account, name }) => (
              <GrokRow
                key={account.id}
                account={account}
                machine={name}
                older={grokOn(state, here, account.owner) === "older"}
                onSignIn={() => onAdd({ provider: "grok", selected: account.owner, email: account.email })}
                onLeaving={(on) => (on ? leaving.current.add(account.id) : leaving.current.delete(account.id))}
              />
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}

export function SettingsAccounts(props: PageProps) {
  const { state, machines } = props;
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  const { shown, refusal, apply, pending } = useEdits(state.settings.seq, state.settings.accounts);
  const access = settingAccess("account", actingCoordinator(machines, props.here), state.protocols, state.protocol);
  const reason = access.editable ? undefined : access.reason;
  const held = pending || !access.editable;
  const defaults = sessionDefaults(shown);
  const fleet = machines.map((m) => m.id);
  const [adding, setAdding] = useState<AddAccountOpen>();
  const landing = useRef<{ identity: IdentityKey; sent: boolean }>(undefined);
  const root = useRef<HTMLDivElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  useLanding(root, "accounts", spotOn("accounts"));
  useEffect(() => {
    const at = landing.current;
    if (at === undefined) return;
    if (lostFocus()) {
      const target = Array.from(root.current?.querySelectorAll<HTMLElement>("[data-landing]") ?? []).find((el) => el.dataset.landing === at.identity) ?? add.current;
      target?.focus();
    }
    if (pending) at.sent = true;
    else if (at.sent) landing.current = undefined;
  }, [pending, shown]);
  const choose = (change: Partial<SessionDefaults>) => {
    const next = { ...defaults, ...change };
    apply({ where: "defaults", next: withDefaults(shown, next), send: () => saveDefaults(next) });
  };
  const land = (identity: IdentityKey) => {
    landing.current = { identity, sent: false };
  };
  const shared = {
    accounts: state.accounts,
    nameOf,
    records: state.records,
    shown,
    fleet,
    editable: access.editable,
    held,
    reason,
    refusal,
    apply,
    onAdd: setAdding,
  };
  const addButton = (words: string) => (
    <button ref={add} type="button" onClick={() => setAdding({})} className={pageAction}>
      <PlusIcon />
      <span>{words}</span>
    </button>
  );
  const Add = CODEX_OPEN.sessions ? AddAccount : AddClaudeAccount;
  return (
    <div ref={root} data-testid="settings-main" className="flex min-h-full flex-row items-start gap-8 px-10 py-7 max-md:px-4 max-md:py-5 font-flow leading-[normal]" style={mainStyle}>
      <div className="flex min-w-0 flex-1 flex-col items-start gap-6">
        <div className="flex w-full items-end gap-4">
          <div className="flex flex-1 flex-col items-start gap-1.5">
            <h2 className="text-[22px] font-semibold whitespace-nowrap text-(--set-text)">AI accounts</h2>
            <p className="w-full text-[13px] leading-[18px] text-(--set-muted)">Which model new sessions start with, and which accounts they run on.</p>
          </div>
          {CODEX_OPEN.sessions && addButton("Add account")}
        </div>
        <section className="flex w-full flex-col items-start">
          <SectionHead title="Manual sessions and schedules start with" />
          <DefaultRow
            label="Provider"
            sub="Where new sessions get their model."
            value={providerLabel(defaults.provider)}
            current={defaults.provider}
            options={[{ value: "claude", label: providerLabel("claude") }]}
            onChoose={(provider) => choose({ provider })}
            pending={held}
            reason={reason}
          />
          <DefaultModel sub={defaultsCopy.model.help} model={defaults.model} onChoose={(model) => choose({ model })} pending={held} reason={reason} />
          <DefaultEffort sub={effortHelp(defaults.effort)} effort={defaults.effort} onChoose={(effort) => choose({ effort })} pending={held} reason={reason} />
          <div className="flex w-full items-center gap-2 pt-2.5">
            <InfoIcon className="text-(--set-dim)" />
            <p className="text-[12px] whitespace-nowrap text-(--set-dim) max-md:whitespace-normal">The factory keeps its own model and effort.</p>
          </div>
          {refusal?.where === "defaults" && <Refusal message={refusal.message} className="pt-2.5" />}
        </section>
        <ProviderSection provider="claude" {...shared} onAct={land}>
          <div className="flex items-center gap-4 max-md:flex-wrap">
            <p className="w-[420px] text-right text-[11px] leading-[15px] text-(--set-dim) max-md:w-full max-md:text-left">
              Each account is its own Claude Code home. Your CLAUDE.md, MCP servers and commands in ~/.claude do not follow into it.
            </p>
            {!CODEX_OPEN.sessions && addButton("Add Claude account")}
          </div>
        </ProviderSection>
        {CODEX_OPEN.sessions && <ProviderSection provider="codex" {...shared} onAct={land} />}
        {ANTIGRAVITY_OPEN && <AntigravitySection state={state} machines={machines} here={props.here} />}
        {GROK_OPEN && <GrokSection state={state} machines={machines} here={props.here} onAdd={setAdding} onGone={() => add.current?.focus()} />}
      </div>
      <Add open={adding} onClose={() => setAdding(undefined)} machines={machines} here={props.here} fleet={state} />
    </div>
  );
}
