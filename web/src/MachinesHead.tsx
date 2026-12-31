import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { AddMachine } from "./AddMachine";
import type { MachineView } from "./fleet";
import { Page } from "./SettingsRow";

export const upLink = "flex shrink-0 items-center gap-2.5 text-[13px] font-medium text-(--set-accent-text) hover:underline";

export function UpIcon() {
  return (
    <svg aria-hidden="true" width="11" height="11" viewBox="0 0 11 11" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" className="shrink-0">
      <path d="M1.5 9.5l8-8M3.5 1.5h6v6" />
    </svg>
  );
}

export function AccountsLink({ children }: { children: ReactNode }) {
  return (
    <Link to="/settings/$category" params={{ category: "accounts" }} className={upLink}>
      {children}
      <UpIcon />
    </Link>
  );
}

export function MachinesPage({ machines, children }: { machines: MachineView[]; children: ReactNode }) {
  return (
    <Page title="Machines" intro="Set placement limits for the fleet. Select a machine to override limits or manage its sign-ins." action={<AddMachine machines={machines} />}>
      {children}
    </Page>
  );
}
