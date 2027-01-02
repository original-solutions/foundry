import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useId, useRef, type ReactNode } from "react";
import { AccessSwitch, accessLines, antigravityLines, machinesOf, useAntigravityAccountLines, useGrokLines, type AccessLine, type SignInLine } from "./accessRows";
import { accountRows, antigravityRows, problemOf, type AccountCell, type TableRow } from "./accountCells";
import { EffortSegments, ModelControl, ProviderControl } from "./AccountDefaults";
import { focusRing, insetRing } from "./AccountDialog";
import { PlusIcon } from "./accountIcons";
import { asksSignIn, MenuContent, ownLogin, ProblemLines, Retry, RowItems, signInTo } from "./accountMenu";
import { eachMachine, menuItem, Refusal, type Accounts, type Ordered } from "./accountParts";
import { providerLabel } from "./accounts";
import { DisabledLine } from "./AccountTable";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";
import { PhoneHeading, PhoneWay, phoneCard, phoneLink, phoneOverlay, phoneRow, phoneSub } from "./MachinePhone";
import { ReorderGrip } from "./ReorderGrip";
import { LockedReason } from "./SettingsFactory";
import { ChevronRightIcon } from "./workflowIcons";

const words = "text-[14px] leading-[19px] text-(--set-muted)";
const go = `${phoneLink} rounded ${focusRing}`;
const second = `truncate ${phoneSub}`;

function AddButton({ accounts: { holdAdd, setAdding }, className }: { accounts: Accounts; className: string }) {
  return (
    <button
      ref={holdAdd}
      type="button"
      onClick={() => setAdding({})}
      className={`flex h-[46px] w-full shrink-0 items-center justify-center gap-2 rounded-[9px] bg-(--set-accent) text-[14px] font-semibold text-(--set-on-accent) ${focusRing} ${className}`}>
      <PlusIcon />
      <span>Add account</span>
    </button>
  );
}

function CellLine({ accounts, row, cell }: { accounts: Accounts; row: TableRow; cell: AccountCell }) {
  const action = problemOf(accounts.state.records, row, cell)?.action;
  const head = (
    <DropdownMenu.Label title={cell.title} className={`max-w-72 truncate px-2 py-1.5 text-[12px] text-(--set-muted) ${cell.dim ? "opacity-60" : ""}`}>
      {cell.label.slice(row.name.length + 4)}
    </DropdownMenu.Label>
  );
  if (cell.offline) return head;
  const own = ownLogin(row);
  const signIn = !own ? asksSignIn(cell.state) || action?.kind === "sign_in" : cell.state === "sign_in" && !cell.dim;
  return (
    <>
      {head}
      {action?.kind === "retry" && (
        <DropdownMenu.Item asChild>
          <Retry terminal={action.terminal} className={menuItem}>{`Try again on ${cell.machine.name}`}</Retry>
        </DropdownMenu.Item>
      )}
      {signIn && (
        <DropdownMenu.Item className={menuItem} onSelect={() => (own ? accounts.signInToAntigravity(cell.machine) : accounts.setAdding(signInTo(row, cell)))}>
          {`${cell.state === "sign_in" ? "Sign in" : "Sign in again"} on ${cell.machine.name}`}
        </DropdownMenu.Item>
      )}
    </>
  );
}

