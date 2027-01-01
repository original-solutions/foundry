import { Link, type LinkProps } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useId, useRef, type ReactNode } from "react";
import { AccessSwitch, accessLines, antigravityLines, machinesOf, useGrokLines, type AccessLine } from "./accessRows";
import { accountRows, antigravityRow, problemOf, type AccountCell, type TableRow } from "./accountCells";
import { EffortSegments, ModelControl, ProviderControl } from "./AccountDefaults";
import { focusRing, outlined } from "./AccountDialog";
import { PlusIcon } from "./accountIcons";
import { asksSignIn, MenuContent, ProblemLines, Retry, RowItems, signInTo } from "./accountMenu";
import { menuItem, Refusal, type Accounts, type Ordered } from "./accountParts";
import { providerLabel } from "./accounts";
import { ChevronRightIcon } from "./accountTableIcons";
import { DisabledLine } from "./AccountTable";
import { LockedReason } from "./SettingsFactory";

const card = `flex w-full flex-col overflow-hidden rounded-xl bg-(--set-card) ${outlined}`;
const words = "text-[14px] leading-[19px] text-(--set-muted)";
const go = `shrink-0 rounded text-[13px] font-semibold whitespace-pre text-(--set-accent-text) ${focusRing}`;
const second = "truncate text-[12.5px] text-(--set-muted)";

function Title({ children, id, link }: { children: ReactNode; id?: string; link?: ReactNode }) {
  return (
    <div className="flex w-full items-center justify-between gap-3">
      <h3 id={id} className="text-[17px] text-(--set-text)">
        {children}
      </h3>
      {link}
    </div>
  );
}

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

const Divider = ({ inset = "left-[52px]" }: { inset?: string }) => <span aria-hidden="true" className={`absolute top-0 right-0 h-px bg-(--set-border) ${inset}`} />;

