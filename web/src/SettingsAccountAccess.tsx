import { Link } from "@tanstack/react-router";
import { useId, useRef, type ComponentProps, type ReactNode } from "react";
import { AccessSwitch, accessLines, antigravityLines, useAntigravityAccountLines, useGrokLines, type AccessLine, type SignInLine } from "./accessRows";
import { focusRing, insetRing, outlined, usePhone } from "./AccountDialog";
import { mainLook, Refusal, useAccounts, type Accounts } from "./accountParts";
import { PhoneAccess } from "./AccountPhone";
import { providerLabel } from "./accounts";
import { ReorderGrip } from "./ReorderGrip";
import { LockedReason } from "./SettingsFactory";
import type { PageProps } from "./SettingsRow";

const look = `flex h-[34px] shrink-0 items-center justify-center rounded-md bg-(--set-card) text-[13px] font-semibold whitespace-nowrap text-(--set-text) aria-disabled:opacity-50 ${outlined} ${focusRing}`;

function RowAction({ wide, className = "", ...rest }: { wide?: boolean } & ComponentProps<"button">) {
  return <button type="button" {...rest} className={`${look} ${wide ? "w-[180px]" : "px-4"} ${className}`} />;
}

function Card({ title, help, empty, label, children }: { title: string; help: string; empty?: string; label: string; children: ReactNode }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className={`flex min-w-0 flex-col rounded-[10px] bg-(--set-card) px-6 pb-5 ${outlined}`}>
      <div className="flex min-h-[84px] flex-col gap-1.5 border-b border-(--set-border) pt-[21px] pb-3">
        <h3 id={heading} className="text-[17px] font-semibold text-(--set-text)">
          {title}
        </h3>
        <p className="text-[13px] font-medium text-(--set-muted)">{help}</p>
      </div>
      {empty ? (
        <p className="pt-5 text-[13px] text-(--set-muted)">{empty}</p>
      ) : (
        <ul aria-label={label} className="flex flex-col">
          {children}
        </ul>
      )}
    </section>
  );
}

const row = "flex min-h-[69px] items-start gap-2.5 border-b border-(--set-border) pb-2.5";
const name = "truncate text-[15px] font-semibold text-(--set-text)";
const detail = "text-[13px] text-(--set-muted)";

function Words({ children }: { children: ReactNode }) {
  return <div className="flex min-w-0 flex-1 flex-col gap-1.5 pt-3">{children}</div>;
}

const Older = ({ children }: { children: ReactNode }) => <p className="w-[220px] pt-3.5 text-[12px] leading-[17px] text-(--set-muted)">{children}</p>;

function SignInRow({ line }: { line: SignInLine }) {
  const { account, machine, status, older, refused, signInWords } = line;
  return (
    <li className={row}>
      <Words>
        <span title={account.email} className={name}>
          {account.email}
        </span>
        <span className={detail}>{`${machine} · ${status}`}</span>
        {refused && <Refusal message={refused} className="" />}
      </Words>
      {older ? (
        <Older>{older}</Older>
      ) : (
        <div className="flex gap-2.5 pt-4">
          <RowAction onClick={(e) => line.askRemove(e.currentTarget)}>
            Remove
          </RowAction>
          <RowAction wide onClick={line.signIn}>
            {signInWords}
          </RowAction>
        </div>
      )}
    </li>
  );
}

function AccountRow({ accounts, line }: { accounts: Accounts; line: AccessLine }) {
  const { identity, provider, position, on, ordered, elsewhere } = line;
  return (
    <li className={row} {...(on ? ordered.dropTarget(identity.identity) : {})}>
      <Words>
        <div className="truncate text-[15px] font-semibold text-(--set-text)">
          {on ? (
            <span className="relative has-[[aria-disabled=true]]:opacity-50">
              <span aria-hidden="true">⠿</span>
              <ReorderGrip id={identity.identity} name={identity.email} label="Drag to reorder" reorder={ordered.reorder} pending={accounts.held} className={`absolute inset-0 cursor-grab rounded active:cursor-grabbing aria-disabled:cursor-default ${insetRing}`} />
            </span>
          ) : (
            <span className="invisible">⠿</span>
          )}
          {` ${position} `}
          <span data-testid="access-account" title={identity.email}>{`${providerLabel(provider)} / ${identity.email}`}</span>
        </div>
        <span data-testid="access-detail" className={detail}>
          {line.detail.join(" · ")}
        </span>
      </Words>
      <div className="flex items-center gap-2.5 pt-4">
        <RowAction aria-disabled={accounts.held || undefined} title={accounts.reason} onClick={(e) => !accounts.held && ordered.askRemove(identity, e.currentTarget)}>
          Remove
        </RowAction>
        {elsewhere && (
          <RowAction wide onClick={elsewhere}>
            Sign in elsewhere
          </RowAction>
        )}
        <div className="pl-2.5">
          <AccessSwitch accounts={accounts} line={line} />
        </div>
      </div>
    </li>
  );
}

