import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useId, useRef, type ReactNode } from "react";
import { columnsOf, type AccountCell, type TableRow } from "./accountCells";
import { asksSignIn, CellItems, CellMark, inactive, MenuContent, RowItems, ownLogin, signInTo } from "./accountMenu";
import { outlined } from "./AddAccount";
import type { Accounts, Ordered } from "./accountParts";
import { EllipsisIcon, GripIcon, PersonIcon, ProviderPlusIcon, SmallNoteIcon } from "./accountTableIcons";
import { providerLabel } from "./accounts";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";
import { focusRing } from "./AccountDialog";
import { ReorderGrip } from "./ReorderGrip";

const COLUMN = 101;
const LEAD = 336;
const ROW = 60;

function Cell({ accounts, row, cell }: { accounts: Accounts; row: TableRow; cell: AccountCell }) {
  const button = useRef<HTMLButtonElement>(null);
  const still = inactive(cell, row.provider);
  const shared = {
    ref: button,
    type: "button" as const,
    "data-testid": "account-cell",
    "aria-label": cell.label,
    title: cell.title,
    className: `relative z-[1] flex rounded-full aria-disabled:cursor-default ${focusRing} ${cell.dim ? "opacity-50" : ""}`,
  };
  const mark = <CellMark state={cell.state} />;
  if (still)
    return (
      <button {...shared} aria-disabled="true">
        {mark}
      </button>
    );
  if (asksSignIn(cell.state))
    return (
      <button {...shared} onClick={() => (ownLogin(row) ? accounts.signInToAntigravity(cell.machine) : accounts.setAdding(signInTo(row, cell)))}>
        {mark}
      </button>
    );
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button {...shared}>{mark}</button>
      </DropdownMenu.Trigger>
      <MenuContent title={cell.title}>
        <CellItems accounts={accounts} row={row} cell={cell} from={button} />
      </MenuContent>
    </DropdownMenu.Root>
  );
}

function RowMenu({ accounts, row }: { accounts: Accounts; row: TableRow }) {
  const button = useRef<HTMLButtonElement>(null);
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button ref={button} type="button" aria-label={`Actions for ${row.name}`} data-landing={row.key} className={`flex rounded text-(--set-text) ${focusRing}`}>
          <EllipsisIcon />
        </button>
      </DropdownMenu.Trigger>
      <MenuContent>
        <RowItems accounts={accounts} row={row} from={button} />
      </MenuContent>
    </DropdownMenu.Root>
  );
}

const ready = (cell: AccountCell | undefined) => cell?.state === "first" || cell?.state === "not_in_use";

function Connectors({ rows }: { rows: TableRow[] }) {
  const lines = (rows[0]?.cells ?? []).flatMap((_, column) => {
    const from = rows.findIndex((row) => row.cells[column]?.state === "first");
    if (from === -1) return [];
    const on = rows.map((row, at) => ({ at, cell: row.cells[column] })).filter(({ at, cell }) => at >= from && ready(cell));
    return on.slice(1).map(({ at }, n) => ({ column, top: on[n]?.at ?? from, bottom: at }));
  });
  return (
    <div aria-hidden="true" className="pointer-events-none absolute inset-0">
      {lines.map(({ column, top, bottom }) => (
        <span
          key={`${column} ${bottom}`}
          className="absolute w-[1.5px] bg-[repeating-linear-gradient(to_bottom,var(--set-rail)_0_3px,transparent_3px_5px)]"
          style={{ left: LEAD - 150 + 50 + COLUMN * column, top: top * ROW + 45, height: (bottom - top) * ROW - 27 }}
        />
      ))}
    </div>
  );
}

function Row({ accounts, row, position, ordered }: { accounts: Accounts; row: TableRow; position: number; ordered?: Ordered }) {
  const { identity } = row;
  return (
    <li className="relative flex h-[60px]" {...(identity && ordered?.dropTarget(identity.identity))}>
      {position > 1 && <span aria-hidden="true" className="absolute top-0 right-[19px] left-0 z-[11] h-px bg-(--set-border)" />}
      <div className="sticky left-[150px] z-10 h-full w-[186px] shrink-0 bg-(--set-card)">
        {identity && ordered ? (
          <>
            <ReorderGrip id={identity.identity} name={identity.email} label="Drag to reorder" reorder={ordered.reorder} pending={accounts.held} className={`absolute top-[22px] left-2.5 flex cursor-grab rounded text-(--set-muted) active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-50 ${focusRing}`}>
              <GripIcon />
            </ReorderGrip>
            <span data-testid="account-position" className="absolute top-[22px] left-[34px] font-flow-mono text-[12px] font-medium text-(--set-muted)">
              {position}
            </span>
          </>
        ) : (
          <PersonIcon className="absolute top-[22px] left-[30px] text-(--set-muted)" />
        )}
        <div className="absolute inset-y-0 right-2 left-[58px] flex flex-col justify-center gap-px pb-[3px]">
          <span data-testid="account-email" title={row.name} className="truncate text-[14px] font-semibold text-(--set-text)">
            {row.name}
          </span>
          {row.second && (
            <span data-testid="account-plan" className="truncate text-[11px] text-(--set-muted)">
              {row.second}
            </span>
          )}
        </div>
      </div>
      {row.cells.map((cell) => (
        <div key={cell.machine.id} className="flex w-[101px] shrink-0 pt-[17px] pl-[37px]">
          <Cell accounts={accounts} row={row} cell={cell} />
        </div>
      ))}
      {(identity || ANTIGRAVITY_ACCOUNTS_OPEN) && (
        <div className="flex min-w-[57px] flex-1 items-start justify-end pt-[21px] pr-6">
          <RowMenu accounts={accounts} row={row} />
        </div>
      )}
    </li>
  );
}

