import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Dialog, Popover } from "radix-ui";
import { useId, useRef, useState, type ReactNode } from "react";
import { CheckCircleIcon, CheckIcon, InfoIcon, PlusIcon } from "./accountIcons";
import { BackTo, compactCancelButton, compactPrimaryButton, focusRing, Foot, outlined, Shell } from "./AccountDialog";
import { get } from "./api";
import { ShieldIcon, TrashIcon, VoteIcon } from "./councilIcons";
import { saveCouncil } from "./councilSave";
import { choiceOf, voterOf } from "./councilVote";
import type { CouncilMembers as Checked, CouncilQuestion } from "./generated/rest";
import type { CouncilGate, CouncilSeat, CouncilSettings } from "./generated/wire";
import { issueShown } from "./factory";
import { plural } from "./labels";
import { MD, useMediaQuery, useWidth } from "./media";
import { agentChoices, agentValue, memberMissing, memberName, memberSent, memberTexts, NEW_MEMBER, offeredEfforts, offeredModels, readinessFacts, withAgent, withModel, type MemberTexts } from "./memberFields";
import { useReturnFocus } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { BOARD_BUSY_EVERY, pollEvery } from "./poll";
import type { Access } from "./settingAccess";
import { SettingEffort, SettingInput, SettingPick, SettingSelect, type MemberLook } from "./SettingSelect";
import { CHOOSE_MODEL, LockedReason } from "./SettingsFactory";
import { Page, pageAction, type PageProps } from "./SettingsRow";
import { ArrowUpRightIcon, ChevronRightIcon } from "./workflowIcons";

const QUESTIONS = "Ready for questions";
const VOTES = "Council can already vote on questions.";
const QUESTION = "Should the demo seed keep the original bill amounts?";
const DECISION = "Keep the bill amounts";
const REASON = "Raise the seeded funding to cover them.";
const MEMBER_MOVED = "This member changed elsewhere. Close this and open it again.";
const LIST_MOVED = "The members changed since you opened this. Close it and check the list.";
const GATES = { off: "is off", advises: "advises", decides: "decides" } as const;
const SEATS = "Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.";
const NARROW = 700;

const small = "text-[13px] font-medium text-(--set-muted)";
const heading = "text-[18px] leading-[normal] font-semibold text-(--set-text)";
const narrowHeading = "ml-0.5 text-[17px] leading-[21px] text-(--set-text)";
const card = `bg-(--set-card) ${outlined}`;
const accentLink = "text-[13px] font-semibold text-(--set-accent-text)";
const columns = "grid grid-cols-[141px_minmax(0,325fr)_minmax(0,274fr)_minmax(0,316fr)_44px]";

const providerBar: Record<MemberTexts["provider"], string> = { claude: "bg-(--set-accent)", codex: "bg-(--set-codex)", antigravity: "bg-(--set-antigravity)", grok: "bg-(--set-grok)" };

const gateWords = (gate: CouncilGate) => GATES[gate] ?? "is on";
const ordinal = (at: number) => String(at + 1).padStart(2, "0");
const factorys = (value: string | undefined) => (value ? `Factory (${value})` : "Factory");
const kept = (member: CouncilSeat): CouncilSeat => ({ ...member, account: member.account ?? "" });
const reason = (error: unknown) => (error instanceof Error ? error.message : "The member was not saved.");

interface Labelled {
  "aria-label"?: string;
  "aria-labelledby"?: string;
}

interface Fleet {
  state: PageProps["state"];
  machines: PageProps["machines"];
  factoryModel?: string;
  factoryEffort?: string;
}

interface Part extends Fleet, Labelled {
  texts: MemberTexts;
  onChange: (next: MemberTexts) => void;
  disabled?: boolean;
  member: MemberLook;
}

function AgentField({ texts, state, machines, onChange, ...control }: Omit<Part, "factoryModel" | "factoryEffort">) {
  return <SettingSelect {...control} value={agentValue(texts)} options={agentChoices(state, texts)} onChange={(event) => onChange(withAgent(texts, event.target.value, (on) => offeredModels(on, state, machines)))} />;
}

