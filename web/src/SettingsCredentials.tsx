import { Link } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState, type FC, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import { CheckIcon, ChevronRightIcon, ChosenIcon, CrossIcon, FieldLockIcon, KeyIcon, LockIcon, MinusIcon } from "./credentialIcons";
import { useFactoryOverview } from "./factory";
import { LOGIN_PATTERN, LOGIN_RULE } from "./generated/limits";
import { accountsOf, afterReport, begin, copies, heldBack, holds, settle, storing, targetsOf, type Account, type Answer, type Held, type Login, type Outcome, type Target, type Transfer, type Transfers, type Unsaved } from "./githubAccounts";
import { listed, plural } from "./labels";
import { failure, storeSecret } from "./machineSecrets";
import { MD, useMediaQuery } from "./media";
import { lostFocus } from "./Modal";
import { loginKey } from "./projectApi";
import { SettingInput } from "./SettingSelect";
import { BackTo, backLook } from "./SettingsMap";
import { Page, type PageProps } from "./SettingsRow";

const LOGIN = new RegExp(LOGIN_PATTERN);

const edge = "outline-1 outline-offset-[-0.5px] outline-(--set-border) outline-solid";
const box = "rounded-lg border border-(--set-border) bg-(--set-card)";
const quiet = "text-[14px] leading-[normal] font-medium text-(--set-muted)";
const small = "text-[13px] leading-[normal] font-medium text-(--set-muted)";
const heading = "text-[17px] leading-[normal] font-semibold text-(--set-text) md:text-[16px]";
const textLink = "text-[14px] leading-[normal] font-semibold whitespace-nowrap text-(--set-accent-text) hover:underline";
const button = "flex h-[46px] items-center justify-center rounded-lg px-4 text-[14px] leading-[normal] font-semibold whitespace-nowrap disabled:opacity-50 md:h-10";
const accentButton = `${button} bg-(--set-accent) text-(--set-on-accent)`;
const plainButton = `${button} border border-(--set-border) bg-(--set-card) text-(--set-text) enabled:hover:bg-(--set-raised)`;
const linkButton = `${button} border border-(--set-border) bg-(--set-card) text-(--set-text) hover:bg-(--set-raised)`;
const rule = "before:absolute before:inset-x-0 before:top-0 before:h-px before:bg-(--set-border) first:before:hidden";
const line = `relative flex min-h-[62px] items-start md:min-h-[59px] ${rule}`;
const machineRows = "max-md:mt-[13px] max-md:rounded-[10px] max-md:bg-(--set-card) max-md:px-[13px] max-md:outline-1 max-md:outline-offset-[-0.5px] max-md:outline-(--set-border) max-md:outline-solid md:mr-[26px] md:ml-[25px] md:mt-[15px] md:border-t md:border-(--set-border)";
const CARD = "md:rounded-[11px] md:bg-(--set-card) md:outline-1 md:outline-offset-[-0.5px] md:outline-(--set-border) md:outline-solid";
const field = "[&_input]:pb-0.5 [&_input]:h-[45px] [&_input]:rounded-[7px] [&_input]:bg-(--set-bg) [&_input]:text-[14px] [&_input]:font-medium [&_input]:text-(--set-text) [&_input]:font-flow-mono";
const HEAD =
  "[&>section>header+div]:mt-[11px] [&>section>header]:items-start [&>section>header>div:first-child]:gap-[9px] [&_h2]:text-[25px] [&_h2]:font-normal [&>section>header_p]:text-[14px] [&>section>header_p]:leading-[normal] [&>section>header_p]:font-medium max-md:[&>section>header_p]:sr-only md:[&>section>header+div]:mt-[39px]";
const DEFAULT = "Project default";
const OVERRIDES = "Available for project overrides";
const REPLACES = "Selecting a machine with an existing token will replace its copy.";
const machineName = "min-w-0 max-w-full truncate font-flow-mono text-[14px] leading-[normal] max-md:mt-2.5 md:mt-[19px] md:w-[177px] md:shrink-0";
const machineWord = "text-[13px] leading-[normal] font-medium max-md:mt-[5px] md:mt-5 md:text-[14px]";

type Pick = "missing" | "none" | string[];

interface Draft {
  id: number;
  kind: "new" | "token";
  login: string;
  pick: Pick;
  chosen: Record<string, boolean>;
  focus: boolean;
}

type Segment = "confirmed" | "checked" | "failed" | "none";

const SEGMENT: Record<Segment, string> = {
  confirmed: "bg-(--set-ok)",
  checked: "bg-(--set-accent)",
  failed: "bg-(--set-err)",
  none: "bg-(--set-border)",
};

const saved = (outcome: Outcome | undefined) => outcome?.kind === "saved";

