import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { AddMachine } from "./AddMachine";
import type { MachineView } from "./fleet";
import { ArrowUpRightIcon, ArrowUpRightSmallIcon } from "./machineIcons";
import { Page } from "./SettingsRow";

const upLink = "flex shrink-0 items-center text-[13px] leading-4 font-semibold text-(--set-accent-text) hover:underline";
const smallUpLink = "flex shrink-0 items-center gap-[13px] pr-0.5 text-[12px] leading-[14px] font-semibold text-(--set-accent-text) hover:underline";

export function AccountsLink({ small, children }: { small?: boolean; children: ReactNode }) {
  return (
    <Link to="/settings/$category" params={{ category: "accounts" }} className={small ? smallUpLink : `${upLink} gap-[5px]`}>
      {children}
      {small ? <ArrowUpRightSmallIcon className="-mt-0.5" /> : <ArrowUpRightIcon />}
    </Link>
  );
}

export function FleetLink({ children }: { children: ReactNode }) {
  return (
    <Link to="/machines" className={`${upLink} gap-3.5 pr-1.5`}>
      {children}
      <ArrowUpRightIcon />
    </Link>
  );
}

export const headed = "[&>header]:pb-[7.5px] [&>header_p]:leading-[15px]";

export const machineEdge = "bg-(--set-card) outline-1 -outline-offset-[0.5px] outline-(--set-border)";
export const machineCard = `rounded-[10px] ${machineEdge}`;

const buttonShape = "inline-flex h-[30px] shrink-0 items-center justify-between rounded-md px-[11px] text-[12px] leading-[14px] font-semibold whitespace-nowrap outline-1 -outline-offset-[0.5px] focus-visible:outline-2 focus-visible:outline-(--set-accent) disabled:cursor-not-allowed disabled:opacity-50 max-sm:h-11";
export const machineButton = `${buttonShape} bg-(--set-card) text-(--set-text) outline-(--set-border) enabled:hover:bg-(--set-raised)`;
export const machineDanger = `${buttonShape} gap-1.5 leading-[15px]! text-(--set-err) outline-(--set-err-line) enabled:hover:bg-(--set-raised)`;

export function MachinesPage({ machines, children }: { machines: MachineView[]; children: ReactNode }) {
  return (
    <div className="md:-mt-px">
      <Page title="Machines" intro="Set placement limits for the fleet. Select a machine to override limits or manage its sign-ins." action={<AddMachine machines={machines} />}>
        {children}
      </Page>
    </div>
  );
}
