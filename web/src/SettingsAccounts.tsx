import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useId, useState, type CSSProperties, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { ChevronIcon, GripIcon, InfoIcon, PlusIcon } from "./accountIcons";
import {
  EFFORTS,
  fullOrder,
  groupAccounts,
  MODELS,
  moved,
  providerLabel,
  saveDefaults,
  saveOrder,
  sendAction,
  sessionDefaults,
  withAction,
  withDefaults,
  withOrder,
  type AccountAction,
  type Identity,
  type SignIn,
} from "./accounts";
import type { AnyRecord } from "./api";
import type { AccountSettings, AccountStatus, IdentityKey, SessionDefaults } from "./generated/wire";
import type { PageProps } from "./SettingsRow";

const edge = "linear-gradient(var(--set-border), var(--set-border))";

const mainStyle: CSSProperties = {
  background: `${edge} left top / calc(100% - 4px) 1px no-repeat, ${edge} left top / 1px 100% no-repeat, var(--set-bg)`,
};

const outlined = "outline-1 outline-offset-[-0.5px] outline-(--set-border) outline-solid";

const words: Record<AccountStatus, string> = {
  ready: "Ready",
  at_limit: "At limit",
  signed_out: "Signed out",
  failed: "Failed",
  unknown: "Unknown",
};

const dots: Record<AccountStatus, string> = {
  ready: "bg-(--set-ok)",
  at_limit: "bg-(--set-warn)",
  signed_out: "bg-(--set-err)",
  failed: "bg-(--set-err)",
  unknown: "bg-(--set-dim)",
};

const tones: Record<AccountStatus, string> = {
  ready: "text-(--set-muted)",
  at_limit: "text-(--set-warn)",
  signed_out: "text-(--set-err)",
  failed: "text-(--set-err)",
  unknown: "text-(--set-muted)",
};

function terminalOf(records: AnyRecord[], signin: SignIn): string | undefined {
  const session = signin.record.at_limit?.session;
  if (!session) return undefined;
  for (const record of records) {
    if (record.kind === "session" && !record.deleted && record.owner === signin.machine && record.body.id === session) return record.body.terminal;
  }
  return undefined;
}

function SectionHead({ title, sub, children }: { title: string; sub?: string; children?: ReactNode }) {
  return (
    <div className="mb-[-0.5px] box-content flex w-[calc(100%-28px)] items-end gap-4 border-b border-(--set-border) pb-2" style={{ height: sub ? 40.5 : 23.5 }}>
      <div className="flex flex-1 flex-col items-start gap-0.5">
        <h3 className="text-[13px] font-semibold whitespace-nowrap text-(--set-text)">{title}</h3>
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

const menu = `z-50 flex min-w-40 flex-col rounded-md bg-(--set-card) p-1 font-flow shadow-lg ${outlined}`;
const menuItem = "flex cursor-default items-center gap-2 rounded px-2 py-1.5 text-[12px] text-(--set-text) outline-none select-none data-highlighted:bg-(--set-raised) data-[state=checked]:font-semibold";

function DefaultRow({ label, sub, value, current, options, onChoose }: { label: string; sub: string; value: string; current: string; options: Option[]; onChoose: (value: string) => void }) {
  const id = useId();
  return (
    <div className="mb-[-0.5px] box-content flex h-[59.5px] w-[calc(100%-28px)] items-center gap-6 border-b border-(--set-border) py-3">
      <div className="flex flex-1 flex-col items-start gap-[3px]">
        <p id={`${id}-label`} className="text-[13px] font-medium whitespace-nowrap text-(--set-text)">
          {label}
        </p>
        <p className="w-full text-[12px] leading-[17px] text-(--set-dim)">{sub}</p>
      </div>
      <div className="flex w-[340px] flex-col items-end">
        <DropdownMenu.Root modal={false}>
          <DropdownMenu.Trigger asChild>
            <button type="button" aria-labelledby={`${id}-label ${id}-value`} className={`flex h-8 w-40 items-center gap-2 rounded-md bg-(--set-card) px-2.5 text-left ${outlined}`}>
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
                    {option.label}
                  </DropdownMenu.RadioItem>
                ))}
              </DropdownMenu.RadioGroup>
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      </div>
    </div>
  );
}