function useTransfers(held: Held) {
  const [transfers, setTransfers] = useState<Transfers>(new Map());
  const [seen, setSeen] = useState(held);
  if (seen !== held) {
    setSeen(held);
    setTransfers((now) => afterReport(now, seen, held));
  }
  return [transfers, setTransfers] as const;
}

export const SettingsCredentials: FC<PageProps> = ({ state, machines, here }) => {
  const overview = useFactoryOverview(state.factory, state.settings.seq);
  const [failure, setFailure] = useState<string>();
  if (overview.error && overview.error.message !== failure) setFailure(overview.error.message);
  const [transfers, setTransfers] = useTransfers(state.held);
  const [added, setAdded] = useState<ReadonlyMap<string, string>>(new Map());
  const [selected, setSelected] = useState<string>();
  const [seq, setSeq] = useState(0);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [sending, setSending] = useState(false);
  const title = useRef<HTMLHeadingElement>(null);
  const closed = useRef(false);
  const latest = useRef(state.held);
  useEffect(() => {
    latest.current = state.held;
  }, [state.held]);
  useEffect(() => {
    if (closed.current && lostFocus()) title.current?.focus();
    closed.current = false;
  }, [seq]);

  const targets = targetsOf(machines, state.capabilities, here);
  const accounts = accountsOf(targets, state.held, overview.data?.settings.project_defaults?.login ?? "", added);
  const unread = overview.data === undefined ? failure : undefined;
  const waiting = !state.synced || (!overview.data && unread === undefined && accounts.length === 0 && draft === null);
  const auto = state.synced && overview.data !== undefined && accounts.length === 0;
  const open: Draft | null = draft ?? (auto ? { id: seq, kind: "new", login: "", pick: "missing", chosen: {}, focus: false } : null);

  const phone = !useMediaQuery(MD, true);
  const draftKey = open ? loginKey(open.login) : undefined;
  const chosen = open ? accounts.find((account) => account.key === draftKey) : (accounts.find((account) => account.key === selected) ?? accounts[0]);
  const key = open ? draftKey! : (chosen?.key ?? "");
  const transfer = transfers.get(key);

  const confirmed = (target: Target, account: Login) => !target.lock && holds(state.held[target.id], account);
  const has = (target: Target, account: Login) => holds(state.held[target.id], account) || saved(transfers.get(loginKey(account.login))?.outcomes[target.id]);
  const named: Login = chosen ?? { login: open?.login.trim() ?? "", isDefault: false };
  const already = (target: Target) => LOGIN.test(named.login) && has(target, named);
  const picked = (target: Target) => {
    if (!open || target.lock) return false;
    if (sending) return transfer?.run.includes(target.id) ?? false;
    const usual = open.pick === "missing" ? !already(target) : open.pick !== "none" && open.pick.includes(target.id);
    return open.chosen[target.id] ?? usual;
  };

  const start = (kind: Draft["kind"], login: string, pick: Pick) => {
    setSeq(seq + 1);
    setDraft({ id: seq + 1, kind, login, pick, chosen: {}, focus: true });
  };
  const close = () => {
    closed.current = true;
    setSeq(seq + 1);
    setDraft(null);
  };
  const segments = (account: Login, inForm: boolean) =>
    targets.map((target): Segment => {
      if (inForm && picked(target)) return "checked";
      if (!target.lock && transfers.get(loginKey(account.login))?.outcomes[target.id]?.kind === "failed") return "failed";
      return confirmed(target, account) ? "confirmed" : "none";
    });
  const note = (account: Account) => {
    if (account.isDefault) return DEFAULT;
    if (!added.has(account.key)) return OVERRIDES;
    const reached = targets.some((target) => has(target, account));
    return reached ? "Added to the fleet" : "New account";
  };
  const entry = (account: Account) => ({
    key: account.key,
    login: account.login,
    note: note(account),
    segments: segments(account, open !== null && chosen?.key === account.key),
    count: targets.filter((target) => confirmed(target, account)).length,
    current: chosen?.key === account.key,
    onOpen: () => {
      setSelected(account.key);
      if (draft) close();
    },
  });

  const alone = phone && open !== null && accounts.length > 0;

  return (
    <div className={`relative ${HEAD} ${alone ? "[&>section>header]:hidden [&>section>header+div]:mt-0!" : ""}`}>
    <Page
      title="Credentials"
      intro="Choose a service and account, then select the machines that can use its token."
      action={
        <button type="button" aria-label="Add account" className="whitespace-nowrap text-[14px] leading-[normal] font-semibold disabled:opacity-50 max-md:absolute max-md:top-[48px] max-md:right-[10px] max-md:h-8 max-md:text-(--set-accent-text) md:mt-1 md:mr-px md:h-10 md:w-[168px] md:rounded-lg md:bg-(--set-accent) md:text-(--set-on-accent)" disabled={sending} onClick={() => open?.kind !== "new" && start("new", "", "missing")}>
          ＋ Add account
        </button>
      }
    >
      {waiting && <p className="text-sm text-(--set-muted)">Loading…</p>}
      {state.synced && !waiting && (
        <div className="grid items-start xl:grid-cols-[337px_minmax(0,1fr)] xl:gap-x-5">
          {!alone && (
            <div className="contents min-w-0 flex-col gap-[23px] md:flex">
              <Accounts
                entries={accounts.map(entry)}
                unread={open ? undefined : unread}
                disabled={sending}
                phone={phone}
                adding={open?.kind === "new" && !chosen ? { login: named.login, segments: segments(named, true) } : undefined}
              />
              <div className="order-last flex flex-col rounded-[10px] bg-(--set-raised) min-h-[210px] p-5 max-md:mt-5">
                <KeyIcon className="text-(--set-accent-text)" />
                <p className="mt-[15px] text-[16px] leading-[normal] font-semibold text-(--set-text)">One entry, local copies</p>
                <p className="mt-4 pr-8 text-[14px] leading-[normal] text-(--set-muted)">Each selected machine stores its own copy. New machines need the token entered again. Replacing a token on one machine leaves the others alone.</p>
              </div>
            </div>
          )}
          {open ? (
            <TokenForm
              key={open.id}
              titleRef={title}
              phone={phone}
              alone={alone}
              draft={open}
              rows={targets.map((target) => ({ ...target, has: already(target), picked: picked(target), outcome: sending ? transfer?.outcomes[target.id] : undefined }))}
              sending={sending}
              defaultRead={overview.data !== undefined}
              unread={unread}
              onTouch={() => setDraft(open)}
              onLogin={(login) => setDraft({ ...open, login })}
              onPick={(id, on) => setDraft({ ...open, chosen: { ...open.chosen, [id]: on } })}
              onCancel={close}
              onStart={(run) => {
                setDraft(open);
                setSending(true);
                setSelected(key);
                if (!chosen) setAdded((now) => new Map(now).set(key, named.login));
                setTransfers((now) => begin(now, named, run, targets.some((target) => target.lock)));
              }}
              onStoring={(id) => {
                const held = latest.current;
                setTransfers((now) => storing(now, key, id, held));
                return { logins: copies(held[id], named), held: held[id]?.logins ?? [] };
              }}
              onAnswer={(id, answer) => setTransfers((now) => settle(now, key, id, answer))}
              onDone={() => {
                setSending(false);
                close();
              }}
            />
          ) : (
            chosen && (
              <Chosen
                titleRef={title}
                phone={phone}
                account={chosen}
                rows={targets.map((target) => ({ ...target, holds: confirmed(target, chosen), linked: has(target, chosen), missing: !target.lock && !has(target, chosen), outcome: transfer?.outcomes[target.id] }))}
                transfer={transfer}
                onOpen={(pick) => start("token", chosen.login, pick)}
              />
            )
          )}
        </div>
      )}
    </Page>
    </div>
  );
};