function CellLine({ accounts, row, cell }: { accounts: Accounts; row: TableRow; cell: AccountCell }) {
  const action = problemOf(accounts.state.records, row, cell)?.action;
  const head = (
    <DropdownMenu.Label title={cell.title} className={`max-w-72 truncate px-2 py-1.5 text-[12px] text-(--set-muted) ${cell.dim ? "opacity-60" : ""}`}>
      {cell.label.slice(row.name.length + 4)}
    </DropdownMenu.Label>
  );
  if (cell.offline) return head;
  const identity = row.provider !== "antigravity";
  const signIn = identity ? asksSignIn(cell.state) || action?.kind === "sign_in" : cell.state === "sign_in" && !cell.dim;
  return (
    <>
      {head}
      {action?.kind === "retry" && (
        <DropdownMenu.Item asChild>
          <Retry terminal={action.terminal} className={menuItem}>{`Try again on ${cell.machine.name}`}</Retry>
        </DropdownMenu.Item>
      )}
      {signIn && (
        <DropdownMenu.Item className={menuItem} onSelect={() => (identity ? accounts.setAdding(signInTo(row, cell.state === "sign_in" ? cell : { ...cell, state: "signed_out" })) : accounts.signInToAntigravity(cell.machine))}>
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
  const on = identity ? identity.signins.length : row.cells.filter((cell) => cell.state === "first").length;
  return (
    <li className={`relative flex items-center ${under ? "h-[69px]" : "h-[54px]"}`} {...(identity && ordered?.dropTarget(identity.identity))}>
      {position > 1 && <Divider />}
      {identity && ordered ? (
        <button
          type="button"
          aria-label="Drag to reorder"
          {...ordered.grip(identity)}
          className={`ml-3 flex size-[30px] shrink-0 touch-none items-center justify-center rounded-lg font-flow-mono text-[13px] font-semibold text-(--set-muted) aria-disabled:opacity-50 ${focusRing} ${position === 1 ? "bg-(--set-accent-wash)" : "bg-(--set-raised)"}`}>
          {String(position).padStart(2, "0")}
        </button>
      ) : (
        <span aria-hidden="true" className="ml-3 flex size-[30px] shrink-0 items-center justify-center rounded-lg bg-(--set-accent-wash) font-flow-mono text-[13px] font-semibold text-(--set-muted)">
          01
        </span>
      )}
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger asChild>
          <button ref={from} type="button" data-landing={identity?.identity} className={`flex h-full min-w-0 flex-1 items-center gap-2 pr-3 pl-2.5 text-left ${focusRing}`}>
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
          {identity && <DropdownMenu.Separator className="my-1 h-px bg-(--set-border)" />}
          <RowItems accounts={accounts} row={row} from={from} />
        </MenuContent>
      </DropdownMenu.Root>
    </li>
  );
}

function ProviderList({ accounts, label, rows, ordered }: { accounts: Accounts; label: string; rows: TableRow[]; ordered?: Ordered }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="flex w-full flex-col gap-[13px] pt-[27px]">
      <Title id={heading}>{label}</Title>
      {rows.length > 0 ? (
        <ul aria-label={`${label} accounts`} className={card}>
          {rows.map((row, at) => (
            <AccountLine key={row.key} accounts={accounts} row={row} position={at + 1} ordered={ordered} />
          ))}
        </ul>
      ) : (
        <p className={words}>{`No ${label} accounts`}</p>
      )}
    </section>
  );
}

function CardLink({ children, first, ...rest }: { first?: boolean; children: ReactNode } & LinkProps) {
  return (
    <Link {...rest} className={`relative flex h-[54px] items-center justify-between px-3.5 text-[15px] text-(--set-text) ${focusRing}`}>
      {!first && <Divider inset="left-3.5" />}
      <span>{children}</span>
      <ChevronRightIcon className="text-(--set-dim)" />
    </Link>
  );
}

export function PhoneAccounts({ accounts }: { accounts: Accounts }) {
  const claude = accountRows(accounts, "claude");
  const codex = accountRows(accounts, "codex");
  const antigravity = antigravityRow(accounts);
  const { refusal, reason } = accounts;
  return (
    <div className="flex w-full min-w-0 flex-col pb-8">
      <h2 className="text-[26px] text-(--set-text)">AI accounts</h2>
      <p className={`pt-3.5 ${words}`}>Manual sessions and schedules use these defaults. Factory runs use their own settings.</p>
      <div className="flex flex-col gap-[15px] pt-[26px]">
        <Title
          link={
            <Link to="/settings/$category" params={{ category: "factory" }} className={go}>
              {"Factory  →"}
            </Link>
          }>
          Session defaults
        </Title>
        <ProviderControl accounts={accounts} phone />
        <ModelControl accounts={accounts} phone />
        <EffortSegments accounts={accounts} />
        {reason && <LockedReason reason={reason} className="" />}
        {refusal?.where === "defaults" && <Refusal message={refusal.message} className="" />}
      </div>
      <AddButton accounts={accounts} className="mt-3.5" />
      <div className="flex flex-col gap-[13px] pt-6">
        <Title
          link={
            <Link to="/settings/accounts/access" className={go}>
              {"Access  →"}
            </Link>
          }>
          Account priority
        </Title>
        <p className={words}>Drag to reorder within each provider. Each machine uses the first account in the list that was added there.</p>
        {refusal && refusal.where !== "defaults" && <Refusal message={refusal.message} className="" />}
      </div>
      <ProviderList accounts={accounts} label={providerLabel("claude")} rows={claude.enabled} ordered={accounts.provider("claude")} />
      <ProviderList accounts={accounts} label={providerLabel("codex")} rows={codex.enabled} ordered={accounts.provider("codex")} />
      <ProviderList accounts={accounts} label={providerLabel("antigravity")} rows={[antigravity]} />
      <div className="flex flex-col gap-3 py-5">
        <ProblemLines accounts={accounts} rows={[...claude.enabled, ...codex.enabled, antigravity]} />
        <DisabledLine count={claude.disabled.length + codex.disabled.length} />
        {reason && <LockedReason reason={reason} className="" />}
        <p className={words}>Each machine uses its active Google login. Run /logout to switch accounts.</p>
        <p className={words}>Claude accounts have separate homes. CLAUDE.md, MCP servers and commands in ~/.claude don’t carry over.</p>
      </div>
      <nav aria-label="More about accounts" className={card}>
        <CardLink first to="/settings/accounts/access">
          Grok and provider access
        </CardLink>
        <CardLink to="/settings/$category" params={{ category: "machines" }}>
          Machine sign-ins
        </CardLink>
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
    <section aria-labelledby={heading} className="flex w-full flex-col gap-[13px] pt-[27px]">
      <Title id={heading}>{title}</Title>
      {empty ? (
        <p className={words}>{empty}</p>
      ) : (
        <ul aria-label={label} className={card}>
          {children}
        </ul>
      )}
    </section>
  );
}

function AccessRow({ accounts, line, first }: { accounts: Accounts; line: AccessLine; first: boolean }) {
  const { identity, provider, position, on, ordered, elsewhere, detail } = line;
  const from = useRef<HTMLButtonElement>(null);
  return (
    <li className="relative flex min-h-[69px] items-center gap-2.5 px-3.5" {...(on ? ordered.dropTarget(identity.identity) : {})}>
      {!first && <Divider inset="left-3.5" />}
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

export function PhoneAccess({ accounts }: { accounts: Accounts }) {
  const grok = useGrokLines(accounts);
  const antigravity = antigravityLines(accounts);
  const lines = accessLines(accounts);
  const { refusal, reason } = accounts;
  return (
    <div className="flex w-full min-w-0 flex-col pb-8">
      <h2 className="text-[26px] text-(--set-text)">Account access</h2>
      <Group title={providerLabel("grok")} label="Grok accounts" empty={grok.length === 0 ? "No Grok accounts" : undefined}>
        {grok.map((line, at) => (
          <li key={line.account.id} className="relative flex min-h-[69px] items-center gap-3 px-3.5">
            {at > 0 && <Divider inset="left-3.5" />}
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
        ))}
      </Group>
      <Group title={providerLabel("antigravity")} label="Antigravity machines" empty={antigravity.length === 0 ? "No machine has reported its Antigravity yet" : undefined}>
        {antigravity.map(({ id, name, status, older, signIn, settings }, at) => (
          <li key={id} className="relative flex min-h-[54px] items-center gap-3 px-3.5">
            {at > 0 && <Divider inset="left-3.5" />}
            <span className={`flex min-w-0 flex-1 flex-col gap-1 ${older ? "py-2" : ""}`}>
              <span title={name} className="truncate text-[15px] text-(--set-text)">
                {name}
              </span>
              {older && <span className="text-[12px] text-(--set-muted)">{older}</span>}
            </span>
            {!settings && <span className="shrink-0 text-[14px] text-(--set-muted)">{status}</span>}
            {signIn && (
              <button type="button" className={act} onClick={signIn}>
                <span>Sign in</span>
                <Chevron />
              </button>
            )}
            {settings && (
              <Link to="/settings/machines/$machine" params={{ machine: id }} aria-label={`${status}. Machine settings for ${name}`} className={act}>
                <span>{status}</span>
                <Chevron />
              </Link>
            )}
          </li>
        ))}
      </Group>
      <Group title="Claude and Codex" label="Claude and Codex accounts" empty={lines.length === 0 ? "No Claude or Codex accounts" : undefined}>
        {lines.map((line, at) => (
          <AccessRow key={`${line.provider} ${line.identity.identity}`} accounts={accounts} line={line} first={at === 0} />
        ))}
      </Group>
      {reason && <LockedReason reason={reason} className="pt-3" />}
      {refusal && <Refusal message={refusal.message} className="pt-3" />}
      <AddButton accounts={accounts} className="mt-3" />
    </div>
  );
}