function ModelField({ texts, state, machines, factoryModel, onChange, ...control }: Omit<Part, "factoryEffort">) {
  const offered = offeredModels(texts, state, machines);
  const pick = (model: string) => onChange(withModel(texts, model, offered));
  if (texts.provider === "claude") {
    return (
      <ModelPicker
        model={texts.model || factoryModel || ""}
        onModel={pick}
        disabled={control.disabled}
        trigger={() => <SettingPick {...control}>{texts.model || factorys(factoryModel)}</SettingPick>}
      >
        {texts.model && (
          <Popover.Close onClick={() => pick("")} className="w-full border-t border-(--set-border) px-4 py-2.5 text-left text-[13px] text-(--set-muted)">
            {factorys(factoryModel)}
          </Popover.Close>
        )}
      </ModelPicker>
    );
  }
  if (offered.length === 0) {
    return (
      <SettingInput
        {...control}
        key={texts.model}
        defaultValue={texts.model}
        placeholder={CHOOSE_MODEL}
        onBlur={(event) => event.target.value.trim() !== texts.model && pick(event.target.value.trim())}
        onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
      />
    );
  }
  const models = [...new Set(["", ...offered.map((o) => o.model), texts.model])];
  return <SettingSelect {...control} value={texts.model} options={models.map((model) => ({ value: model, label: model || CHOOSE_MODEL }))} onChange={(event) => pick(event.target.value)} />;
}

function EffortField({ texts, state, machines, factoryEffort, onChange, disabled, ...control }: Omit<Part, "factoryModel">) {
  const none = texts.provider === "antigravity";
  const unset = none ? "None" : texts.provider === "claude" ? factorys(factoryEffort) : "Choose an effort";
  const efforts = none ? [] : offeredEfforts(texts, offeredModels(texts, state, machines));
  return <SettingEffort {...control} value={texts.effort} unset={unset} efforts={efforts} disabled={disabled || none} onChange={(effort) => onChange({ ...texts, effort })} />;
}

function Alert({ children, className = "" }: { children: ReactNode; className?: string }) {
  return (
    <p role="alert" className={`text-[13px] leading-[18px] break-words text-(--set-err) ${className}`}>
      {children}
    </p>
  );
}