function Unread({ reason, className }: { reason: string; className: string }) {
  return (
    <p role="alert" className={`text-sm break-words text-(--set-err) ${className}`}>
      The project default login could not be read: {reason}
    </p>
  );
}

interface Entry {
  key: string;
  login: string;
  note: string;
  segments: Segment[];
  count: number;
  current: boolean;
  onOpen: () => void;
}

function Accounts({ entries, unread, adding, disabled, phone }: { entries: Entry[]; unread?: string; adding?: { login: string; segments: Segment[] }; disabled: boolean; phone: boolean }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col md:rounded-[11px] md:bg-(--set-card) md:pt-[9px] md:outline-1 md:outline-offset-[-0.5px] md:outline-(--set-border) md:outline-solid xl:min-h-[445px]">
      <h3 id={id} className={`${box} h-[42px] px-3 pt-2.5 text-[15px] leading-[normal] font-semibold text-(--set-text) max-md:w-[min(182px,calc(100%-126px))] md:mx-2.5`}>
        GitHub
      </h3>
      <ul aria-label="GitHub accounts" className="mt-[7px] flex flex-col gap-[9px] md:mx-[9px] md:mt-1.5 md:gap-2">
        {entries.map((entry) => (
          <AccountRow {...entry} key={entry.key} disabled={disabled} phone={phone} />
        ))}
        {adding && <AccountRow login={adding.login} note="New account" segments={adding.segments} count={0} current disabled={disabled} phone={phone} onOpen={() => {}} />}
      </ul>
      {unread !== undefined && <Unread reason={unread} className="py-3 md:px-4" />}
      {!phone && (
        <div className="mt-auto px-4 pt-[3px] pb-[17px]">
          <Link to="/settings/$category" params={{ category: "projects" }} className={linkButton}>
            Project login settings →
          </Link>
        </div>
      )}
    </section>
  );
}

