import { Link } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState, type FC, type ReactNode, type Ref } from "react";
import { PlusIcon } from "./accountIcons";
import { accentButton, plainButton } from "./AddAccount";
import { useFactoryOverview } from "./factory";
import { CROSS, StatusMark, TICK } from "./flow/StatusMark";
import { LOGIN_PATTERN, LOGIN_RULE } from "./generated/limits";
import { accountsOf, afterReport, begin, copies, heldBack, holds, settle, storing, targetsOf, type Account, type Answer, type Held, type Login, type Outcome, type Target, type Transfer, type Transfers, type Unsaved } from "./githubAccounts";
import { listed, plural } from "./labels";
import { KeyIcon } from "./MachineKept";
import { failure, storeSecret } from "./machineSecrets";
import { MD, useMediaQuery } from "./media";
import { lostFocus } from "./Modal";
import { loginKey } from "./projectApi";
import { SettingInput } from "./SettingSelect";
import { Page, pageAction, type PageProps } from "./SettingsRow";

const LOGIN = new RegExp(LOGIN_PATTERN);

const card = "min-w-0 rounded-xl border border-(--set-border) bg-(--set-card)";
const textLink = "text-[13px] font-medium whitespace-nowrap text-(--set-accent-text) hover:underline";
const quiet = "text-[12px] leading-[17px] text-(--set-muted)";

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
    if (account.isDefault) return "Project default";
    if (!added.has(account.key)) return "Available for project overrides";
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

  return (
    <Page
      title="Credentials"
      intro="Choose an account, then select the machines that can use its token."
      action={
        <button type="button" className={pageAction} disabled={sending} onClick={() => open?.kind !== "new" && start("new", "", "missing")}>
          <PlusIcon />
          Add account
        </button>
      }
    >
      {waiting && <p className="text-sm text-(--set-muted)">Loading…</p>}
      {state.synced && !waiting && (
        <div className="grid items-start gap-5 lg:grid-cols-[337px_minmax(0,1fr)]">
          <div className="flex min-w-0 flex-col gap-5">
            <Accounts entries={accounts.map(entry)} unread={open ? undefined : unread} disabled={sending} adding={open?.kind === "new" && !chosen ? { login: named.login, segments: segments(named, true) } : undefined} />
            <div className={`${card} flex gap-3 p-4`}>
              <span className="pt-0.5">
                <KeyIcon />
              </span>
              <div className="flex min-w-0 flex-col gap-1">
                <p className="text-[13px] font-medium text-(--set-text)">One entry, local copies</p>
                <p className={quiet}>Each selected machine stores its own copy. New machines need the token entered again. Replacing a token on one machine leaves the others alone.</p>
              </div>
            </div>
          </div>
          {open ? (
            <TokenForm
              key={open.id}
              titleRef={title}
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

function Accounts({ entries, unread, adding, disabled }: { entries: Entry[]; unread?: string; adding?: { login: string; segments: Segment[] }; disabled: boolean }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className={`${card} overflow-hidden`}>
      <h3 id={id} className="border-b border-(--set-border) px-4 py-3 text-[13px] leading-[normal] font-semibold text-(--set-text)">
        GitHub
      </h3>
      <ul aria-label="GitHub accounts" className="divide-y divide-(--set-border)">
        {entries.map((entry) => (
          <AccountRow {...entry} key={entry.key} disabled={disabled} />
        ))}
        {adding && <AccountRow login={adding.login} note="New account" segments={adding.segments} count={0} current disabled={disabled} onOpen={() => {}} />}
      </ul>
      {unread !== undefined && <Unread reason={unread} className={`px-4 py-3 ${entries.length > 0 ? "border-t border-(--set-border)" : ""}`} />}
      <div className="border-t border-(--set-border) px-4 py-3">
        <Link to="/settings/$category" params={{ category: "projects" }} className={textLink}>
          Project login settings →
        </Link>
      </div>
    </section>
  );
}

function AccountRow({ login, note, segments, count, current, disabled, onOpen }: Omit<Entry, "key"> & { disabled: boolean }) {
  return (
    <li>
      <button type="button" aria-current={current || undefined} disabled={disabled} onClick={onOpen} className={`flex w-full flex-col gap-2 px-4 py-3 text-left ${current ? "bg-(--set-accent-wash)" : "enabled:hover:bg-(--set-raised)"}`}>
        <span className="flex w-full min-w-0 flex-col gap-0.5">
          {login !== "" && <span className="truncate font-flow-mono text-[13px] font-medium text-(--set-text)">{login}</span>}
          <span className={login === "" ? "text-[13px] font-medium text-(--set-text)" : quiet}>{note}</span>
        </span>
        <span className="flex w-full items-center gap-3">
          <span aria-hidden="true" className="flex h-1.5 min-w-0 flex-1 gap-1">
            {segments.map((segment, at) => (
              <span key={at} data-segment={segment} className={`min-w-0 flex-1 rounded-full ${SEGMENT[segment]}`} />
            ))}
          </span>
          <span className="shrink-0 text-[12px] whitespace-nowrap text-(--set-muted) tabular-nums">
            {count} of {segments.length}
          </span>
        </span>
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

function Chosen({ titleRef, account, rows, transfer, onOpen }: { titleRef: Ref<HTMLHeadingElement>; account: Account; rows: StatusRow[]; transfer: Transfer | undefined; onOpen: (pick: Pick) => void }) {
  const id = useId();
  const missing = rows.filter((row) => row.missing);
  const retry = rows.filter((row) => !row.lock && row.outcome?.kind === "failed").map((row) => row.id);
  return (
    <section aria-labelledby={id} className={card}>
      <header className="flex flex-wrap items-center gap-x-4 gap-y-3 p-4">
        <div className="flex min-w-0 flex-1 basis-48 flex-col gap-1">
          <h3 id={id} ref={titleRef} tabIndex={-1} className="font-flow-mono text-[16px] outline-none leading-[normal] font-semibold break-words text-(--set-text)">
            {account.login}
          </h3>
          <p className={quiet}>
            {rows.filter((row) => row.holds).length} of {rows.length} machines confirmed
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          {account.isDefault && (
            <Link to="/settings/$category" params={{ category: "projects" }} className={textLink}>
              Project defaults →
            </Link>
          )}
          {retry.length > 1 ? (
            <button type="button" className={accentButton} onClick={() => onOpen(retry)}>
              Retry failed machines
            </button>
          ) : missing.length > 0 ? (
            <button type="button" className={accentButton} onClick={() => onOpen("missing")}>
              Add token
            </button>
          ) : (
            <button type="button" className={plainButton} onClick={() => onOpen("none")}>
              Manage tokens
            </button>
          )}
        </div>
      </header>
      <Notice account={account} rows={rows} missing={missing} transfer={transfer} />
      <div className="flex items-baseline justify-between gap-4 border-t border-(--set-border) px-4 pt-3 pb-2">
        <h4 className="text-[13px] font-semibold text-(--set-text)">Machine access</h4>
        <p className="text-[12px] text-(--set-muted)">Last reported status</p>
      </div>
      <ul aria-label="Machine access" className="divide-y divide-(--set-border) border-t border-(--set-border)">
        {rows.map((row) => {
          const { word, mark, reason } = statusOf(row);
          return (
            <li key={row.id} aria-label={row.name} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3">
              <Mark kind={mark} />
              {row.linked ? (
                <Link to="/settings/machines/$machine" params={{ machine: row.id }} className="min-w-0 flex-1 truncate font-flow-mono text-[13px] text-(--set-text) hover:underline">
                  {row.name}
                </Link>
              ) : (
                <span className="min-w-0 flex-1 truncate font-flow-mono text-[13px] text-(--set-text)">{row.name}</span>
              )}
              <span className={`shrink-0 text-[12px] ${WORD[mark]}`}>{word}</span>
              {mark === "failed" && (
                <button type="button" aria-label={`Retry ${row.name}`} className={plainButton} onClick={() => onOpen([row.id])}>
                  Retry
                </button>
              )}
              {reason && <p role={mark === "unsure" ? "alert" : undefined} className={`basis-full pl-[30px] break-words ${quiet}`}>{reason}</p>}
            </li>
          );
        })}
      </ul>
      <footer className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t border-(--set-border) px-4 py-3">
        <p className={`min-w-0 flex-1 basis-56 ${quiet}`}>Offline machines cannot receive a token. Update older machines before trying again.</p>
        <Link to="/settings/$category" params={{ category: "machines" }} className={textLink}>
          Machine settings →
        </Link>
      </footer>
    </section>
  );
}

function Notice({ account, rows, missing, transfer }: { account: Account; rows: StatusRow[]; missing: StatusRow[]; transfer: Transfer | undefined }) {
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
        {transfer?.skipped && "Offline and outdated machines were skipped."}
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
  plain: { box: "bg-(--set-raised)", role: undefined },
  saved: { box: "bg-(--set-ok)/12", role: "status" },
  failed: { box: "bg-(--set-err)/12", role: "alert" },
} as const;

function Banner({ tone, title, children }: { tone: keyof typeof BANNER; title: string; children: ReactNode }) {
  return (
    <div role={BANNER[tone].role} className={`mx-4 mb-4 flex flex-col gap-0.5 rounded-lg px-3.5 py-3 break-words ${BANNER[tone].box}`}>
      <p className="text-[13px] font-medium text-(--set-text)">{title}</p>
      {children && <p className={quiet}>{children}</p>}
    </div>
  );
}

type FormRow = Target & { has: boolean; picked: boolean; outcome: Outcome | undefined };

const SENDING: Record<Outcome["kind"], string> = { storing: "Storing…", saved: "Token saved", failed: "Save failed", unconfirmed: "Not confirmed" };

function heard(outcome: Outcome | undefined) {
  if (!outcome) return undefined;
  return outcome.kind === "failed" || outcome.kind === "unconfirmed" ? "alert" : "status";
}

function TokenForm({
  titleRef,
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
  const phone = !useMediaQuery(MD, true);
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
    <section aria-labelledby={`${id}-title`} className={card}>
      <form
        className="flex flex-col"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) void send();
        }}
      >
        <div className="flex flex-col gap-1 p-4">
          <h3 id={`${id}-title`} ref={titleRef} tabIndex={-1} className={`text-[16px] outline-none leading-[normal] font-semibold break-words text-(--set-text) ${title === draft.login ? "font-flow-mono" : ""}`}>
            {title}
          </h3>
          <p className={quiet}>Enter the token once. Only checked machines will receive it.</p>
        </div>
        <div className="grid gap-4 px-4 pb-4 md:grid-cols-2">
          <div className="flex min-w-0 flex-col gap-1.5">
            <label htmlFor={`${id}-login`} className="text-[12px] font-medium text-(--set-text)">
              GitHub login
            </label>
            <SettingInput id={`${id}-login`} readOnly={draft.kind === "token" || sending} autoFocus={draft.focus && draft.kind === "new"} value={draft.login} onChange={(e) => onLogin(e.target.value)} />
            {bad && (
              <p role="alert" className="text-[12px] text-(--set-err)">
                A GitHub login is {LOGIN_RULE}.
              </p>
            )}
          </div>
          <div className="flex min-w-0 flex-col gap-1.5">
            <label htmlFor={`${id}-token`} className="text-[12px] font-medium text-(--set-text)">
              Personal access token
            </label>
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
          </div>
          <p className={`md:col-span-2 ${quiet}`}>Selecting a machine with an existing token will replace its copy.</p>
        </div>
        <div className="flex items-baseline justify-between gap-4 border-t border-(--set-border) px-4 pt-3 pb-2">
          <h4 className="text-[13px] font-semibold text-(--set-text)">Choose machines</h4>
          <p className="text-[12px] text-(--set-muted) tabular-nums">{picked.length} selected</p>
        </div>
        <ul aria-label="Choose machines" className="divide-y divide-(--set-border) border-t border-(--set-border)">
          {rows.map((row) => (
            <li key={row.id} aria-label={row.name}>
              <label className={`flex items-center gap-3 px-4 py-3 ${row.lock ? "" : "cursor-pointer"}`}>
                {row.lock ? <LockIcon /> : <input type="checkbox" className="size-4 shrink-0 accent-(--set-accent)" disabled={sending} checked={row.picked} onChange={(e) => onPick(row.id, e.target.checked)} />}
                <span className="min-w-0 flex-1 truncate font-flow-mono text-[13px] text-(--set-text)">{row.name}</span>
                <span role={row.lock ? undefined : heard(row.outcome)} className="shrink-0 text-[12px] text-(--set-muted)">
                  {row.lock ?? (row.outcome ? SENDING[row.outcome.kind] : row.has ? "Already stored" : "Add token")}
                </span>
              </label>
            </li>
          ))}
        </ul>
        {unread !== undefined && <Unread reason={unread} className="border-t border-(--set-border) px-4 py-3" />}
        {!defaultRead && unread === undefined && <p className="border-t border-(--set-border) px-4 py-3 text-sm text-(--set-muted)">Loading…</p>}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-3 border-t border-(--set-border) px-4 py-3">
          <p className={`min-w-0 flex-1 basis-56 ${quiet}`}>The token field clears after this transfer.</p>
          <div className="flex items-center gap-2">
            <button type="button" className={`${plainButton} disabled:opacity-50`} disabled={sending} onClick={onCancel}>
              Cancel
            </button>
            <button type="submit" className={accentButton} disabled={!ready}>
              Add token on {plural(picked.length, "machine")}
            </button>
          </div>
        </div>
      </form>
    </section>
  );
}

const DASH = "M5.3 8h5.4";

type MarkKind = "stored" | "locked" | "none" | "failed" | "unsure";

const WORD: Record<MarkKind, string> = {
  stored: "text-(--set-ok-text)",
  locked: "text-(--set-muted)",
  none: "text-(--set-muted)",
  failed: "text-(--set-err)",
  unsure: "text-(--set-warn)",
};

const MARK: Record<MarkKind, { box: string; path?: string }> = {
  stored: { box: "bg-(--set-ok)/15 text-(--set-ok-text)", path: TICK },
  locked: { box: "bg-(--set-raised) text-(--set-muted)", path: DASH },
  none: { box: "border-[1.5px] border-(--set-muted)" },
  failed: { box: "bg-(--set-err)/15 text-(--set-err)", path: CROSS },
  unsure: { box: "border-[1.5px] border-(--set-warn) text-(--set-warn)", path: DASH },
};

function Mark({ kind }: { kind: MarkKind }) {
  const { box, path } = MARK[kind];
  return (
    <span aria-hidden="true" data-mark={kind} className={`flex size-[18px] shrink-0 items-center justify-center rounded-full ${box}`}>
      {path && <StatusMark path={path} className="" />}
    </span>
  );
}

function LockIcon() {
  return (
    <svg data-lock="" aria-hidden="true" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" className="shrink-0 text-(--set-muted)">
      <rect x="3.2" y="7" width="9.6" height="6.6" rx="1.4" />
      <path d="M5.4 7V5a2.6 2.6 0 0 1 5.2 0v2" />
    </svg>
  );
}
