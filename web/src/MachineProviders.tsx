import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import { useState } from "react";
import { usePhone } from "./AccountDialog";
import { ChevronIcon } from "./accountIcons";
import type { FleetState, MachineView } from "./fleet";
import { AddAccount, useAntigravitySignIn, type AddAccountOpen } from "./AddAccount";
import { machineProviders, type MachineProvider } from "./machineFacts";
import { DownloadIcon } from "./machineIcons";
import { phoneCard, PhoneHeading, phoneLabel, phoneLink, phoneRow, phoneSub, phoneValue } from "./MachinePhone";
import { AccountsLink, machineButton } from "./MachinesHead";
import { menu, menuItem } from "./SettingsAccounts";
import { ChevronRightIcon } from "./workflowIcons";

export function MachineProviders({ state, machine, machines, here }: { state: FleetState; machine: MachineView; machines: MachineView[]; here: string | undefined }) {
  const [adding, setAdding] = useState<AddAccountOpen>();
  const antigravity = useAntigravitySignIn({ here });
  const signIn = ({ provider }: MachineProvider, email?: string) => {
    if (provider === "antigravity") antigravity.signIn(machine);
    else setAdding({ provider, method: "sign_in", selected: machine.id, ...(email !== undefined && { email }) });
  };
  const offline = machine.status === "offline";
  const phone = usePhone();
  const dialogs = (
    <>
      <AddAccount open={adding} onClose={() => setAdding(undefined)} machines={machines} here={here} fleet={state} />
      {antigravity.dialog}
    </>
  );
  if (phone)
    return (
      <section aria-labelledby="machine-ai-accounts" className="-mt-0.5">
        <PhoneHeading
          id="machine-ai-accounts"
          action={
            <Link to="/settings/$category" params={{ category: "accounts" }} className={phoneLink}>
              {"Priority  →"}
            </Link>
          }
        >
          AI accounts
        </PhoneHeading>
        <ul className={phoneCard}>
          {machineProviders(state, here, machine.id).map((row) => (
            <PhoneProvider key={row.provider} row={row} offline={offline} name={machine.name} onSignIn={signIn} />
          ))}
        </ul>
        {dialogs}
      </section>
    );
  return (
    <section aria-labelledby="machine-ai-accounts" className="border-t border-(--set-border) px-4 pt-4 pb-px @3xl:pr-[25px] @3xl:pl-[22px]">
      <header className="flex items-center justify-between gap-4 pb-3">
        <h4 id="machine-ai-accounts" className="text-[15px] leading-[18px] font-semibold text-(--set-text)">
          AI accounts
        </h4>
        <AccountsLink small>Manage priority</AccountsLink>
      </header>
      <ul>
        {machineProviders(state, here, machine.id).map((row) => (
          <li key={row.provider} aria-label={row.label} className="flex min-h-[51px] flex-wrap items-center gap-x-4 gap-y-1.5 border-t border-(--set-border) py-2 text-[13px] leading-4 @3xl:flex-nowrap @3xl:gap-x-0 @3xl:pt-0 @3xl:pb-0.5">
            <span className="w-[round(21.37%,1px)] min-w-24 shrink-0 font-semibold text-(--set-text)">{row.label}</span>
            <span className="min-w-0 truncate font-medium text-(--set-muted) @max-3xl:basis-[calc(100%-7.5rem)] @3xl:w-[round(25.62%,1px)] @3xl:shrink-0 @3xl:pr-4" title={row.account}>
              {row.account}
            </span>
            <span className="flex min-w-0 flex-1 items-center gap-[11px] font-medium text-(--set-muted)">
              <span aria-hidden className={`size-[7px] shrink-0 rounded-full ${row.dot}`} />
              {row.word}
            </span>
            <Act row={row} offline={offline} name={machine.name} onSignIn={signIn} />
          </li>
        ))}
      </ul>
      {dialogs}
    </section>
  );
}

interface ActProps {
  row: MachineProvider;
  offline: boolean;
  name: string;
  onSignIn: (row: MachineProvider, email?: string) => void;
}

const whyNot = ({ row, offline, name }: Omit<ActProps, "onSignIn">) => (row.older ? `Needs a newer Foundry on ${name}` : offline ? `${name} is offline` : undefined);

function PhoneProvider(props: ActProps) {
  const { row } = props;
  const plan = row.provider === "claude" && !row.missing && row.account !== "" && !row.account.includes("@");
  const says = row.signedIn || row.missing ? row.word : "Sign in";
  const sub = [...(plan || row.missing ? [] : [row.account]), ...(row.signedIn || row.missing ? [] : [row.word]), ...(row.missing ? [whyNot(props)] : [])].filter(Boolean).join(" · ");
  return (
    <li aria-label={row.label} className={`${phoneRow} ${sub ? "min-h-[69px]" : "min-h-[54px]"} ${row.missing ? "" : "pr-3!"} py-2.5`}>
      <span className="min-w-0 flex-1">
        <span className={`block ${phoneLabel}`}>{plan ? `${row.label} · ${row.account}` : row.label}</span>
        {sub && <span className={`mt-[7px] block break-words ${phoneSub}`}>{sub}</span>}
      </span>
      <span className={`${phoneValue} ${sub ? "mt-1 self-start" : ""} ${row.word === "At limit" ? "text-(--set-warn)!" : row.signedIn ? "text-(--set-ok-text)!" : row.missing ? "" : "text-(--set-accent-text)!"}`}>{says}</span>
      {!row.missing && <ChevronRightIcon className="-ml-1.5 shrink-0 text-(--set-dim)" />}
      <Act {...props} look="absolute inset-0 z-[2] text-[0px] focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-(--set-accent)" />
    </li>
  );
}

function Act({ row, offline, name, onSignIn, look }: ActProps & { look?: string }) {
  const why = whyNot({ row, offline, name });
  const shape = `${machineButton} w-[142px]`;
  if (row.missing)
    return (
      <button type="button" className={look ?? `${shape} pr-2.5!`} aria-label={`Install ${row.label}`} disabled={why !== undefined} title={why} onClick={() => onSignIn(row)}>
        {look === undefined && (
          <>
            Install
            <DownloadIcon className="text-(--set-muted)" />
          </>
        )}
      </button>
    );
  const words = row.signedIn ? "Manage accounts" : "Sign in";
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger className={look ?? (row.signedIn ? shape : `${shape} pr-2.5!`)} aria-label={`${words}: ${row.label}`}>
        {look === undefined && (
          <>
            {words}
            <ChevronIcon className="text-(--set-muted)" />
          </>
        )}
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