function AccountRow({ login, note, segments, count, current, disabled, phone, onOpen }: Omit<Entry, "key"> & { disabled: boolean; phone: boolean }) {
  const shade = current ? "bg-[color-mix(in_srgb,var(--set-accent)_var(--set-menu-new),transparent)]" : "enabled:hover:bg-(--set-raised)";
  const Arrow = phone && current ? ChosenIcon : ChevronRightIcon;
  return (
    <li className={`rounded-[10px] max-md:outline-1 max-md:outline-offset-[-0.5px] max-md:outline-(--set-border) max-md:outline-solid md:rounded-lg ${current ? "" : "max-md:bg-(--set-card)"}`}>
      <button
        type="button"
        aria-current={current || undefined}
        disabled={disabled}
        onClick={onOpen}
        className={`relative grid w-full grid-cols-[minmax(0,197px)_minmax(44px,1fr)] rounded-[inherit] pr-12 pb-[21px] pl-3.5 text-left max-md:pt-3 md:grid-cols-[minmax(0,191px)_minmax(0,1fr)] md:pt-[13px] md:pb-[19px] ${shade}`}
      >
        {login !== "" && <span className="truncate pr-3 font-flow-mono text-[15px] leading-5 font-semibold text-(--set-text) md:col-span-2 md:pr-0 md:text-[16px] md:leading-[21px]">{login}</span>}
        <span className={login === "" ? "col-span-2 text-[15px] leading-5 font-semibold text-(--set-text) md:text-[16px] md:leading-[21px]" : phone ? "mt-px truncate text-[12px] leading-[normal] font-medium text-(--set-muted)" : `col-span-2 mt-[7px] ${small}`}>
          {phone && note === DEFAULT ? "Default" : phone && note === OVERRIDES ? <span className="sr-only">{note}</span> : note}
        </span>
        <span aria-hidden="true" className="mt-[19px] flex h-[9px] w-[174px] max-w-full min-w-0 gap-1 md:mt-[17px]">
          {segments.map((segment, at) => (
            <span key={at} data-segment={segment} className={`min-w-0 flex-1 rounded-xs ${SEGMENT[segment]}`} />
          ))}
        </span>
        <span className={`mt-[13px] whitespace-nowrap md:mt-3 ${small}`}>
          {count} of {segments.length}
        </span>
        <Arrow className={`absolute top-[29px] right-[21px] md:top-[39px] md:right-[19px] ${current ? "text-(--set-accent-text)" : "text-(--set-muted)"}`} />
      </button>
    </li>
  );
}

type StatusRow = Target & { holds: boolean; linked: boolean; missing: boolean; outcome: Outcome | undefined };

function statusOf({ lock, holds, outcome }: StatusRow): { word: string; mark: MarkKind; reason?: string } {
  if (lock) return { word: lock, mark: "locked" };
  if (outcome?.kind === "failed") return { word: "Save failed", mark: "failed", reason: outcome.text };
  if (outcome?.kind === "unconfirmed") return { word: "Not confirmed", mark: "unsure", reason: outcome.text };
  if (outcome?.kind === "saved") return { word: "Token saved", mark: "stored" };
  return holds ? { word: "Token stored", mark: "stored" } : { word: "No token", mark: "none" };
}