function MemberDialog({ fleet, member, pending, problem, onClose, onEdit, onSubmit, onRemove }: { fleet: Fleet; member?: CouncilSeat; pending: boolean; problem?: string; onClose: () => void; onEdit: () => void; onSubmit: (texts: MemberTexts) => void; onRemove: () => void }) {
  const id = useId();
  const roomy = useMediaQuery(MD, true);
  const returnFocus = useReturnFocus();
  const [texts, setTexts] = useState(member ? memberTexts(member) : NEW_MEMBER);
  const [asked, setAsked] = useState(false);
  const missing = asked ? memberMissing(texts) : undefined;
  const title = member ? "Edit member" : "Add member";
  const change = (next: MemberTexts) => {
    onEdit();
    setTexts(next);
  };
  const { factoryModel, factoryEffort, ...on } = fleet;
  const part = { ...on, texts, onChange: change, disabled: pending, member: "dialog" as const };
  const label = "text-[13px] leading-4 font-semibold text-(--set-text) max-md:ml-0.5 max-md:font-normal max-md:text-(--set-muted)";
  const listed = texts.account !== "" && offeredModels(texts, fleet.state, fleet.machines).length > 0;
  const accounts = (
    <Link to="/settings/$category" params={{ category: "accounts" }} className={roomy ? `mr-[5px] -mt-px flex items-center gap-2.5 rounded-sm text-[12px] font-semibold text-(--set-accent-text) ${focusRing}` : `mt-8 flex h-[54px] items-center justify-between rounded-xl px-4 text-[15px] text-(--set-text) ${card} ${focusRing}`}>
      {roomy ? <span className="min-w-[71px]">AI accounts</span> : "Manage AI accounts"}
      {roomy ? <ArrowUpRightIcon className="-mt-px" /> : <ChevronRightIcon className="text-(--set-muted)" />}
    </Link>
  );
  return (
    <Dialog.Root open onOpenChange={(open) => !open && !pending && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="absolute inset-0 z-50 bg-(--set-backdrop)" />
        <BackTo value="Council">
          <Shell {...returnFocus} data-testid="member-dialog" look="compact" width="md:w-[564px]" title={title} words="This member votes on every question sent to Council.">
            <div className="flex min-h-0 grow flex-col overflow-y-auto max-md:px-4 max-md:pb-6">
              <div className="flex flex-col md:px-[26px]">
                <div className="mt-[34px] flex items-center justify-between max-md:mt-[13px]">
                  <span id={`${id}-agent`} className={label}>
                    Agent & connected account
                  </span>
                  {roomy && accounts}
                </div>
                <div className="mt-2.5 max-md:mt-[7px]">
                  <AgentField {...part} aria-labelledby={`${id}-agent`} />
                </div>
                <div className="mt-8 grid grid-cols-1 gap-5 max-md:mt-4 max-md:gap-4 md:grid-cols-2">
                  <div className="flex min-w-0 flex-col gap-2.5 max-md:gap-[7px]">
                    <span id={`${id}-model`} className={`truncate ${label}`}>
                      Model on {memberName(texts, fleet.state.accounts)}
                    </span>
                    <ModelField {...part} factoryModel={factoryModel} aria-labelledby={`${id}-model`} />
                  </div>
                  <div className="flex min-w-0 flex-col gap-2.5 max-md:gap-[7px]">
                    <span id={`${id}-effort`} className={label}>
                      Effort
                    </span>
                    <EffortField {...part} factoryEffort={factoryEffort} aria-labelledby={`${id}-effort`} />
                  </div>
                </div>
                <p className={`mt-[26px] flex min-h-4 items-center gap-2.5 text-[13px] leading-4 font-medium text-(--set-muted) max-md:mt-4 max-md:ml-0.5 max-md:text-[14px] max-md:leading-[19px] max-md:font-normal`}>
                  {listed && (
                    <>
                      <InfoIcon size={16} className="relative top-px shrink-0 max-md:hidden" />
                      {texts.provider === "grok" ? "Models offered by the Grok accounts on this account's machines are listed." : "Only models available on this account are listed."}
                    </>
                  )}
                </p>
                {(missing ?? problem) && <Alert className="mt-3">{missing ?? problem}</Alert>}
                {!roomy && accounts}
              </div>
              <Foot look="compact">
                {member && (
                  <button type="button" disabled={pending} onClick={onRemove} className={`mr-auto rounded-md text-[13px] font-semibold text-(--set-err) disabled:opacity-50 max-md:text-[14px] ${focusRing}`}>
                    Remove member
                  </button>
                )}
                <Dialog.Close disabled={pending} className={compactCancelButton}>
                  Cancel
                </Dialog.Close>
                <button
                  type="button"
                  disabled={pending}
                  onClick={() => {
                    setAsked(true);
                    if (!memberMissing(texts)) onSubmit(texts);
                  }}
                  className={compactPrimaryButton}
                >
                  {member ? "Save member" : "Add member"}
                </button>
              </Foot>
            </div>
          </Shell>
        </BackTo>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function MemberRow({ at, fleet, texts, disabled, note, problem, onChange, onRemove }: { at: number; fleet: Fleet; texts: MemberTexts; disabled: boolean; note?: string; problem?: string; onChange: (next: MemberTexts) => void; onRemove: () => void }) {
  const { factoryModel, factoryEffort, ...on } = fleet;
  const part = { ...on, texts, onChange, disabled, member: "row" as const };
  return (
    <li aria-label={`Member ${ordinal(at)}`} className={`${columns} min-h-[74px] border-t border-(--set-border) pt-[19px] pb-5`}>
      <span className="ml-[22px] flex size-[34px] items-center rounded-full pl-[9px] bg-(--set-raised) text-[12px] font-semibold text-(--set-text)">{ordinal(at)}</span>
      <div className="min-w-0 pr-[37px]">
        <AgentField {...part} aria-label="Agent & account" />
      </div>
      <div className="min-w-0 pr-[37px]">
        <ModelField {...part} factoryModel={factoryModel} aria-label="Model" />
      </div>
      <div className="min-w-0 pr-[88px]">
        <EffortField {...part} factoryEffort={factoryEffort} aria-label="Effort" />
      </div>
      <button type="button" aria-label={`Remove ${memberName(texts, fleet.state.accounts)}`} disabled={disabled} onClick={onRemove} className={`-ml-2 size-[33px] rounded-md p-2 text-(--set-muted) hover:text-(--set-text) disabled:opacity-50 ${focusRing}`}>
        <TrashIcon />
      </button>
      {note && <p className="col-span-3 col-start-2 mt-2.5 text-[13px] leading-[18px] text-(--set-warn)">{note}</p>}
      {problem && <Alert className="col-span-3 col-start-2 mt-2.5">{problem}</Alert>}
    </li>
  );
}

function NarrowRow({ at, fleet, texts, disabled, onOpen }: { at: number; fleet: Fleet; texts: MemberTexts; disabled: boolean; onOpen: () => void }) {
  const name = memberName(texts, fleet.state.accounts);
  const factory = texts.provider === "claude" && !texts.effort;
  const effort = texts.effort || (factory ? fleet.factoryEffort : undefined);
  return (
    <li aria-label={`Member ${ordinal(at)}`}>
      <button type="button" aria-label={`Edit ${name}`} disabled={disabled} onClick={onOpen} className={`flex min-h-[69px] w-full items-center pl-3 text-left disabled:opacity-50 ${focusRing} focus-visible:-outline-offset-2`}>
        <span className="mr-2.5 flex size-[30px] shrink-0 items-center justify-center rounded-lg bg-(--set-raised) font-mono text-[12px] text-(--set-text)">{ordinal(at)}</span>
        <span className={`flex min-h-[69px] min-w-0 flex-1 items-center gap-1.5 pr-[13px] pb-[17px] ${at > 0 ? "border-t border-(--set-border) pt-[11px]" : "pt-3"}`}>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[15px] leading-[18px] text-(--set-text)">{name}</span>
            <span className="mt-[7px] block truncate text-[12.5px] leading-[15px] text-(--set-muted)">{[factory ? "Factory effort" : "Effort", effort ?? (factory ? undefined : "none")].filter(Boolean).join(" · ")}</span>
          </span>
          <span className="mt-px max-w-[45%] self-start truncate text-[14px] leading-[17px] text-(--set-accent-text)">{texts.model || fleet.factoryModel || "Factory"}</span>
          <ChevronRightIcon className="mt-[5px] shrink-0 text-(--set-muted)" />
        </span>
      </button>
    </li>
  );
}

function Example() {
  return (
    <section aria-label="Example vote" data-testid="example-vote" className={`relative mt-8 grid grid-cols-[minmax(0,666fr)_minmax(0,434fr)] rounded-[10px] ${card}`}>
      <div className="min-w-0 px-[22px] pt-[18px] pb-6">
        <p className="text-[13px] leading-4 font-semibold text-(--set-muted)">Example vote</p>
        <p className="mt-4 text-[18px] leading-[22px] font-semibold text-(--set-text)">{QUESTION}</p>
        <p className={`mt-3 leading-4 ${small}`}>Director · TC Supplier Portal v2 · #2384</p>
        <ul className="mt-[26px] flex gap-4">
          {[0, 1, 2].map((at) => (
            <li key={at} className="flex h-10 w-[166px] min-w-0 items-center gap-[7px] rounded-[7px] bg-(--set-raised) px-3">
              <span className={`flex-1 truncate ${small}`}>Member {ordinal(at)}</span>
              <CheckIcon size={16} className="shrink-0 text-(--set-accent-text)" />
              <span className="-mt-0.5 min-w-6 text-[13px] leading-4 font-semibold text-(--set-accent-text)">Yes</span>
            </li>
          ))}
        </ul>
      </div>
      <div className="my-5 min-w-0 border-l border-(--set-border) pr-[22px] pl-[33px]">
        <p className="-mt-0.5 text-[13px] leading-4 font-semibold text-(--set-muted)">Council decision</p>
        <p className="mt-4 text-[19px] leading-[23px] font-semibold text-(--set-text)">{DECISION}</p>
        <p className={`mt-[11px] leading-4 ${small}`}>{REASON}</p>
        <div className="mt-[37px] flex items-center gap-[26px]">
          <span aria-hidden="true" className="flex h-3 min-w-0 max-w-[233px] flex-1 gap-1">
            {[0, 1, 2].map((at) => (
              <span key={at} className="flex-1 rounded-[3px] bg-(--set-accent)" />
            ))}
          </span>
          <span className="text-[13px] font-semibold whitespace-nowrap text-(--set-text)">3 yes · 0 no</span>
        </div>
      </div>
    </section>
  );
}

function NarrowExample() {
  const stage = "relative pl-[34px] before:absolute before:top-1 before:left-1 before:size-3 before:rounded-full before:bg-(--set-accent)";
  const outcome = "text-[15px] leading-[18px] font-semibold text-(--set-text)";
  const detail = "mt-1.5 text-[12.5px] leading-[15px] text-(--set-muted)";
  return (
    <section aria-label="Example vote" data-testid="example-vote" className="mt-6">
      <h2 className={narrowHeading}>Example vote</h2>
      <p className="mt-[13px] ml-0.5 max-w-[352px] text-[14px] leading-[19px] text-(--set-muted)">{QUESTION}</p>
      <div className={`mt-[13px] rounded-xl px-4 pt-3.5 pb-5 ${card}`}>
        <p className="text-[13px] leading-4 font-semibold text-(--set-muted)">Director / #2384</p>
        <div className={`mt-3.5 after:absolute after:top-2.5 after:left-[9px] after:h-[65px] after:w-0.5 after:bg-(--set-border) ${stage} before:z-10`}>
          <p className={outcome}>3 yes · 0 no</p>
          <p className={detail}>All three members voted independently.</p>
        </div>
        <div className={`mt-[26px] ${stage}`}>
          <p className={outcome}>{DECISION}</p>
          <p className={detail}>{REASON}</p>
        </div>
      </div>
    </section>
  );
}

function outcomeOf(asked: CouncilQuestion): { decision: string; detail: string } {
  const { choices, votes, decided } = asked;
  if (decided !== undefined) return { decision: choices[decided - 1] ?? choiceOf(choices, decided), detail: `All ${votes.length} members chose it.` };
  if (asked.state === "asked") return { decision: "No decision yet", detail: "The members are voting." };
  return { decision: "No decision", detail: asked.state === "refused" || asked.state === "unknown" ? asked.reason : "A newer Foundry wrote the result." };
}

function Newest({ asked, narrow = false }: { asked: CouncilQuestion; narrow?: boolean }) {
  const { question, choices, votes, project_name, issue } = asked;
  const { decision, detail } = outcomeOf(asked);
  const label = "text-[13px] leading-4 font-semibold text-(--set-muted)";
  return (
    <section aria-label="Newest decision" data-testid="newest-decision" className={`${narrow ? "mt-6 rounded-xl" : "mt-8 grid grid-cols-[minmax(0,666fr)_minmax(0,434fr)] rounded-[10px]"} ${card}`}>
      <div className={narrow ? "px-4 pt-3.5 pb-4" : "min-w-0 px-[22px] pt-[18px] pb-6"}>
        <p className={label}>Newest decision</p>
        <p className={`mt-4 font-semibold break-words text-(--set-text) ${narrow ? "text-[15px] leading-[20px]" : "text-[18px] leading-[22px]"}`}>{question}</p>
        <p className={`mt-3 leading-4 break-words ${small}`}>{["Director", project_name, issue !== undefined && issueShown(issue)].filter(Boolean).join(" · ")}</p>
        {votes.length > 0 && (
          <ul aria-label="Votes" className="mt-5 flex flex-col gap-2">
            {votes.map((vote) => (
              <li key={vote.member} className="rounded-[7px] bg-(--set-raised) px-3 py-2.5">
                <p className="flex flex-wrap gap-x-3 gap-y-1">
                  <span className={small}>{vote.member}</span>
                  <span className={`min-w-0 break-words ${small}`}>{voterOf(vote)}</span>
                  <span className="min-w-0 text-[13px] font-semibold break-words text-(--set-accent-text)">{choiceOf(choices, vote.choice)}</span>
                </p>
                <p className={`mt-1 break-words ${small}`}>{vote.why}</p>
              </li>
            ))}
          </ul>
        )}
      </div>
      <div className={narrow ? "mx-4 border-t border-(--set-border) py-4" : "my-5 min-w-0 border-l border-(--set-border) pr-[22px] pl-[33px]"}>
        <p className={label}>Council decision</p>
        <p className={`mt-3 font-semibold break-words text-(--set-text) ${narrow ? "text-[15px] leading-[20px]" : "text-[19px] leading-[23px]"}`}>{decision}</p>
        <p className={`mt-[11px] break-words ${small}`}>{detail}</p>
      </div>
    </section>
  );
}

function Notice({ name, className }: { name: string; className: string }) {
  return (
    <div role="status" data-testid="member-saved" className={`flex min-h-[74px] items-center gap-[15px] rounded-[10px] px-[22px] py-4 ${card} ${className}`}>
      <CheckCircleIcon size={19} className="shrink-0 text-(--set-ok)" />
      <p className="min-w-0 text-[14px] font-medium break-words text-(--set-text)">{name} will vote on the next question sent to Council.</p>
    </div>
  );
}

interface Draft {
  base: string;
  texts: MemberTexts;
}

interface Open {
  at?: number;
  members: CouncilSeat[];
}

export function CouncilMembers({ fleet, saved, access, onSaved, children }: { fleet: Fleet; saved: CouncilSettings; access: Access; onSaved: (settings: CouncilSettings) => void; children: ReactNode }) {
  const { state } = fleet;
  const members = saved.members ?? [];
  const root = useRef<HTMLDivElement>(null);
  const narrow = (useWidth(root) ?? NARROW) < NARROW;
  const [open, setOpen] = useState<Open>();
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<string>();
  const [problem, setProblem] = useState<{ at?: number; list: string; message: string }>();
  const [drafts, setDrafts] = useState<Record<number, Draft | undefined>>({});
  const checked = useQuery({
    queryKey: ["council-members", state.settings.seq, members, readinessFacts(state)],
    queryFn: async () => (await get("/api/council/members")) as Checked,
    retry: false,
    placeholderData: (previous) => previous,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, true),
  });
  const newest = checked.data?.newest;
  const list = JSON.stringify(members);
  const ready = checked.isSuccess && !checked.data.missing;
  const readiness = checked.isError ? "Foundry could not check the members." : checked.isSuccess ? (checked.data.missing ?? QUESTIONS) : "Checking the members…";
  const providers = [...new Set(members.map((m) => memberTexts(m).provider))];
  const held = members.map((member, at) => {
    const draft = drafts[at];
    return draft && draft.base === JSON.stringify(member) ? draft.texts : memberTexts(member);
  });
  const locked = !access.editable || pending;

  const draftOn = (at: number, draft: Draft | undefined) => setDrafts((old) => ({ ...old, [at]: draft }));

  const store = async (next: CouncilSeat[], at: number | undefined) => {
    setPending(true);
    setProblem(undefined);
    try {
      onSaved(await saveCouncil({ members: next }));
      return true;
    } catch (error) {
      setProblem({ at, list, message: reason(error) });
      return false;
    } finally {
      setPending(false);
    }
  };

  const put = async (texts: MemberTexts, at: number | undefined) => {
    const all = members.map(kept);
    const next: CouncilSeat[] = at === undefined ? [...all, memberSent(texts)] : all.map((member, i) => (i === at ? memberSent(texts) : member));
    const stored = await store(next, at);
    if (at !== undefined) draftOn(at, undefined);
    if (!stored) return false;
    setNotice(memberName(texts, state.accounts));
    return true;
  };

  const remove = async (at: number) => {
    const next = members.filter((_, i) => i !== at).map(kept);
    if (!(await store(next, at))) return false;
    setDrafts((old) => Object.fromEntries(Object.entries(old).flatMap(([key, draft]) => (Number(key) === at ? [] : [[Number(key) > at ? Number(key) - 1 : Number(key), draft]]))));
    setNotice(undefined);
    return true;
  };

  const edit = (at: number, texts: MemberTexts) => {
    setProblem(undefined);
    const same = JSON.stringify(texts) === JSON.stringify(memberTexts(members[at]!));
    draftOn(at, same ? undefined : { base: JSON.stringify(members[at]), texts });
    if (!same && !memberMissing(texts)) void put(texts, at);
  };

  const show = (next: Open | undefined) => {
    setProblem(undefined);
    setOpen(next);
  };

  const opened = open?.at;
  const editing = opened === undefined ? undefined : open?.members[opened];
  const inDialog = async (act: () => Promise<boolean>) => {
    if (JSON.stringify(open?.members) !== list) {
      const mine = opened === undefined || JSON.stringify(members[opened]) === JSON.stringify(editing);
      return setProblem({ at: opened, list, message: mine ? LIST_MOVED : MEMBER_MOVED });
    }
    if (await act()) show(undefined);
  };

  const locking = <LockedReason reason={access.editable ? undefined : access.reason} className="mt-3" />;
  const accountsLink = { to: "/settings/$category", params: { category: "accounts" } } as const;
  const empty = <p className={`px-[22px] py-7 ${small}`}>No voting members yet.</p>;
  const fleetGate = saved.gate ?? "off";
  const off = fleetGate === "off";
  const differing = state.settings.projects.flatMap(({ id, name }) => {
    const own = state.settings.project_factory?.[id]?.council_gate;
    return own && own !== fleetGate ? [`On ${name} it ${gateWords(own)}.`] : [];
  });
  const byDefault = differing.length > 0 ? " by default" : "";

  const wide = () => (
    <>
      <section aria-labelledby="council-readiness" className={`mt-[29px] flex min-h-[84px] items-start gap-4 rounded-[10px] bg-(--set-raised) py-4 pr-6 pl-[21px] ${outlined}`}>
        <VoteIcon className="mt-3 shrink-0 text-(--set-accent-text)" />
        <div className="min-w-0 flex-1">
          <h2 id="council-readiness" className="text-[16px] leading-[normal] font-semibold break-words text-(--set-text)">
            {readiness}
          </h2>
          <p className={`mt-2 leading-4 ${small}`}>
            {plural(members.length, "voting member")} · {plural(providers.length, "provider")}
          </p>
        </div>
        <Link {...accountsLink} className={`mt-[17px] flex shrink-0 items-center gap-3.5 leading-4 ${accentLink}`}>
          <span className="min-w-[138px]">Connected accounts</span>
          <ArrowUpRightIcon size={16} />
        </Link>
      </section>
      <h2 className={`mt-[39px] ${heading}`}>Voting members</h2>
      <p className={`mt-[9px] leading-4 ${small}`}>Every member receives the same question and context.</p>
      <div data-testid="voting-roster" className={`mt-5 overflow-hidden rounded-[10px] pb-px ${card}`}>
        <div aria-hidden="true" className={`${columns} h-[45px] items-center pt-px bg-(--set-raised) text-[12px] font-semibold text-(--set-muted)`}>
          <span className="pl-5">Member</span>
          <span>Agent & account</span>
          <span>Model</span>
          <span>Effort</span>
        </div>
        <ul aria-label="Voting members">
          {held.map((texts, at) => (
            <MemberRow
              key={at}
              at={at}
              fleet={fleet}
              texts={texts}
              disabled={locked}
              note={memberMissing(texts)}
              problem={!open && problem?.at === at && problem.list === list ? problem.message : undefined}
              onChange={(next) => edit(at, next)}
              onRemove={() => void remove(at)}
            />
          ))}
        </ul>
        {members.length === 0 && empty}
      </div>
      {locking}
      {notice ? <Notice name={notice} className="mt-7" /> : newest ? <Newest asked={newest} /> : <Example />}
      <section aria-label="Council Review Gate" className={`${notice ? "mt-[30px]" : "mt-[39px]"} flex min-h-[90px] items-start gap-[18px] rounded-[10px] bg-(--set-raised) px-5 pt-[18px] pb-5 ${outlined}`}>
        <ShieldIcon className="mt-3.5 shrink-0 text-(--set-muted)" />
        <div className="min-w-0">
          <p className="text-[15px] leading-[18px] font-semibold text-(--set-text)">
            Council Review Gate {gateWords(fleetGate)}
            {byDefault}
          </p>
          <p className={`mt-2.5 leading-4 break-words ${small}`}>{[...differing, off && "Enable shadow reviews alongside Review Gate.", ready && VOTES].filter(Boolean).join(" ")}</p>
        </div>
      </section>
    </>
  );

  const slim = () => (
    <>
      <section aria-labelledby="council-readiness" className={`overflow-hidden rounded-[13px] px-4 pt-[15px] pb-[11px] ${card}`}>
        <h2 id="council-readiness" className="text-[13px] leading-4 font-normal break-words text-(--set-muted)">
          {readiness}
        </h2>
        <p className="mt-2 text-[22px] leading-[27px] text-(--set-text)">
          {plural(members.length, "member")} · {plural(providers.length, "provider")}
        </p>
        <p className="mt-[7px] text-[13px] leading-[17px] text-(--set-muted)">Each member votes on the same question.</p>
        {members.length > 0 && (
          <div aria-hidden="true" className="mt-[13px] flex gap-[3px]">
            {held.map((texts, at) => (
              <span key={at} className={`h-1.5 flex-1 rounded-[3px] ${providerBar[texts.provider] ?? "bg-(--set-dim)"}`} />
            ))}
          </div>
        )}
      </section>
      <div className="mt-[26px] flex items-baseline justify-between">
        <h2 className={narrowHeading}>Voting members</h2>
        <Link {...accountsLink} className={accentLink}>
          Accounts →
        </Link>
      </div>
      <div data-testid="voting-roster" className={`mt-[13px] overflow-hidden rounded-xl ${card}`}>
        <ul aria-label="Voting members">
          {held.map((texts, at) => (
            <NarrowRow key={at} at={at} fleet={fleet} texts={texts} disabled={locked} onOpen={() => show({ at, members })} />
          ))}
        </ul>
        {members.length === 0 && empty}
      </div>
      <button type="button" disabled={locked} onClick={() => show({ members })} className={`mt-3 flex h-[46px] w-full items-center justify-center gap-1.5 rounded-[9px] bg-(--set-accent) text-[14px] font-semibold text-(--set-on-accent) disabled:opacity-50 ${focusRing}`}>
        <PlusIcon />
        Add member
      </button>
      {locking}
      {notice ? <Notice name={notice} className="mt-7" /> : newest ? <Newest asked={newest} narrow /> : <NarrowExample />}
      <section aria-label="Council Review Gate" className="mt-[26px]">
        <h2 className={narrowHeading}>Shadow review</h2>
        <div className={`mt-[13px] flex gap-3 rounded-xl px-4 pt-3 pb-[17px] ${card}`}>
          <div className="min-w-0 flex-1">
            <p className="text-[15px] leading-[18px] text-(--set-text)">Council Review Gate</p>
            <p className="mt-[7px] text-[12.5px] leading-[15px] text-(--set-muted)">{differing.join(" ") || "Optional feedback alongside Review Gate."}</p>
          </div>
          <span className="shrink-0 text-[14px] text-(--set-accent-text)">
            {off ? "Off" : fleetGate === "decides" ? "Decides" : "Advises"}
            {byDefault}
          </span>
        </div>
      </section>
    </>
  );

  return (
    <div ref={root}>
      <Page
        title="Council"
        intro={narrow ? undefined : "Members vote independently on each question sent to Council. The decision goes back to whoever asked."}
        action={
          narrow ? undefined : (
            <button type="button" disabled={locked} onClick={() => show({ members })} className={`${pageAction} pt-px`}>
              <PlusIcon />
              Add member
            </button>
          )
        }
      >
        <div className={narrow ? "-mt-2" : "-mt-6"}>{narrow ? slim() : wide()}</div>
        <section aria-labelledby="council-seats" aria-describedby="council-seats-words" className="mt-12">
          <h2 id="council-seats" className={heading}>
            Review seats
          </h2>
          <p id="council-seats-words" className="mt-1.5 mb-5 text-[13px] leading-[18px] text-(--set-muted)">
            {SEATS}
          </p>
          {children}
        </section>
      </Page>
      {open && (
        <MemberDialog
          key={opened ?? "new"}
          fleet={fleet}
          member={editing}
          pending={pending}
          problem={problem?.message}
          onEdit={() => setProblem(undefined)}
          onClose={() => show(undefined)}
          onSubmit={(texts) => void inDialog(() => put(texts, opened))}
          onRemove={() => void inDialog(async () => opened !== undefined && (await remove(opened)))}
        />
      )}
    </div>
  );
}