function RowButton({ children, danger, onClick }: { children: string; danger?: boolean; onClick: () => void }) {
  return (
    <button type="button" onClick={onClick} className={`flex h-7 items-center rounded-md px-2.5 text-[12px] font-medium whitespace-nowrap ${danger ? "text-(--set-err)" : "text-(--set-text)"} ${outlined}`}>
      {children}
    </button>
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

function StatusLine({ identity, records }: { identity: Identity; records: AnyRecord[] }) {
  const atLimit = identity.signins.find((s) => s.record.status === "at_limit");
  const signedOut = identity.signins.find((s) => s.record.status === "signed_out");
  const link = "text-[11px] font-medium whitespace-nowrap";
  if (atLimit) {
    const terminal = terminalOf(records, atLimit);
    const name = atLimit.record.at_limit?.name ?? "";
    return (
      <div data-testid="status-line" className="flex items-center gap-1 text-(--set-warn)">
        <span className="text-[11px] whitespace-nowrap">{`Hit its usage limit on ${atLimit.name} during session ${name}. Starts on ${atLimit.name} stop until a model turn completes.`}</span>
        {terminal ? (
          <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className={link}>
            Try again
          </Link>
        ) : (
          <span className={link}>Try again</span>
        )}
      </div>
    );
  }
  if (signedOut) {
    return (
      <div data-testid="status-line" className="flex items-center gap-1 text-(--set-err)">
        <span className="text-[11px] whitespace-nowrap">{`Signed out on ${signedOut.name}.`}</span>
        <button type="button" aria-disabled="true" className={`aria-disabled:cursor-not-allowed ${link}`}>
          Sign in again
        </button>
      </div>
    );
  }
  return null;
}

function hasLine(identity: Identity): boolean {
  return identity.signins.some((s) => s.record.status === "at_limit" || s.record.status === "signed_out");
}

interface Reorder {
  dragging: boolean;
  start: (identity: IdentityKey) => void;
  end: () => void;
  drop: (target: IdentityKey) => boolean;
  step: (identity: IdentityKey, by: -1 | 1) => void;
}

function AccountRow({ identity, position, machines, records, reorder, act }: { identity: Identity; position: number; machines: string[]; records: AnyRecord[]; reorder: Reorder; act: (action: AccountAction) => void }) {
  const line = hasLine(identity);
  const signedIn = new Set(identity.signins.map((s) => s.machine));
  const another = identity.signins.every((s) => s.record.status === "ready") && machines.some((m) => !signedIn.has(m));
  return (
    <li
      onDragOver={(e: DragEvent) => {
        if (reorder.dragging) e.preventDefault();
      }}
      onDrop={(e: DragEvent) => {
        if (reorder.drop(identity.identity)) e.preventDefault();
      }}
      className={`mb-[-0.5px] box-content flex w-[calc(100%-28px)] items-start gap-3 border-b border-(--set-border) p-3.5 last:mb-0 last:min-h-0 last:border-b-0 ${line ? "min-h-[97.5px]" : "min-h-[76.5px]"}`}
    >
      <div className="flex w-10 items-center gap-1.5 pt-0.5">
        <button
          type="button"
          draggable
          aria-label="Drag to reorder"
          className="flex cursor-grab active:cursor-grabbing"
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
            reorder.step(identity.identity, by);
          }}
        >
          <GripIcon className="text-(--set-dim)" />
        </button>
        <span data-testid="account-position" className="font-flow-mono text-[11px] whitespace-nowrap text-(--set-dim)">
          {position}
        </span>
      </div>
      <div className="flex flex-1 flex-col items-start gap-2">
        <div className="flex items-center gap-2">
          <span data-testid="account-email" className="font-flow-mono text-[13px] font-semibold whitespace-nowrap text-(--set-text)">
            {identity.email}
          </span>
          <PlanChip plan={identity.plan} />
        </div>
        <div className="flex items-center gap-1.5">
          {identity.signins.map((s) => (
            <Chip key={s.record.id} signin={s} />
          ))}
          {another && (
            <button type="button" aria-disabled="true" className="aria-disabled:cursor-not-allowed text-[11px] font-medium whitespace-nowrap text-(--set-accent-text)">
              Sign in on another machine
            </button>
          )}
        </div>
        <StatusLine identity={identity} records={records} />
      </div>
      <div className="flex items-center gap-2">
        <RowButton onClick={() => act("disable")}>Disable</RowButton>
        <RowButton danger onClick={() => act("remove")}>
          Remove
        </RowButton>
      </div>
    </li>
  );
}