function AccountLine({ accounts, row, position, ordered }: { accounts: Accounts; row: TableRow; position: number; ordered?: Ordered }) {
  const from = useRef<HTMLButtonElement>(null);
  const { identity } = row;
  const under = [row.second, row.cells.some((cell) => cell.state === "first") && identity ? "First choice" : undefined].filter(Boolean).join(" · ");
  const on = identity ? identity.signins.length : row.cells.filter((cell) => cell.record || cell.state === "first").length;
  return (
    <li className={`${phoneRow} gap-0! px-0! ${ANTIGRAVITY_ACCOUNTS_OPEN && !identity ? "before:left-4!" : "before:left-[52px]!"} ${under ? "h-[69px]" : "h-[54px]"}`} {...(identity && ordered?.dropTarget(identity.identity))}>
      {identity && ordered ? (
        <ReorderGrip
          id={identity.identity}
          name={identity.email}
          label="Drag to reorder"
          reorder={ordered.reorder}
          pending={accounts.held}
          className={`ml-3 flex size-[30px] shrink-0 touch-none items-center justify-center rounded-lg font-flow-mono text-[13px] font-semibold text-(--set-muted) aria-disabled:opacity-50 ${focusRing} ${position === 1 ? "bg-(--set-accent-wash)" : "bg-(--set-raised)"}`}>
          {String(position).padStart(2, "0")}
        </ReorderGrip>
      ) : ANTIGRAVITY_ACCOUNTS_OPEN ? null : (
        <span aria-hidden="true" className="ml-3 flex size-[30px] shrink-0 items-center justify-center rounded-lg bg-(--set-accent-wash) font-flow-mono text-[13px] font-semibold text-(--set-muted)">
          01
        </span>
      )}
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger asChild>
          <button ref={from} type="button" data-landing={identity?.identity} className={`flex h-full min-w-0 flex-1 items-center gap-2 pr-3 ${ANTIGRAVITY_ACCOUNTS_OPEN && !identity ? "pl-[15px]" : "pl-2.5"} text-left ${insetRing}`}>
            <span className="flex min-w-0 flex-1 flex-col gap-1">
              <span data-testid="account-email" title={row.name} className="truncate text-[15px] text-(--set-text)">
                {row.name}
              </span>
              {under && <span className={second}>{under}</span>}
            </span>
            <span className="shrink-0 text-[14px] text-(--set-accent-text)">{machinesOf(on)}</span>
            <ChevronRightIcon className="shrink-0 text-(--set-dim)" />
          </button>
        </DropdownMenu.Trigger>
        <MenuContent title={row.name}>
          {row.cells.map((cell) => (
            <CellLine key={cell.machine.id} accounts={accounts} row={row} cell={cell} />
          ))}
          {(identity || ANTIGRAVITY_ACCOUNTS_OPEN) && <DropdownMenu.Separator className="my-1 h-px bg-(--set-border)" />}
          <RowItems accounts={accounts} row={row} from={from} asked={row.cells.some((cell) => !cell.offline && asksSignIn(cell.state))} />
        </MenuContent>
      </DropdownMenu.Root>
    </li>
  );
}

function ProviderList({ accounts, label, rows, ordered }: { accounts: Accounts; label: string; rows: TableRow[]; ordered?: Ordered }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="w-full">
      <PhoneHeading id={heading}>{label}</PhoneHeading>
      {rows.length > 0 ? (
        <ul aria-label={`${label} accounts`} className={phoneCard}>
          {rows.map((row, at) => (
            <AccountLine key={row.key} accounts={accounts} row={row} position={at + 1} ordered={ordered} />
          ))}
        </ul>
      ) : (
        <p className={`mt-3.5 ${words}`}>{`No ${label} accounts`}</p>
      )}
    </section>
  );
}