function Chosen({ titleRef, phone, account, rows, transfer, onOpen }: { titleRef: Ref<HTMLHeadingElement>; phone: boolean; account: Account; rows: StatusRow[]; transfer: Transfer | undefined; onOpen: (pick: Pick) => void }) {
  const id = useId();
  const missing = rows.filter((row) => row.missing);
  const retry = rows.filter((row) => !row.lock && row.outcome?.kind === "failed").map((row) => row.id);
  const held = rows.filter((row) => row.holds).length;
  const wide = "max-md:w-full md:min-w-[193px]";
  const actions = (
    <div className="flex flex-wrap items-center justify-end gap-x-4 gap-y-2 max-md:mt-5 md:mt-[3px]">
      {account.isDefault && (
        <Link to="/settings/$category" params={{ category: "projects" }} className={`${textLink} max-md:order-last`}>
          Project defaults →
        </Link>
      )}
      {retry.length > 0 ? (
        <button type="button" className={`${accentButton} ${wide}`} onClick={() => onOpen(retry)}>
          Retry failed {retry.length === 1 ? "machine" : "machines"}
        </button>
      ) : missing.length > 0 ? (
        <button type="button" className={`${accentButton} ${wide}`} onClick={() => onOpen("missing")}>
          Add token
        </button>
      ) : (
        <button type="button" className={`${plainButton} ${wide}`} onClick={() => onOpen("none")}>
          Manage tokens
        </button>
      )}
    </div>
  );
  return (
    <section aria-labelledby={id} className={`min-w-0 max-md:mt-[23px] md:max-xl:mt-5 ${CARD}`}>
      <header className="flex items-start gap-4 md:pt-5 md:pr-[25px] md:pl-6">
        <div className="min-w-0 flex-1">
          <h3 id={id} ref={titleRef} tabIndex={-1} className="font-flow-mono text-[21px] leading-7 font-semibold break-words text-(--set-text) outline-none max-md:sr-only">
            {account.login}
          </h3>
          {!phone && (
            <p className={`mt-[11px] pl-px ${quiet}`}>
              {held} of {rows.length} machines confirmed
            </p>
          )}
        </div>
        {!phone && actions}
      </header>
      <Notice phone={phone} account={account} rows={rows} missing={missing} transfer={transfer} />
      {phone && actions}
      <div className="mt-[26px] flex items-baseline justify-between gap-4 md:mt-8 md:pr-[25px] md:pl-[26px]">
        <h4 className={heading}>Machine access</h4>
        {phone ? (
          <p className={`w-[89px] shrink-0 ${quiet}`}>
            {held} of {rows.length}
            <span className="sr-only"> machines confirmed</span>
          </p>
        ) : (
          <p className={`relative -top-px w-[183px] shrink-0 ${small}`}>Last reported status</p>
        )}
      </div>
      <ul aria-label="Machine access" className={machineRows}>
        {rows.map((row) => {
          const { word, mark, reason } = statusOf(row);
          return (
            <li key={row.id} aria-label={row.name} className={`${line} flex-wrap pr-2 pl-[3px]`}>
              <Mark kind={mark} />
              <div className="flex min-w-0 flex-1 max-md:flex-col md:gap-2">
                {row.linked ? (
                  <Link to="/settings/machines/$machine" params={{ machine: row.id }} className={`${machineName} text-(--set-text) after:absolute after:inset-0 hover:underline`}>
                    {row.name}
                  </Link>
                ) : (
                  <span className={`${machineName} ${row.lock ? "text-(--set-muted)" : "text-(--set-text)"}`}>{row.name}</span>
                )}
                <span className={`${machineWord} ${WORD[mark]}`}>{word}</span>
              </div>
              {row.lock && <LockIcon className="mt-[21px] text-(--set-muted)" />}
              {!row.lock && mark !== "failed" && row.linked && (
                <span data-open-machine="" className="mt-[19px]">
                  <ChevronRightIcon className="text-(--set-muted)" />
                </span>
              )}
              {mark === "failed" && (
                <button type="button" aria-label={`Retry ${row.name}`} className={`${textLink} relative z-10 mt-5 md:mr-[3px]`} onClick={() => onOpen([row.id])}>
                  Retry
                </button>
              )}
              {reason && (
                <p role={mark === "unsure" ? "alert" : undefined} className={`basis-full pb-3 pl-[37px] break-words ${small}`}>
                  {reason}
                </p>
              )}
            </li>
          );
        })}
      </ul>
      <footer className="max-md:mt-5 md:mt-[7px]">
        <p className={`md:mr-[26px] md:ml-[25px] md:border-t md:border-(--set-border) md:pt-6 ${quiet}`}>
          {phone ? "Offline machines and machines that need an update cannot receive a token." : "Offline machines cannot receive a token. Update older machines before trying again."}
        </p>
        {phone ? (
          <div className="mt-[26px] flex gap-2.5">
            <Link to="/settings/$category" params={{ category: "machines" }} className={`${linkButton} min-w-0 flex-[157_1_0]`}>
              Machine settings
            </Link>
            <Link to="/settings/$category" params={{ category: "projects" }} className={`${linkButton} min-w-0 flex-[191_1_0]`}>
              Project logins
            </Link>
          </div>
        ) : (
          <div className="flex justify-end pt-[29px] pr-[25px] pb-[33px]">
            <Link to="/settings/$category" params={{ category: "machines" }} className={`w-[168px] ${textLink}`}>
              Machine settings →
            </Link>
          </div>
        )}
      </footer>
    </section>
  );
}

