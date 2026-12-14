import { Link } from "@tanstack/react-router";
import { useId, type CSSProperties, type ReactNode } from "react";
import { ChevronIcon, GripIcon, InfoIcon, PlusIcon } from "./accountIcons";
import { groupAccounts, providerLabel, sessionDefaults, type Identity, type SignIn } from "./accounts";
import type { AnyRecord } from "./api";
import type { AccountStatus } from "./generated/wire";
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

function DefaultRow({ label, sub, value }: { label: string; sub: string; value: string }) {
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
        <button type="button" aria-disabled="true" aria-labelledby={`${id}-label ${id}-value`} className={`aria-disabled:cursor-not-allowed flex h-8 w-40 items-center gap-2 rounded-md bg-(--set-card) px-2.5 text-left ${outlined}`}>
          <span id={`${id}-value`} className="flex-1 text-[12px] text-(--set-text)">
            {value}
          </span>
          <ChevronIcon className="text-(--set-muted)" />
        </button>
      </div>
    </div>
  );
}

function RowButton({ children, danger }: { children: string; danger?: boolean }) {
  return (
    <button type="button" aria-disabled="true" className={`aria-disabled:cursor-not-allowed flex h-7 items-center rounded-md px-2.5 text-[12px] font-medium whitespace-nowrap ${danger ? "text-(--set-err)" : "text-(--set-text)"} ${outlined}`}>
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

function AccountRow({ identity, position, machines, records }: { identity: Identity; position: number; machines: string[]; records: AnyRecord[] }) {
  const line = hasLine(identity);
  const signedIn = new Set(identity.signins.map((s) => s.machine));
  const another = identity.signins.every((s) => s.record.status === "ready") && machines.some((m) => !signedIn.has(m));
  return (
    <li
      className={`mb-[-0.5px] box-content flex w-[calc(100%-28px)] items-start gap-3 border-b border-(--set-border) p-3.5 last:mb-0 last:min-h-0 last:border-b-0 ${line ? "min-h-[97.5px]" : "min-h-[76.5px]"}`}
    >
      <div className="flex w-10 items-center gap-1.5 pt-0.5">
        <span role="img" aria-label="Drag to reorder" className="flex cursor-not-allowed">
          <GripIcon className="text-(--set-dim)" />
        </span>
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
        <RowButton>Disable</RowButton>
        <RowButton danger>Remove</RowButton>
      </div>
    </li>
  );
}

function DisabledRow({ identity }: { identity: Identity }) {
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
        <RowButton>Enable</RowButton>
        <RowButton danger>Remove</RowButton>
      </div>
    </li>
  );
}

const table = `flex w-full flex-col items-start overflow-hidden rounded-lg bg-(--set-card) ${outlined}`;

export function SettingsAccounts(props: PageProps) {
  const { state, machines } = props;
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  const { enabled, disabled } = groupAccounts(state.accounts, state.settings.accounts, nameOf);
  const defaults = sessionDefaults(state.settings.accounts);
  const fleet = machines.map((m) => m.id);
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
          <DefaultRow label="Provider" sub="Where new sessions get their model." value={providerLabel(defaults.provider)} />
          <DefaultRow label="Model" sub="The model a new session starts with." value={defaults.model} />
          <DefaultRow label="Effort" sub="The effort a new session starts with." value={defaults.effort} />
          <div className="flex w-full items-center gap-2 pt-2.5">
            <InfoIcon className="text-(--set-dim)" />
            <p className="text-[12px] whitespace-nowrap text-(--set-dim)">The factory keeps its own model and effort.</p>
          </div>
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
            {enabled.length > 0 && (
              <ul aria-label="Claude accounts" className={table}>
                {enabled.map((identity, at) => (
                  <AccountRow key={identity.identity} identity={identity} position={at + 1} machines={fleet} records={state.records} />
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
                    <DisabledRow key={identity.identity} identity={identity} />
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