export function PhoneAccounts({ accounts }: { accounts: Accounts }) {
  const claude = accountRows(accounts, "claude");
  const codex = accountRows(accounts, "codex");
  const antigravity = antigravityRows(accounts);
  const { refusal, reason } = accounts;
  return (
    <div className="flex w-full min-w-0 flex-col pb-8">
      <h2 className="text-[26px] text-(--set-text)">AI accounts</h2>
      <p className={`pt-3.5 ${words}`}>Manual sessions and schedules use these defaults. Factory runs use their own settings.</p>
      <div className="flex flex-col gap-[15px]">
        <PhoneHeading
          action={
            <Link to="/settings/$category" params={{ category: "factory" }} className={go}>
              {"Factory  →"}
            </Link>
          }>
          Session defaults
        </PhoneHeading>
        <ProviderControl accounts={accounts} phone />
        <ModelControl accounts={accounts} phone />
        <EffortSegments accounts={accounts} />
        {reason && <LockedReason reason={reason} className="" />}
        {refusal?.where === "defaults" && <Refusal message={refusal.message} className="" />}
      </div>
      <AddButton accounts={accounts} className="mt-3.5" />
      <div className="flex flex-col gap-[13px]">
        <PhoneHeading
          action={
            <Link to="/settings/accounts/access" className={go}>
              {"Access  →"}
            </Link>
          }>
          Account priority
        </PhoneHeading>
        <p className={words}>{`Drag to reorder within each provider. ${eachMachine}`}</p>
        {refusal && refusal.where !== "defaults" && <Refusal message={refusal.message} className="" />}
      </div>
      <ProviderList accounts={accounts} label={providerLabel("claude")} rows={claude.enabled} ordered={accounts.provider("claude")} />
      <ProviderList accounts={accounts} label={providerLabel("codex")} rows={codex.enabled} ordered={accounts.provider("codex")} />
      <ProviderList accounts={accounts} label={providerLabel("antigravity")} rows={antigravity} />
      <div className="flex flex-col gap-3 pt-5 pb-1.5">
        <ProblemLines accounts={accounts} rows={[...claude.enabled, ...codex.enabled, ...antigravity]} />
        <DisabledLine count={claude.disabled.length + codex.disabled.length} />
        {reason && <LockedReason reason={reason} className="" />}
        {!ANTIGRAVITY_ACCOUNTS_OPEN && <p className={words}>Each machine uses its active Google login. Run /logout to switch accounts.</p>}
        <p className={words}>Claude accounts have separate homes. CLAUDE.md, MCP servers and commands in ~/.claude don’t carry over.</p>
      </div>
      <nav aria-label="More about accounts">
        <ul className={phoneCard}>
          <PhoneWay>
            <Link to="/settings/accounts/access" className={phoneOverlay}>
              Grok and provider access
            </Link>
          </PhoneWay>
          <PhoneWay>
            <Link to="/settings/$category" params={{ category: "machines" }} className={phoneOverlay}>
              Machine sign-ins
            </Link>
          </PhoneWay>
        </ul>
      </nav>
    </div>
  );
}

const quiet = `shrink-0 rounded py-2 text-[14px] text-(--set-muted) aria-disabled:opacity-50 ${focusRing}`;
const act = `flex shrink-0 items-center gap-2 rounded py-2 text-[14px] text-(--set-accent-text) ${focusRing}`;
const Chevron = () => <ChevronRightIcon className="text-(--set-dim)" />;

function Group({ title, label, empty, children }: { title: string; label: string; empty?: string; children: ReactNode }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="w-full">
      <PhoneHeading id={heading}>{title}</PhoneHeading>
      {empty ? (
        <p className={`mt-3.5 ${words}`}>{empty}</p>
      ) : (
        <ul aria-label={label} className={phoneCard}>
          {children}
        </ul>
      )}
    </section>
  );
}

function AccessRow({ accounts, line }: { accounts: Accounts; line: AccessLine }) {
  const { identity, provider, position, on, ordered, elsewhere, detail } = line;
  const from = useRef<HTMLButtonElement>(null);
  return (
    <li className={`${phoneRow} min-h-[69px]`} {...(on ? ordered.dropTarget(identity.identity) : {})}>
      <span className="flex min-w-0 flex-1 flex-col gap-1">
        <span data-testid="access-account" title={identity.email} className="truncate text-[15px] text-(--set-text)">{`${providerLabel(provider)} · ${identity.email}`}</span>
        <span data-testid="access-detail" className={second}>
          {detail.slice(1).join(" · ")}
        </span>
      </span>
      <AccessSwitch accounts={accounts} line={line} />
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger asChild>
          <button ref={from} type="button" aria-label={`Actions for ${identity.email}`} className={`flex size-8 shrink-0 items-center justify-end rounded ${focusRing}`}>
            <Chevron />
          </button>
        </DropdownMenu.Trigger>
        <MenuContent title={on ? `${detail[0]} · place ${position}` : detail[0]}>
          {elsewhere && (
            <DropdownMenu.Item className={menuItem} onSelect={elsewhere}>
              Sign in elsewhere
            </DropdownMenu.Item>
          )}
          <DropdownMenu.Item disabled={accounts.held} title={accounts.reason} className={`${menuItem} text-(--set-err) data-disabled:opacity-50`} onSelect={() => ordered.askRemove(identity, from.current)}>
            Remove
          </DropdownMenu.Item>
        </MenuContent>
      </DropdownMenu.Root>
    </li>
  );
}