function Desktop({ accounts }: { accounts: Accounts }) {
  const grok = useGrokLines(accounts);
  const antigravity = antigravityLines(accounts);
  const added = useAntigravityAccountLines(accounts);
  const lines = accessLines(accounts);
  const { refusal, reason, holdAdd, setAdding } = accounts;
  return (
    <div className="flex min-w-0 flex-1 flex-col">
      <div className="flex min-h-[100px] items-start gap-4 pb-5">
        <div className="flex min-w-0 flex-1 flex-col gap-2.5">
          <h2 className="text-[24px] text-(--set-text)">Account access</h2>
          <p className="text-[14px] font-medium text-(--set-muted)">AI accounts / Sign-in methods and machine-specific provider access.</p>
        </div>
        <Link
          to="/settings/$category"
          params={{ category: "accounts" }}
          className={`${look} mt-2.5 mr-0.5 w-[208px]`}>
          Account priority →
        </Link>
      </div>
      <div className="flex flex-wrap items-stretch gap-[21px]">
        <div className="grid min-w-[min(100%,420px)] flex-[529_1_0]">
          <Card title={providerLabel("grok")} help="Grok uses a signed-in account on each machine." label="Grok accounts" empty={grok.length === 0 ? "No Grok accounts" : undefined}>
            {grok.map((line) => (
              <SignInRow key={line.account.id} line={line} />
            ))}
          </Card>
        </div>
        <div className="grid min-w-[min(100%,420px)] flex-[550_1_0]">
          <Card title={providerLabel("antigravity")} help="Uses the Google account signed in on each machine." label="Antigravity machines" empty={antigravity.length === 0 ? "No machine has reported its Antigravity yet" : undefined}>
            {antigravity.map(({ id, name: machine, login, status, older, signIn, settings }) => (
              <li key={id} className={row}>
                <Words>
                  <span title={machine} className={name}>
                    {login ?? machine}
                  </span>
                  <span className={detail}>{login ? `${machine} · ${status}` : status}</span>
                </Words>
                <div className="flex flex-col items-end">
                  {older && <Older>{older}</Older>}
                  <div className={older ? "pt-2" : "pt-4"}>
                    {signIn && (
                      <RowAction wide onClick={signIn}>
                        Sign in
                      </RowAction>
                    )}
                    {settings && (
                      <Link to="/settings/machines/$machine" params={{ machine: id }} className={`${look} w-[180px]`}>
                        Machine settings →
                      </Link>
                    )}
                  </div>
                </div>
              </li>
            ))}
            {added.map((line) => (
              <SignInRow key={line.account.id} line={line} />
            ))}
          </Card>
        </div>
      </div>
      <div className="mt-[50px] flex flex-col">
        {reason && <LockedReason reason={reason} className="-mt-7 mb-3" />}
        {refusal && <Refusal message={refusal.message} className="-mt-7 mb-3" />}
        <Card title="Claude and Codex" help="Drag to set priority within a provider. Disabled accounts stay available for later." label="Claude and Codex accounts" empty={lines.length === 0 ? "No Claude or Codex accounts" : undefined}>
          {lines.map((line) => (
            <AccountRow key={`${line.provider} ${line.identity.identity}`} accounts={accounts} line={line} />
          ))}
        </Card>
      </div>
      <button
        ref={holdAdd}
        type="button"
        onClick={() => setAdding({})}
        className={`mt-[50px] flex h-[34px] w-[183px] shrink-0 items-center justify-center rounded-md bg-(--set-accent) text-[13px] font-semibold text-(--set-on-accent) ${focusRing}`}>
        + Add account
      </button>
    </div>
  );
}

export function SettingsAccountAccess(props: PageProps) {
  const root = useRef<HTMLDivElement>(null);
  const accounts = useAccounts(props, root);
  const { dialogs } = accounts;
  const phone = usePhone();
  return (
    <div ref={root} data-testid="settings-main" className={mainLook}>
      {phone ? <PhoneAccess accounts={accounts} /> : <Desktop accounts={accounts} />}
      {dialogs}
    </div>
  );
}