function Notice({ phone, account, rows, missing, transfer }: { phone: boolean; account: Account; rows: StatusRow[]; missing: StatusRow[]; transfer: Transfer | undefined }) {
  const stored = rows.filter((row) => transfer?.run.includes(row.id) && saved(row.outcome)).length;
  const refused = rows.filter((row) => row.outcome?.kind === "failed");
  const failed = refused.map((row) => row.name);
  const retry = refused.filter((row) => !row.lock).map((row) => row.name);
  const those = retry.length < failed.length ? listed(retry) : failed.length === 1 ? "that machine" : "those machines";
  if (failed.length > 0)
    return (
      <Banner tone="failed" title={`${stored} saved · ${failed.length} failed`}>
        {listed(failed)} did not save the token.{retry.length > 0 && ` Enter it again to retry only ${those}.`}
      </Banner>
    );
  if (stored > 0)
    return (
      <Banner tone="saved" title={`Token saved on ${plural(stored, "machine")}`}>
        The token field was cleared.{transfer?.skipped && " Offline and outdated machines were skipped."}
      </Banner>
    );
  if (missing.length > 0 && phone)
    return (
      <Banner tone="plain" title={`${plural(missing.length, "machine")} ${missing.length === 1 ? "needs" : "need"} a token`}>
        Enter once. Each selected machine stores a copy.
      </Banner>
    );
  if (missing.length > 0)
    return (
      <Banner tone="plain" title={`${plural(missing.length, "machine")} can receive this login`}>
        Add a token once for {listed(missing.map((row) => row.name))}.
      </Banner>
    );
  if (account.isDefault)
    return (
      <Banner tone="plain" title="Default for new projects">
        Override the login for a single repository in its project settings.
      </Banner>
    );
  return null;
}

const BANNER = {
  plain: { shade: "md:bg-(--set-raised)", role: undefined },
  saved: { shade: "md:bg-(--set-raised)", role: "status" },
  failed: { shade: "max-md:rounded-[9px] max-md:p-4 bg-[color-mix(in_srgb,var(--set-err)_var(--set-menu-wash),transparent)]", role: "alert" },
} as const;

function Banner({ tone, title, children }: { tone: keyof typeof BANNER; title: string; children: ReactNode }) {
  return (
    <div role={BANNER[tone].role} className={`break-words max-md:px-px md:mt-[29px] md:mr-6 md:ml-[23px] md:rounded-[9px] md:px-4 md:pt-[15px] md:pb-[27px] ${BANNER[tone].shade}`}>
      <p className="text-[18px] leading-[normal] font-semibold text-(--set-text) md:text-[16px]">{title}</p>
      <p className={`mt-[11px] md:mt-3.5 ${quiet} max-md:text-[13px]`}>{children}</p>
    </div>
  );
}

type FormRow = Target & { has: boolean; picked: boolean; outcome: Outcome | undefined };

const SENDING: Record<Outcome["kind"], string> = { storing: "Storing…", saved: "Token saved", failed: "Save failed", unconfirmed: "Not confirmed" };

function heard(outcome: Outcome | undefined) {
  if (!outcome) return undefined;
  return outcome.kind === "failed" || outcome.kind === "unconfirmed" ? "alert" : "status";
}

const FORM_WORD: Record<Outcome["kind"] | "stored" | "add" | "locked", string> = {
  storing: "text-(--set-muted)",
  saved: "text-(--set-ok-text)",
  failed: "text-(--set-err)",
  unconfirmed: "text-(--set-warn)",
  stored: "text-(--set-ok-text)",
  add: "text-(--set-accent-text)",
  locked: "text-(--set-muted)",
};

function Back({ disabled, onBack }: { disabled: boolean; onBack: () => void }) {
  const [row] = useState(() => document.getElementById("settings-back"));
  return (
    row &&
    createPortal(
      <button type="button" data-own-back="" disabled={disabled} className={`order-first disabled:opacity-50 ${backLook}`} onClick={onBack}>
        <BackTo>Credentials</BackTo>
      </button>,
      row,
    )
  );
}

