import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useState } from "react";
import { ChevronIcon } from "./accountIcons";
import type { FleetState, MachineView } from "./fleet";
import { AddAccount, useAntigravitySignIn, type AddAccountOpen } from "./AddAccount";
import { machineProviders, type MachineProvider } from "./machineFacts";
import { AccountsLink } from "./MachinesHead";
import { menu, menuItem } from "./SettingsAccounts";

export const rowAction = "flex h-[34px] items-center justify-between gap-2 rounded-lg border border-(--set-border) bg-(--set-card) px-3 text-[12.5px] font-medium whitespace-nowrap text-(--set-text) enabled:hover:bg-(--set-raised) disabled:cursor-not-allowed disabled:opacity-50";

function InstallIcon() {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" className="shrink-0 text-(--set-muted)">
      <path d="M7 1.5v7M4.2 5.9 7 8.7l2.8-2.8M1.8 8.8v2.4a1.2 1.2 0 0 0 1.2 1.2h8a1.2 1.2 0 0 0 1.2-1.2V8.8" />
    </svg>
  );
}

export function MachineProviders({ state, machine, machines, here }: { state: FleetState; machine: MachineView; machines: MachineView[]; here: string | undefined }) {
  const [adding, setAdding] = useState<AddAccountOpen>();
  const antigravity = useAntigravitySignIn({ here });
  const signIn = ({ provider }: MachineProvider, email?: string) => {
    if (provider === "antigravity") antigravity.signIn(machine);
    else setAdding({ provider, method: "sign_in", selected: machine.id, ...(email !== undefined && { email }) });
  };
  const offline = machine.status === "offline";
  return (
    <section aria-labelledby="machine-ai-accounts" className="px-5 pt-5 pb-1.5 @3xl:px-8">
      <header className="flex items-center justify-between gap-4 pb-3">
        <h4 id="machine-ai-accounts" className="text-[15px] leading-5 font-semibold text-(--set-text)">
          AI accounts
        </h4>
        <AccountsLink>Manage priority</AccountsLink>
      </header>
      <ul>
        {machineProviders(state, here, machine.id).map((row) => (
          <li key={row.provider} aria-label={row.label} className="flex min-h-[53px] flex-wrap items-center gap-x-4 gap-y-1.5 border-t border-(--set-border) py-2 @3xl:flex-nowrap">
            <span className="w-[21.4%] min-w-24 shrink-0 text-[13px] font-medium text-(--set-text) @3xl:-mr-4">{row.label}</span>
            <span className="min-w-0 truncate text-[13px] text-(--set-muted) @max-3xl:basis-[calc(100%-7.5rem)] @3xl:-mr-4 @3xl:w-[25.6%] @3xl:shrink-0" title={row.account}>
              {row.account}
            </span>
            <span className="flex min-w-0 flex-1 items-center gap-3 text-[13px] text-(--set-muted)">
              <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${row.dot}`} />
              {row.word}
            </span>
            <Act row={row} offline={offline} name={machine.name} onSignIn={signIn} />
          </li>
        ))}
      </ul>
      <AddAccount open={adding} onClose={() => setAdding(undefined)} machines={machines} here={here} fleet={state} />
      {antigravity.dialog}
    </section>
  );
}

function Act({ row, offline, name, onSignIn }: { row: MachineProvider; offline: boolean; name: string; onSignIn: (row: MachineProvider, email?: string) => void }) {
  const why = row.older ? `Needs a newer Foundry on ${name}` : offline ? `${name} is offline` : undefined;
  const shape = `${rowAction} w-[152px] shrink-0`;
  if (row.missing)
    return (
      <button type="button" className={shape} aria-label={`Install ${row.label}`} disabled={why !== undefined} title={why} onClick={() => onSignIn(row)}>
        Install
        <InstallIcon />
      </button>
    );
  const words = row.signedIn ? "Manage accounts" : "Sign in";
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger className={shape} aria-label={`${words}: ${row.label}`}>
        {words}
        <ChevronIcon className="text-(--set-muted)" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={menu} style={{ minWidth: "var(--radix-dropdown-menu-trigger-width)" }}>
          {row.again.map(({ identity, email }) => (
            <DropdownMenu.Item key={identity} className={menuItem} disabled={why !== undefined} onSelect={() => onSignIn(row, email)}>
              {`Sign in ${email} again`}
            </DropdownMenu.Item>
          ))}
          <DropdownMenu.Item className={`${menuItem} data-disabled:opacity-50`} disabled={why !== undefined} onSelect={() => onSignIn(row)}>
            {row.provider === "antigravity" ? (row.signedIn ? "Sign in again" : "Sign in here") : row.signedIn || row.again.length > 0 ? "Sign in to another account" : "Sign in here"}
          </DropdownMenu.Item>
          {why && <p className="px-2 py-1 text-[11px] text-(--set-dim)">{why}</p>}
          <DropdownMenu.Item asChild className={menuItem}>
            <Link to="/settings/$category" params={{ category: "accounts" }}>
              Open AI accounts
            </Link>
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
