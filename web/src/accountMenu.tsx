import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { type ComponentProps, type ReactNode, type RefObject } from "react";
import { XIcon } from "./accountIcons";
import { problemOf, stateWords, type AccountCell, type Problem, type TableRow } from "./accountCells";
import type { CellState } from "./accountMatrix";
import { another, keyOf, menu, menuItem, type Accounts } from "./accountParts";
import { CheckIcon, CircleIcon, ClockIcon, MinusIcon, PlusIcon } from "./accountTableIcons";
import type { AddAccountOpen, AddProvider } from "./AddAccount";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";

const looks: Record<CellState, { icon?: (props: { className?: string }) => ReactNode; className: string }> = {
  first: { icon: CheckIcon, className: "bg-(--set-ok)/11 text-(--set-ok-text)" },
  not_in_use: { icon: CircleIcon, className: "bg-(--set-card) text-(--set-muted)" },
  sign_in: { icon: PlusIcon, className: "bg-(--set-raised) text-(--set-muted)" },
  signed_out: { icon: PlusIcon, className: "bg-(--set-warn)/15 text-(--set-warn)" },
  at_limit: { icon: ClockIcon, className: "bg-(--set-warn)/15 text-(--set-warn)" },
  failed: { icon: XIcon, className: "bg-(--set-err)/12 text-(--set-err)" },
  unknown: { className: "bg-(--set-card) opacity-50 outline-1 outline-offset-[-1px] outline-(--set-dim) outline-solid" },
  not_installed: { icon: MinusIcon, className: "bg-(--set-card) text-(--set-muted)" },
};

export function CellMark({ state }: { state: CellState }) {
  const { icon: Icon, className } = looks[state];
  return <span className={`flex size-[26px] shrink-0 items-center justify-center rounded-[13px] ${className}`}>{Icon && <Icon />}</span>;
}

export const inactive = ({ state, offline, dim }: AccountCell, provider: TableRow["provider"]) => offline || state === "unknown" || state === "not_installed" || (provider === "antigravity" && state === "sign_in" && dim);

export const asksSignIn = (state: CellState) => state === "sign_in" || state === "signed_out";

export const ownLogin = ({ provider, record }: TableRow) => provider === "antigravity" && record === undefined;

export function signInTo({ provider, identity, record }: TableRow, { machine, state }: AccountCell): AddAccountOpen {
  if (record) return { provider: "antigravity", selected: record.owner, email: record.email };
  const open = { provider: provider as AddProvider, selected: machine.id, email: identity?.email, ...(state === "sign_in" && { held: identity?.signins.map((s) => s.machine) }) };
  return { ...open, ...keyOf(identity) };
}

export function Retry({ terminal, ...rest }: { terminal: string } & Omit<ComponentProps<"a">, "href">) {
  return <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} {...rest} />;
}

export function RowItems({ accounts, row, from, asked }: { accounts: Accounts; row: TableRow; from: RefObject<HTMLElement | null>; asked?: boolean }) {
  const { identity, record } = row;
  if (row.provider === "antigravity") {
    if (!ANTIGRAVITY_ACCOUNTS_OPEN) return null;
    return (
      <>
        {record && !asked && (
          <DropdownMenu.Item className={menuItem} onSelect={() => accounts.setAdding({ provider: "antigravity", selected: record.owner, email: record.email })}>
            {record.status === "signed_out" ? "Sign in" : "Sign in again"}
          </DropdownMenu.Item>
        )}
        <DropdownMenu.Item asChild className={menuItem}>
          <Link to="/settings/accounts/access">Account access</Link>
        </DropdownMenu.Item>
      </>
    );
  }
  if (!identity) return null;
  const provider = row.provider as AddProvider;
  const ordered = accounts.provider(provider);
  const more = another(identity, provider, accounts.fleet);
  const locked = { disabled: accounts.held, title: accounts.reason, className: `${menuItem} data-disabled:opacity-50` };
  return (
    <>
      {more && (
        <DropdownMenu.Item className={menuItem} onSelect={() => accounts.setAdding(more.open)}>
          {more.words}
        </DropdownMenu.Item>
      )}
      <DropdownMenu.Item {...locked} onSelect={() => ordered.act(identity, "disable")}>
        Disable
      </DropdownMenu.Item>
      <DropdownMenu.Item {...locked} className={`${locked.className} text-(--set-err)`} onSelect={() => ordered.askRemove(identity, from.current)}>
        Remove
      </DropdownMenu.Item>
    </>
  );
}