function DisabledRow({ identity, act }: { identity: Identity; act: (action: AccountAction) => void }) {
  return (
    <li className="flex w-full items-center gap-3 p-3.5">
      <div className="flex flex-1 items-center gap-2 pl-[52px] opacity-50">
        <span className="font-flow-mono text-[13px] font-semibold whitespace-nowrap text-(--set-text)">{identity.email}</span>
        <PlanChip plan={identity.plan} disabled />
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className="size-1.5 rounded-[3px] bg-(--set-dim)" />
          <span className="text-[11px] whitespace-nowrap text-(--set-muted)">Disabled</span>
        </span>
      </div>
      <div className="flex items-center gap-2">
        <RowButton onClick={() => act("enable")}>Enable</RowButton>
        <RowButton danger onClick={() => act("remove")}>
          Remove
        </RowButton>
      </div>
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
  where: "defaults" | "accounts";
  next: AccountSettings;
  send: () => Promise<void>;
}

interface Sent {
  seq: number;
  accounts: AccountSettings;
}

function useEdits(seq: number, saved: AccountSettings | undefined) {
  const [sent, setSent] = useState<Sent>();
  if (sent !== undefined && sent.seq !== seq) setSent(undefined);
  const shown = sent?.seq === seq ? sent.accounts : saved;
  const edit = useMutation({
    mutationFn: (e: Edit) => e.send(),
    onMutate: (e: Edit) => {
      const before = sent;
      setSent({ seq, accounts: e.next });
      return { before };
    },
    onError: (_error, _edit, context) => setSent(context?.before),
  });
  const refusal = edit.error ? { where: edit.variables?.where, message: edit.error.message } : undefined;
  return { shown, refusal, apply: (e: Edit) => edit.mutate(e) };
}

const table = `flex w-full flex-col items-start overflow-hidden rounded-lg bg-(--set-card) ${outlined}`;

export function SettingsAccounts(props: PageProps) {
  const { state, machines } = props;
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  const { shown, refusal, apply } = useEdits(state.settings.seq, state.settings.accounts);
  const { enabled, disabled } = groupAccounts(state.accounts, shown, nameOf);
  const defaults = sessionDefaults(shown);
  const fleet = machines.map((m) => m.id);
  const [dragging, setDragging] = useState<IdentityKey>();
  const keys = [...enabled, ...disabled].map((i) => i.identity);
  const reorderTo = (from: IdentityKey, to: IdentityKey) => {
    const order = moved(fullOrder(shown, keys), from, to);
    if (order) apply({ where: "accounts", next: withOrder(shown, order), send: () => saveOrder(order) });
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
  const act = (identity: IdentityKey) => (action: AccountAction) => apply({ where: "accounts", next: withAction(shown, action, identity), send: () => sendAction(action, identity) });
  const choose = (change: Partial<SessionDefaults>) => {
    const next = { ...defaults, ...change };
    apply({ where: "defaults", next: withDefaults(shown, next), send: () => saveDefaults(next) });
  };
  const models = MODELS.includes(defaults.model) ? MODELS : [...MODELS, defaults.model];
  const options = (values: string[]): Option[] => values.map((value) => ({ value, label: value }));
  return (
    <div data-testid="settings-main" className="flex min-h-full flex-row items-start gap-8 px-10 py-7 font-flow leading-[normal]" style={mainStyle}>
      <div className="flex flex-1 flex-col items-start gap-6">
        <div className="flex w-full items-end gap-4">
          <div className="flex flex-1 flex-col items-start gap-1.5">
            <h2 className="text-[22px] font-semibold whitespace-nowrap text-(--set-text)">AI accounts</h2>
            <p className="w-full text-[13px] leading-[18px] text-(--set-muted)">Which model new sessions start with, and which accounts they run on.</p>
          </div>
        </div>
        <section className="flex w-full flex-col items-start">
          <SectionHead title="Defaults for new sessions" />
          <DefaultRow
            label="Provider"
            sub="Where new sessions get their model."
            value={providerLabel(defaults.provider)}
            current={defaults.provider}
            options={[{ value: "claude", label: providerLabel("claude") }]}
            onChoose={(provider) => choose({ provider })}
          />
          <DefaultRow label="Model" sub="The model a new session starts with." value={defaults.model} current={defaults.model} options={options(models)} onChoose={(model) => choose({ model })} />
          <DefaultRow label="Effort" sub="The effort a new session starts with." value={defaults.effort} current={defaults.effort} options={options(EFFORTS)} onChoose={(effort) => choose({ effort })} />
          <div className="flex w-full items-center gap-2 pt-2.5">
            <InfoIcon className="text-(--set-dim)" />
            <p className="text-[12px] whitespace-nowrap text-(--set-dim)">The factory keeps its own model and effort.</p>
          </div>
          {refusal?.where === "defaults" && <Refusal message={refusal.message} className="pt-2.5" />}
        </section>
        <section className="flex w-full flex-col items-start">
          <SectionHead title="Claude" sub="Preferred where signed in, top to bottom">
            <div className="flex items-center gap-4">
              <p className="w-[420px] text-right text-[11px] leading-[15px] text-(--set-dim)">
                Each account is its own Claude Code home. Your CLAUDE.md, MCP servers and commands in ~/.claude do not follow into it.
              </p>
              <button type="button" aria-disabled="true" className="aria-disabled:cursor-not-allowed flex h-[30px] items-center gap-1.5 rounded-md bg-(--set-accent) px-[11px] text-(--set-on-accent)">
                <PlusIcon />
                <span className="text-[12px] font-semibold whitespace-nowrap">Add Claude account</span>
              </button>
            </div>
          </SectionHead>
          <div className="flex w-full flex-col items-start pt-3">
            {refusal?.where === "accounts" && <Refusal message={refusal.message} className="pb-3" />}
            {enabled.length > 0 && (
              <ul aria-label="Claude accounts" className={table}>
                {enabled.map((identity, at) => (
                  <AccountRow key={identity.identity} identity={identity} position={at + 1} machines={fleet} records={state.records} reorder={reorder} act={act(identity.identity)} />
                ))}
              </ul>
            )}
            {disabled.length > 0 && (
              <>
                <div className="flex pt-5 pb-2">
                  <p className="font-flow-mono text-[10px] tracking-[1px] whitespace-nowrap text-(--set-dim) uppercase">Disabled</p>
                </div>
                <ul aria-label="Disabled accounts" className={table}>
                  {disabled.map((identity) => (
                    <DisabledRow key={identity.identity} identity={identity} act={act(identity.identity)} />
                  ))}
                </ul>
              </>
            )}
          </div>
        </section>
      </div>
    </div>
  );
}
