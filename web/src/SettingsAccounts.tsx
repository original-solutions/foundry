import { Link } from "@tanstack/react-router";
import { useRef, type ReactNode } from "react";
import { accountRows, antigravityRow, columnsOf } from "./accountCells";
import { DefaultsBand, providerHelp } from "./AccountDefaults";
import { focusRing, outlined, usePhone } from "./AccountDialog";
import { Legend, ProblemLines } from "./accountMenu";
import { mainStyle, Refusal, useAccounts, type Accounts } from "./accountParts";
import { PhoneAccounts } from "./AccountPhone";
import { AccountTable, DisabledLine } from "./AccountTable";
import { ArrowUpRightIcon, BigArrowUpRightIcon, NoteIcon } from "./accountTableIcons";
import { PlusIcon } from "./accountIcons";
import { useLanding } from "./landing";
import { LockedReason } from "./SettingsFactory";
import { pageAction, type PageProps } from "./SettingsRow";
import { spotOn } from "./settingSpots";

export { menu, menuItem } from "./accountParts";

export const eachMachine = "Each machine uses the first account in the list that was added there.";

function Note({ children }: { children: ReactNode }) {
  return (
    <p className="flex items-start gap-2.5 text-[12px] font-medium text-(--set-muted)">
      <NoteIcon className="mt-px shrink-0" />
      <span>{children}</span>
    </p>
  );
}

function Desktop({ accounts }: { accounts: Accounts }) {
  const { refusal, reason, holdAdd, setAdding, machines } = accounts;
  const claude = accountRows(accounts, "claude");
  const codex = accountRows(accounts, "codex");
  const antigravity = antigravityRow(accounts);
  const rows = [...claude.enabled, ...codex.enabled, antigravity];
  const refused = refusal && refusal.where !== "defaults" ? refusal.message : undefined;
  return (
    <div className="-mt-px flex min-w-0 flex-1 flex-col">
      <div className="flex min-h-[82px] w-full items-start gap-4">
        <div className="flex min-w-0 flex-1 flex-col items-start gap-1.5">
          <h2 className="text-[22px] font-semibold whitespace-nowrap text-(--set-text)">AI accounts</h2>
          <p className="w-full text-[13px] leading-[18px] text-(--set-muted)">Choose how sessions start and manage which accounts each machine can use.</p>
        </div>
        <Link to="/settings/accounts/access" className={`mt-[5px] flex h-[34px] w-[205px] shrink-0 items-center justify-center rounded-md bg-(--set-card) text-[13px] font-semibold text-(--set-text) ${outlined}`}>
          Provider access →
        </Link>
        <span aria-hidden="true" className="min-w-0 flex-[0_1_183px]" />
        <button ref={holdAdd} type="button" onClick={() => setAdding({})} className={`${pageAction} mt-5 shrink-0`}>
          <PlusIcon />
          <span>Add account</span>
        </button>
      </div>
      <DefaultsBand accounts={accounts} />
      {reason && <LockedReason reason={reason} className="pt-2" />}
      {refusal?.where === "defaults" && <Refusal message={refusal.message} className="pt-2.5" />}
      <div className="mt-[13px] flex min-h-[18px] w-full flex-wrap items-start gap-x-1 gap-y-1 text-[12px]">
        <p className="flex items-start gap-2 font-medium text-(--set-muted)">
          <NoteIcon className="mt-px ml-px shrink-0" />
          <span>Factory runs use their own model and effort.</span>
        </p>
        <Link to="/settings/$category" params={{ category: "factory" }} className={`flex items-start rounded font-semibold text-(--set-accent-text) ${focusRing}`}>
          <span>Factory settings</span>
          <ArrowUpRightIcon className="mt-px -ml-[3px]" />
        </Link>
        <Link to="/settings/$category" params={{ category: "machines" }} className={`mt-px mr-[3px] ml-auto flex items-center gap-[5px] rounded text-[13px] font-semibold text-(--set-accent-text) ${focusRing}`}>
          <span>Machine settings</span>
          <BigArrowUpRightIcon className="text-(--set-muted)" />
        </Link>
      </div>
      <h3 className="mt-[26px] text-[18px] leading-[22px] font-semibold text-(--set-text)">Account priority</h3>
      <p className="mt-2 text-[13px] leading-4 font-medium text-(--set-muted)">{`Drag Claude and Codex accounts to set priority. ${eachMachine}`}</p>
      <div className="mt-2.5 mb-[9px]">
        <Legend rows={rows} machines={columnsOf(machines).length} />
      </div>
      {refused && <Refusal message={refused} className="pb-2.5" />}
      <AccountTable accounts={accounts} claude={claude.enabled} codex={codex.enabled} antigravity={antigravity} sessionDefault={providerHelp} />
      <div className="mt-[19px] flex flex-col gap-2.5">
        <ProblemLines accounts={accounts} rows={rows} />
        <DisabledLine count={claude.disabled.length + codex.disabled.length} />
        {reason && <LockedReason reason={reason} className="" />}
        <Note>Claude accounts have separate homes. CLAUDE.md, MCP servers and commands in ~/.claude don’t carry over.</Note>
        <Note>Antigravity uses one Google login at a time per machine. To switch, run /logout in a session and sign in again.</Note>
      </div>
    </div>
  );
}

export function SettingsAccounts(props: PageProps) {
  const root = useRef<HTMLDivElement>(null);
  const accounts = useAccounts(props, root);
  const { dialogs } = accounts;
  const phone = usePhone();
  useLanding(root, "accounts", spotOn("accounts"));
  return (
    <div ref={root} data-testid="settings-main" className="flex min-h-full flex-row items-start px-10 py-7 font-flow leading-[normal] max-md:px-4 max-md:py-5" style={mainStyle}>
      {phone ? <PhoneAccounts accounts={accounts} /> : <Desktop accounts={accounts} />}
      {dialogs}
    </div>
  );
}