function SignInItem({ line }: { line: SignInLine }) {
  return (
    <li className={`${phoneRow} min-h-[69px]`}>
      <span className="flex min-w-0 flex-1 flex-col gap-1">
        <span title={line.account.email} className="truncate text-[15px] text-(--set-text)">
          {line.account.email}
        </span>
        <span className={second}>{`${line.machine} · ${line.status.toLowerCase()}`}</span>
        {line.refused && <Refusal message={line.refused} className="" />}
      </span>
      {line.older ? (
        <span className="w-40 py-2 text-[12px] text-(--set-muted)">{line.older}</span>
      ) : (
        <>
          <button type="button" className={quiet} onClick={(e) => line.askRemove(e.currentTarget)}>
            Remove
          </button>
          <button type="button" className={act} onClick={line.signIn}>
            <span>{line.signInWords}</span>
            <Chevron />
          </button>
        </>
      )}
    </li>
  );
}

export function PhoneAccess({ accounts }: { accounts: Accounts }) {
  const grok = useGrokLines(accounts);
  const antigravity = antigravityLines(accounts);
  const added = useAntigravityAccountLines(accounts);
  const lines = accessLines(accounts);
  const { refusal, reason } = accounts;
  return (
    <div className="flex w-full min-w-0 flex-col pb-8">
      <h2 className="text-[26px] text-(--set-text)">Account access</h2>
      <Group title={providerLabel("grok")} label="Grok accounts" empty={grok.length === 0 ? "No Grok accounts" : undefined}>
        {grok.map((line) => (
          <SignInItem key={line.account.id} line={line} />
        ))}
      </Group>
      <Group title={providerLabel("antigravity")} label="Antigravity machines" empty={antigravity.length === 0 ? "No machine has reported its Antigravity yet" : undefined}>
        {antigravity.map(({ id, name, login, status, older, signIn, settings }) => (
          <li key={id} className={`${phoneRow} min-h-[54px]`}>
            <span className={`flex min-w-0 flex-1 flex-col gap-1 ${older ? "py-2" : ""}`}>
              <span title={name} className="truncate text-[15px] text-(--set-text)">
                {login ?? name}
              </span>
              {login && <span className={second}>{`${name} · ${status.toLowerCase()}`}</span>}
              {older && <span className="text-[12px] text-(--set-muted)">{older}</span>}
            </span>
            {!settings && !login && <span className="shrink-0 text-[14px] text-(--set-muted)">{status}</span>}
            {signIn && (
              <button type="button" className={act} onClick={signIn}>
                <span>Sign in</span>
                <Chevron />
              </button>
            )}
            {settings && (
              <Link to="/settings/machines/$machine" params={{ machine: id }} aria-label={`${status}. Machine settings for ${name}`} className={act}>
                <span>{login ? "Machine settings" : status}</span>
                <Chevron />
              </Link>
            )}
          </li>
        ))}
        {added.map((line) => (
          <SignInItem key={line.account.id} line={line} />
        ))}
      </Group>
      <Group title="Claude and Codex" label="Claude and Codex accounts" empty={lines.length === 0 ? "No Claude or Codex accounts" : undefined}>
        {lines.map((line) => (
          <AccessRow key={`${line.provider} ${line.identity.identity}`} accounts={accounts} line={line} />
        ))}
      </Group>
      {reason && <LockedReason reason={reason} className="pt-3" />}
      {refusal && <Refusal message={refusal.message} className="pt-3" />}
      <AddButton accounts={accounts} className="mt-3" />
    </div>
  );
}