function TokenForm({
  titleRef,
  phone,
  alone,
  draft,
  rows,
  sending,
  defaultRead,
  unread,
  onTouch,
  onLogin,
  onPick,
  onCancel,
  onStart,
  onStoring,
  onAnswer,
  onDone,
}: {
  titleRef: Ref<HTMLHeadingElement>;
  phone: boolean;
  alone: boolean;
  draft: Draft;
  rows: FormRow[];
  sending: boolean;
  defaultRead: boolean;
  unread?: string;
  onTouch: () => void;
  onLogin: (login: string) => void;
  onPick: (id: string, on: boolean) => void;
  onCancel: () => void;
  onStart: (run: string[]) => void;
  onStoring: (id: string) => { logins: string[]; held: string[] };
  onAnswer: (id: string, answer: Answer) => void;
  onDone: () => void;
}) {
  const id = useId();
  const [token, setToken] = useState("");
  const value = useRef<string | null>(null);
  useEffect(
    () => () => {
      value.current = null;
    },
    [],
  );
  const name = draft.login.trim();
  const bad = name !== "" && !LOGIN.test(name);
  const picked = rows.filter((row) => row.picked);
  const ready = defaultRead && name !== "" && !bad && token !== "" && picked.length > 0 && !sending;
  const title = phone ? "Share a token" : draft.kind === "new" ? "Add GitHub account" : draft.login;

  async function send() {
    value.current = token;
    const run = picked.map((row) => ({ id: row.id, name: row.name }));
    onStart(run.map((target) => target.id));
    for (const target of run) {
      const { logins, held } = onStoring(target.id);
      const unsaved: Unsaved[] = [];
      for (const login of logins) {
        const failed = heldBack(login, held, unsaved);
        if (failed) {
          unsaved.push({ ...failed, login, unsent: true });
          continue;
        }
        if (value.current === null) return;
        try {
          await storeSecret(target.id, `github:${login}`, value.current);
        } catch (error) {
          const { text, tone } = failure(error, target.name, "save");
          unsaved.push({ kind: tone === "refused" ? "failed" : "unconfirmed", text, login });
        }
      }
      onAnswer(target.id, { needed: logins, unsaved });
    }
    value.current = null;
    setToken("");
    onDone();
  }

  return (
    <section aria-labelledby={`${id}-title`} className={`min-w-0 md:max-xl:mt-5 ${alone ? "" : "max-md:mt-[23px]"} ${CARD}`}>
      {alone && <Back disabled={sending} onBack={onCancel} />}
      <form
        className="flex flex-col"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) void send();
        }}
      >
        <div className="md:px-6 md:pt-5">
          <h3 id={`${id}-title`} ref={titleRef} tabIndex={-1} className={`break-words text-(--set-text) outline-none max-md:text-[25px] max-md:leading-[normal] md:text-[21px] md:leading-7 md:font-semibold ${title === draft.login ? "font-flow-mono" : "md:relative md:-top-px"}`}>
            {title}
          </h3>
          <p className={`max-md:mt-[19px] max-md:pl-px md:mt-[9px] ${quiet}`}>
            {phone ? (
              <>
                Enter one token for the machines you select. <br />
                New machines need a separate transfer.
              </>
            ) : (
              "Enter the token once. Only checked machines will receive it."
            )}
          </p>
        </div>
        <div className="grid gap-x-4 max-md:mt-[26px] max-md:rounded-[11px] max-md:bg-(--set-card) max-md:p-[15px] max-md:pb-6 max-md:outline-1 max-md:outline-offset-[-0.5px] max-md:outline-(--set-border) max-md:outline-solid md:mt-[25px] md:grid-cols-[minmax(0,262fr)_minmax(0,416fr)] md:pr-[25px] md:pl-6">
          <div className={`min-w-0 ${field}`}>
            <label htmlFor={`${id}-login`} className={`block h-[22px] ${small}`}>
              GitHub login
            </label>
            <SettingInput id={`${id}-login`} readOnly={draft.kind === "token" || sending} autoFocus={draft.focus && draft.kind === "new"} value={draft.login} onChange={(e) => onLogin(e.target.value)} />
            {bad && (
              <p role="alert" className="mt-1.5 text-[13px] text-(--set-err)">
                A GitHub login is {LOGIN_RULE}.
              </p>
            )}
          </div>
          <div className={`min-w-0 max-md:mt-[21px] ${field}`}>
            <label htmlFor={`${id}-token`} className={`block h-[22px] ${small}`}>
              Personal access token
            </label>
            <div className="relative [&_input]:pr-10">
              <SettingInput
                id={`${id}-token`}
                type="password"
                autoComplete="new-password"
                readOnly={sending}
                autoFocus={draft.focus && draft.kind === "token"}
                value={token}
                onChange={(e) => {
                  onTouch();
                  setToken(e.target.value);
                }}
              />
              <FieldLockIcon className="pointer-events-none absolute top-[13px] right-[15px] text-(--set-muted)" />
            </div>
          </div>
          {!phone && <p className={`mt-[17px] pl-px md:col-span-2 ${small}`}>{REPLACES}</p>}
        </div>
        <div className="mt-[31px] flex items-baseline justify-between gap-4 md:pr-[25px] md:pl-[26px]">
          <h4 className={heading}>Choose machines</h4>
          <p className={`relative w-[89px] shrink-0 md:-top-px md:w-[183px] ${small} max-md:text-[14px]`}>{picked.length} selected</p>
        </div>
        <ul aria-label="Choose machines" className={machineRows}>
          {rows.map((row) => {
            const aside = row.has && !row.picked;
            const state = row.lock ? "locked" : (row.outcome?.kind ?? (row.has ? "stored" : "add"));
            return (
              <li key={row.id} aria-label={row.name} className={`relative ${rule}`}>
                <label className={`flex min-h-[62px] items-start pr-2 pl-[3px] md:min-h-[59px] ${row.lock ? "" : "cursor-pointer"}`}>
                  {!row.lock && (
                    <input
                      type="checkbox"
                      className={`absolute top-[17px] m-0 appearance-none rounded-md ${row.picked ? "bg-(--set-accent)" : "border border-(--set-border) bg-(--set-card)"} ${aside ? "right-[5px] size-[23px]" : "left-[3px] size-6"}`}
                      disabled={sending}
                      checked={row.picked}
                      onChange={(e) => onPick(row.id, e.target.checked)}
                    />
                  )}
                  {row.lock || aside ? <Mark kind={row.lock ? "locked" : "stored"} /> : <span className="relative mt-[17px] mr-[13px] flex size-6 shrink-0 items-center justify-center text-(--set-on-accent)">{row.picked && <CheckIcon className="pointer-events-none" />}</span>}
                  <span className="flex min-w-0 flex-1 max-md:flex-col md:gap-2">
                    <span className={`${machineName} ${row.lock ? "text-(--set-muted)" : "text-(--set-text)"}`}>{row.name}</span>
                    <span role={row.lock ? undefined : heard(row.outcome)} className={`${machineWord} ${FORM_WORD[state]}`}>
                      {row.lock ?? (row.outcome ? SENDING[row.outcome.kind] : row.has ? "Already stored" : "Add token")}
                    </span>
                  </span>
                  {row.lock && (
                    <span data-lock="" className="mt-[21px]">
                      <LockIcon className="text-(--set-muted)" />
                    </span>
                  )}
                  {row.picked && !phone && (
                    <span aria-hidden="true" className={`mt-5 w-[75px] shrink-0 ${small}`}>
                      Selected
                    </span>
                  )}
                </label>
              </li>
            );
          })}
        </ul>
        {unread !== undefined && <Unread reason={unread} className="py-3 md:px-[25px]" />}
        {!defaultRead && unread === undefined && <p className={`py-3 md:px-[25px] ${quiet}`}>Loading…</p>}
        {phone && <p className={`mt-5 pr-8 pl-px ${quiet}`}>Checking an existing login replaces its token on that machine only.</p>}
        <div className="flex items-start gap-x-[13px] gap-y-3 flex-wrap max-md:mt-7 md:mr-[26px] md:ml-[25px] md:mt-[7px] md:border-t md:border-(--set-border) md:pt-7 md:pb-[52px]">
          <p className={`max-md:order-last max-md:basis-full md:mt-3.5 md:min-w-[150px] md:flex-1 ${small}`}>The token field clears after this transfer.</p>
          <button type="button" className={`${plainButton} w-[113px] shrink-0 md:w-[110px]`} disabled={sending} onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className={`${accentButton} max-md:min-w-0 max-md:flex-1 md:min-w-[239px] md:shrink-0`} disabled={!ready}>
            {phone ? "Add" : "Add token"} on {plural(picked.length, "machine")}
          </button>
        </div>
      </form>
    </section>
  );
}