export function MenuContent({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <DropdownMenu.Portal>
      <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={`${menu} max-h-(--radix-dropdown-menu-content-available-height) max-w-[calc(100vw-24px)] overflow-y-auto`}>
        {title && <DropdownMenu.Label className="max-w-72 px-2 py-1.5 text-[11px] break-words text-(--set-muted)">{title}</DropdownMenu.Label>}
        {children}
      </DropdownMenu.Content>
    </DropdownMenu.Portal>
  );
}

export function CellItems({ accounts, row, cell, from }: { accounts: Accounts; row: TableRow; cell: AccountCell; from: RefObject<HTMLElement | null> }) {
  if (ownLogin(row)) {
    return (
      <DropdownMenu.Item asChild className={menuItem}>
        <Link to="/settings/machines/$machine" params={{ machine: cell.machine.id }}>
          Machine settings
        </Link>
      </DropdownMenu.Item>
    );
  }
  const action = problemOf(accounts.state.records, row, cell)?.action;
  return (
    <>
      {action?.kind === "retry" && (
        <DropdownMenu.Item asChild>
          <Retry terminal={action.terminal} className={menuItem}>
            Try again
          </Retry>
        </DropdownMenu.Item>
      )}
      {action?.kind === "sign_in" && (
        <DropdownMenu.Item className={menuItem} onSelect={() => accounts.setAdding(signInTo(row, { ...cell, state: "signed_out" }))}>
          Sign in again
        </DropdownMenu.Item>
      )}
      <RowItems accounts={accounts} row={row} from={from} />
    </>
  );
}

export function ProblemLines({ accounts, rows }: { accounts: Accounts; rows: TableRow[] }) {
  const problems = rows.flatMap((row) => row.cells.flatMap((cell) => (problemOf(accounts.state.records, row, cell) ? [{ row, cell, problem: problemOf(accounts.state.records, row, cell) as Problem }] : [])));
  if (problems.length === 0) return null;
  const link = "shrink-0 text-[12px] font-semibold whitespace-nowrap";
  return (
    <div className="flex w-full flex-col gap-1.5">
      {problems.map(({ row, cell, problem: { text, tone, action } }) => (
        <div key={`${row.key} ${cell.machine.id}`} data-testid="status-line" className={`flex flex-wrap items-baseline gap-x-2 text-[12px] ${tone === "warn" ? "text-(--set-warn)" : "text-(--set-err)"}`}>
          <span className="min-w-0 font-semibold break-words text-(--set-text)">{row.name}</span>
          <span>{text}</span>
          {action?.kind === "sign_in" && (
            <button type="button" className={link} onClick={() => accounts.setAdding(signInTo(row, { ...cell, state: "signed_out" }))}>
              Sign in again
            </button>
          )}
          {action?.kind === "retry" && (
            <Retry terminal={action.terminal} className={link}>
              Try again
            </Retry>
          )}
        </div>
      ))}
    </div>
  );
}

const keyed: CellState[] = ["first", "not_in_use", "sign_in", "not_installed"];
const keyedWhilePresent: CellState[] = ["signed_out", "at_limit", "failed"];
const keyWidth: Partial<Record<CellState, string>> = { first: "w-[143px]", not_in_use: "w-[121px]", sign_in: "w-[110px]", not_installed: "w-[160px]" };

export function Legend({ rows, machines }: { rows: TableRow[]; machines: number }) {
  const present = new Set(rows.flatMap((row) => row.cells.map((cell) => cell.state)));
  const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  return (
    <div data-testid="account-legend" className="flex min-h-[34px] w-full items-start pt-[3px] justify-between gap-3">
      <ul className="flex flex-wrap items-center pl-px">
        {[...keyed, ...keyedWhilePresent.filter((state) => present.has(state))].map((state) => (
          <li key={state} className={`flex items-start gap-[7px] ${keyWidth[state] ?? "w-[120px]"}`}>
            <CellMark state={state} />
            <span className="pt-[5px] text-[12px] font-medium whitespace-nowrap text-(--set-muted)">{stateWords[state]}</span>
          </li>
        ))}
      </ul>
      <p className="w-[197px] pt-[5px] text-[12px] font-medium whitespace-nowrap text-(--set-muted)">{`${count(rows.length, "account")} across ${count(machines, "machine")}`}</p>
    </div>
  );
}