function Section({ accounts, label, count, rows, ordered, onAdd, sessionDefault, empty }: { accounts: Accounts; label: string; count: string; rows: TableRow[]; ordered?: Ordered; onAdd?: () => void; sessionDefault?: string; empty?: ReactNode }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className={`relative flex ${sessionDefault ? "min-h-[150px]" : "min-h-[120px]"}`}>
      <span aria-hidden="true" className="absolute inset-x-0 top-0 z-[21] h-px bg-(--set-border)" />
      <div className="sticky left-0 z-20 w-[150px] shrink-0 bg-(--set-card)">
        <h3 id={heading} className="absolute top-[19px] left-[18px] text-[15px] font-semibold text-(--set-text)">
          {label}
        </h3>
        <p className="absolute top-[43px] left-[18px] text-[12px] font-medium text-(--set-muted)">{count}</p>
        {onAdd && (
          <button type="button" aria-label={`Add account for ${label}`} onClick={onAdd} className={`absolute top-[69px] left-4 flex items-center gap-[5px] rounded text-[12px] font-semibold whitespace-nowrap text-(--set-accent-text) ${focusRing}`}>
            <ProviderPlusIcon className="relative top-px" />
            <span>Add account</span>
          </button>
        )}
        {sessionDefault && (
          <p title={sessionDefault} className="absolute top-[113px] left-[18px] flex items-end gap-[7px] text-[12px] font-semibold whitespace-nowrap text-(--set-accent-text)">
            <span className="min-w-24">Session default</span>
            <SmallNoteIcon className="text-(--set-muted)" />
          </p>
        )}
      </div>
      {rows.length > 0 ? (
        <ul aria-label={`${label} accounts`} className="relative min-w-0 flex-1">
          {ordered && <Connectors rows={rows} />}
          {rows.map((row, at) => (
            <Row key={row.key} accounts={accounts} row={row} position={at + 1} ordered={ordered} />
          ))}
        </ul>
      ) : (
        <p className="sticky left-[150px] pt-5 pl-[58px] text-[12px] text-(--set-dim)">{empty}</p>
      )}
    </section>
  );
}

export function AccountTable({ accounts, claude, codex, antigravity, sessionDefault }: { accounts: Accounts; claude: TableRow[]; codex: TableRow[]; antigravity: TableRow[]; sessionDefault: string }) {
  const columns = columnsOf(accounts.machines);
  const many = (n: number) => `${n} account${n === 1 ? "" : "s"}`;
  return (
    <div data-testid="account-table" className="relative w-full overflow-hidden rounded-[11px] bg-(--set-card) pb-0.5">
      <span aria-hidden="true" className={`pointer-events-none absolute inset-0 z-30 rounded-[11px] ${outlined}`} />
      <div className="scroll-pr-[57px] scroll-pl-[336px] overflow-x-auto">
        <div style={{ minWidth: LEAD + COLUMN * columns.length + 57 }}>
          <div className="flex h-[50px] bg-(--set-raised) text-[12px] font-semibold text-(--set-muted)">
            <span className="sticky left-0 z-20 w-[150px] shrink-0 bg-(--set-raised) pt-[17px] pl-[18px]">Provider</span>
            <span className="sticky left-[150px] z-10 w-[186px] shrink-0 bg-(--set-raised) pt-[17px] pl-3.5">Account</span>
            {columns.map((machine) => (
              <span
                key={machine.id}
                data-testid="machine-column"
                title={machine.status === "offline" ? `${machine.name} is offline` : machine.name}
                className={`w-[101px] shrink-0 truncate px-1 pt-[17px] text-center font-flow-mono text-[11px] ${machine.status === "offline" ? "opacity-50" : ""}`}>
                {machine.name}
              </span>
            ))}
          </div>
          {([["claude", claude], ["codex", codex]] as const).map(([provider, rows]) => (
            <Section
              key={provider}
              accounts={accounts}
              label={providerLabel(provider)}
              count={many(rows.length)}
              rows={rows}
              ordered={accounts.provider(provider)}
              onAdd={() => accounts.setAdding({ provider })}
              sessionDefault={accounts.defaults.provider === provider ? sessionDefault : undefined}
              empty={`No ${providerLabel(provider)} accounts`}
            />
          ))}
          <Section accounts={accounts} label={providerLabel("antigravity")} count={many(antigravity.length)} rows={antigravity} onAdd={ANTIGRAVITY_ACCOUNTS_OPEN ? () => accounts.setAdding({ provider: "antigravity" }) : undefined} />
        </div>
      </div>
    </div>
  );
}

export function DisabledLine({ count }: { count: number }) {
  if (count === 0) return null;
  return (
    <Link to="/settings/accounts/access" data-disabled-accounts="" className={`self-start rounded text-[12px] font-semibold text-(--set-accent-text) ${focusRing}`}>
      {`${count} disabled`}
    </Link>
  );
}