type MarkKind = "stored" | "locked" | "none" | "failed" | "unsure";

const WORD: Record<MarkKind, string> = {
  stored: "text-(--set-ok-text)",
  locked: "text-(--set-muted)",
  none: "text-(--set-muted)",
  failed: "text-(--set-err)",
  unsure: "text-(--set-warn)",
};

const MARK: Record<MarkKind, { look: string; Icon?: typeof CheckIcon }> = {
  stored: { look: "bg-[color-mix(in_srgb,var(--set-ok)_var(--set-menu-wash),transparent)] text-(--set-ok-text)", Icon: CheckIcon },
  locked: { look: `bg-(--set-raised) text-(--set-muted) ${edge}`, Icon: MinusIcon },
  none: { look: `bg-(--set-card) ${edge}` },
  failed: { look: "bg-[color-mix(in_srgb,var(--set-err)_var(--set-menu-wash),transparent)] text-(--set-err)", Icon: CrossIcon },
  unsure: { look: "text-(--set-warn) outline-1 outline-offset-[-0.5px] outline-(--set-warn) outline-solid", Icon: MinusIcon },
};

function Mark({ kind }: { kind: MarkKind }) {
  const { look, Icon } = MARK[kind];
  return (
    <span aria-hidden="true" data-mark={kind} className={`mt-[17px] mr-[13px] flex size-6 shrink-0 items-center justify-center rounded-full ${look}`}>
      {Icon ? <Icon /> : <span className="size-1.5 rounded-full bg-(--set-border)" />}
    </span>
  );
}
