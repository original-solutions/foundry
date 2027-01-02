import { useQueries, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState, type FC } from "react";
import { PlusIcon } from "./accountIcons";
import { focusRing, outlined } from "./AccountDialog";
import { ApiError } from "./api";
import { useReadiness } from "./councilReadiness";
import { BranchIcon, GateOffIcon, GateOnIcon, LockIcon, OneProviderIcon, ProvidersIcon } from "./councilIcons";
import { saveCouncil, saveDecides, type CouncilBody, type LensSent } from "./councilSave";
import { fillButton, FlowSide, GateNotice, GatePicker, GateSaved, HowReviewsWork, LensLibrary, narrowButton, outlineButton, seatColumns, SeatNarrowRow, SeatTableRow, type SeatView } from "./gateParts";
import { DecidesDialog } from "./DecidesDialog";
import { allSeats, backToClaude, diversityOf, draftsOf, inWords, isBuiltIn, seatChanges, seatMissing, seatsNow, seatsSent, type SeatDraft } from "./gateSeats";
import type { FactoryConfig } from "./generated/rest";
import type { CouncilGate, CouncilLens, CouncilSettings } from "./generated/wire";
import { plural } from "./labels";
import { useLanding } from "./landing";
import { LensDialog } from "./LensDialog";
import { useWidth } from "./media";
import { accentLink, Alert, card, gateWords, heading, narrowHeading, providerBar, small, type Fleet } from "./memberParts";
import { factoryConfigQuery, useFactoryConfig } from "./ProjectFactoryConfig";
import { useLeaveGuard } from "./ReviewBar";
import { newSeat, SeatDialog } from "./SeatDialog";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { allLenses, councilLenses, councilSeats, seatLabels, spotOn, type Lens, type SeatRow } from "./settingSpots";
import { LockedReason } from "./SettingsFactory";
import { Page, pageAction, type PageProps } from "./SettingsRow";
import { useCouncil } from "./useCouncil";
import { ChevronRightIcon } from "./workflowIcons";

const NARROW = 700;
const DIAGRAM = 1040;
const NOT_SAVED = "The council settings were not saved.";
const SEATS_MOVED = "The seats changed since you opened this. Close it and check the list.";
const LENS_MOVED = "This lens changed elsewhere. Close this and open it again.";
const MEMBERS_STAY = "Council cannot answer questions. This gate stays on until you turn it off.";
const SEATS_STAY = "No machine can run these seats, so no review can start.";
const SETUP = "Council needs voting members before you can enable this gate. Setting up Council leaves the gate off.";
const START = "Enable this gate to use the three starting lenses below, with one seat each. You can add or remove lenses and seats.";
const RUN = "Enable this gate to run the seats below alongside Review Gate. You can add or remove lenses and seats.";

const councilPage = { to: "/settings/$category", params: { category: "council" } } as const;
const projectsPage = { to: "/settings/$category", params: { category: "projects" } } as const;

interface SeatSpot {
  at?: number;
  seat: SeatDraft;
  list: string;
}

type Open = ({ kind: "seat" } & SeatSpot) | { kind: "lens"; lens?: Lens; back?: SeatSpot };

interface Draft {
  base: SeatRow[];
  seats: SeatDraft[];
  seen?: string;
}

const stored = (rows: SeatRow[]) => JSON.stringify(rows.map(({ lens, seat }) => [lens, seat]));

const overridesDecides = (file: FactoryConfig | undefined) => !!file && file.review !== "council" && (!!file.review_set || file.review === "off");

function Unseated({ project, name, decides, lenses }: { project: string; name: string; decides: boolean; lenses: string[] }) {
  const { data } = useFactoryConfig(project);
  if (!data || (data.review !== "council" && (!decides || overridesDecides(data)))) return null;
  return lenses.map((lens) => (
    <GateNotice key={lens} tone="warn" title={`No seat checks ${lens.toLowerCase()}. ${name} can merge without it.`} className="mt-3 items-center" />
  ));
}

interface GatePageProps {
  fleet: Fleet;
  saved: CouncilSettings;
  access: Access;
  onSaved: (settings: CouncilSettings) => void;
}

export function CouncilGatePage({ fleet, saved, access, onSaved }: GatePageProps) {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const addSeat = useRef<HTMLButtonElement>(null);
  const { state } = fleet;
  const width = useWidth(root) ?? NARROW;
  const narrow = width < NARROW;
  const diagram = width >= DIAGRAM;
  const rows = councilSeats(saved);
  const members = saved.members ?? [];
  const gate: CouncilGate = saved.gate ?? "off";
  const on = gate !== "off";

  const choseDecides = state.settings.projects.filter((project) => state.settings.project_factory?.[project.id]?.council_gate === "decides");
  const files = useQueries({ queries: choseDecides.map((project) => factoryConfigQuery(project.id)) });
  const deciding = choseDecides.filter((_, at) => !overridesDecides(files[at]?.data));
  const running = on || deciding.length > 0;
  const queries = useQueryClient();

  const [draft, setDraft] = useState<Draft>();
  const [asking, setAsking] = useState(false);
  const [open, setOpen] = useState<Open>();
  const [pending, setPending] = useState(false);
  const [asked, setAsked] = useState(false);
  const [done, setDone] = useState<string>();
  const [problem, setProblem] = useState<{ at?: number; on: "gate" | "seats" | "lens" | "seat"; message: string }>();

  const base = draft?.base ?? rows;
  const seats = draft?.seats ?? draftsOf(rows);
  const storedSeat = ({ from }: SeatDraft) => (from === undefined ? undefined : base[from]?.seat);
  const changes = seatChanges(seats, base, saved.lenses, state.accounts);
  const dirty = changes.length > 0;
  const list = JSON.stringify([stored(base), seats]);
  const moved = draft !== undefined && stored(base) !== stored(rows);
  const unread = moved && draft.seen !== stored(rows);
  const locked = pending || !access.editable;
  useLeaveGuard(dirty);
  useLanding(root, "council-gate", spotOn("council-gate"));

  const voting = useReadiness("members", state, members);
  const seated = useReadiness("seats", state, saved.seats ?? [saved.correctness, saved.shipping_risk, saved.intent]);
  const unable = members.length === 0 || voting.state === "missing";
  const canTurnOn = !unable && voting.state === "ready" && seated.state === "ready";

  const store = async (body: CouncilBody, where: "gate" | "seats" | "lens"): Promise<CouncilSettings | undefined> => {
    setPending(true);
    setProblem(undefined);
    try {
      const settings = await saveCouncil(body);
      onSaved(settings);
      return settings;
    } catch (error) {
      const at = error instanceof ApiError ? /^seats_(\d+)(_|$)/.exec(error.field ?? "") : null;
      setProblem({ on: where, message: error instanceof Error && error.message ? error.message : NOT_SAVED, ...(at && { at: Number(at[1]) }) });
      return undefined;
    } finally {
      setPending(false);
    }
  };

  const put = (next: SeatDraft[]) => {
    setProblem(undefined);
    setDone(undefined);
    setAsked(false);
    setDraft(seatChanges(next, base, saved.lenses, state.accounts).length > 0 ? { ...draft, base, seats: next } : undefined);
  };

  const look = () => setDraft(draft && { ...draft, seen: stored(rows) });

  const save = async () => {
    if (unread) return look();
    setAsked(true);
    if (seats.some(({ texts }) => seatMissing(texts))) return;
    if (!(await store({ seats: seatsSent(seats, base) }, "seats"))) return;
    setDraft(undefined);
    setAsked(false);
    setDone(on ? `Shadow review settings saved. ${allSeats(seats.length)} will review the next pull request.` : "Shadow review settings saved. The seats review once the gate is on.");
  };

  const discard = () => {
    setDraft(undefined);
    setAsked(false);
    setProblem(undefined);
  };

  const pick = (next: CouncilGate) => {
    if (next === gate || locked || (next !== "off" && !canTurnOn)) return;
    setDone(undefined);
    setProblem(undefined);
    if (next === "decides") setAsking(true);
    else void store({ gate: next }, "gate");
  };

  const decide = async (projects: string[]) => {
    await saveDecides(projects);
    setAsking(false);
    void queries.invalidateQueries({ queryKey: ["factory-config"] });
  };

  const remove = (at: number) => {
    put(seats.filter((_, i) => i !== at));
    setOpen(undefined);
    requestAnimationFrame(() => addSeat.current?.focus());
  };

  const show = (next: Open | undefined) => {
    setProblem(undefined);
    setOpen(next);
  };
  const addASeat = () => show({ kind: "seat", seat: newSeat(fleet), list });
  const addALens = () => show({ kind: "lens" });

  const inSeat = ({ list: opened }: SeatSpot, act: () => void) => (opened === list ? act() : setProblem({ on: "seat", message: SEATS_MOVED }));
  const inLens = ({ lens, label, help }: Lens, act: () => void) => {
    const now = saved.lenses?.find((l) => l.id === lens);
    if (now?.name === label && now.question === help) act();
    else setProblem({ on: "lens", message: LENS_MOVED });
  };

  const apply = (at: number | undefined, seat: SeatDraft) => {
    put(at === undefined ? [...seats, seat] : seats.map((s, i) => (i === at ? seat : s)));
    setOpen(undefined);
  };

  const putLens = async (next: LensSent[], back?: SeatSpot) => {
    const before = new Set((saved.lenses ?? []).map((l) => l.id));
    const settings = await store({ lenses: next }, "lens");
    if (!settings) return;
    setDone(undefined);
    const fresh = settings.lenses?.find((l) => !before.has(l.id));
    setOpen(back && { kind: "seat", ...back, seat: fresh ? { ...back.seat, lens: fresh.id as CouncilLens } : back.seat });
  };

  const labels = seatLabels(
    seats.map((s) => s.lens),
    saved.lenses,
  );
  const views: SeatView[] = seats.map((seat, at) => ({
    at,
    id: seat.from === undefined ? undefined : base[seat.from]?.id,
    label: labels[at]!,
    draft: seat,
    added: seat.from === undefined,
    missing: (asked && seatMissing(seat.texts)) || undefined,
    problem: problem?.at === at ? problem.message : undefined,
  }));
  const general = problem && problem.on !== "lens" && problem.on !== "seat" && (problem.at === undefined || problem.at >= seats.length) ? problem : undefined;

  const storedCount = (lens: CouncilLens) => rows.filter((row) => row.lens === lens).length;
  const diversity = diversityOf(seats, saved.lenses);
  const starting = !saved.lenses?.length && rows.length === councilLenses.length && councilLenses.every(({ lens }) => storedCount(lens) === 1);
  const unseated = councilLenses.filter(({ lens }) => storedCount(lens) === 0).map((l) => l.label);
  const merging = unseated.length === 0 ? [] : state.settings.projects.filter(({ id: project }) => state.settings.project_factory?.[project]?.merge_queue === "auto");
  const differing = state.settings.projects.flatMap(({ id: project, name }) => {
    const own = state.settings.project_factory?.[project]?.council_gate;
    return own && own !== gate && own !== "decides" ? [`On ${name} it ${gateWords(own)}.`] : [];
  });

  const missing = `${id}-missing`;
  const notices = (
    <div id={missing}>
      {deciding.length > 0 && (
        <section aria-labelledby={`${id}-only`} className={`mt-3 flex items-start rounded-[10px] bg-(--set-raised) py-[18px] pr-[26px] pl-5 max-md:px-4 ${outlined}`}>
          <GateOnIcon className="mt-3.5 shrink-0 text-(--set-accent-text)" />
          <div className="ml-[15px] min-w-0 flex-1">
            <h2 id={`${id}-only`} className="text-[16px] leading-[19px] font-semibold text-(--set-text)">
              Council is the only gate
            </h2>
            <p className={`mt-[9px] leading-[18px] ${small}`}>Review Gate does not run. A Council finding sends the pull request back.</p>
            <p className={`mt-1 leading-[18px] break-words ${small}`}>
              On {inWords(deciding.map((project) => project.name))}.{" "}
              <Link {...projectsPage} className={`rounded-sm ${accentLink} ${focusRing}`}>
                Change in Projects
              </Link>
            </p>
          </div>
        </section>
      )}
      {voting.state === "missing" && members.length > 0 && (
        <GateNotice tone="warn" title={running ? MEMBERS_STAY : voting.title} className="mt-3">
          {voting.detail}
        </GateNotice>
      )}
      {running && members.length === 0 && (
        <GateNotice tone="warn" title={MEMBERS_STAY} className="mt-3">
          Council has no voting members.
        </GateNotice>
      )}
      {seated.state === "missing" && (
        <GateNotice tone="warn" title={running ? SEATS_STAY : seated.title} className="mt-3">
          {seated.detail}
        </GateNotice>
      )}
      {[voting, seated].map((check) => check.state === "failed" && (
        <Alert key={check.title} className="mt-3">
          {check.title}
        </Alert>
      ))}
      {merging.map((project) => (
        <Unseated key={project.id} project={project.id} name={project.name} decides={deciding.includes(project)} lenses={unseated} />
      ))}
      {general?.on === "gate" && <Alert className="mt-3">{general.message}</Alert>}
      {differing.length > 0 && (
        <p className={`mt-3 leading-[18px] break-words ${small}`}>
          {differing.join(" ")}{" "}
          <Link {...projectsPage} className={`rounded-sm ${accentLink} ${focusRing}`}>
            Projects
          </Link>
        </p>
      )}
      <LockedReason reason={access.editable ? undefined : access.reason} className="mt-3" />
    </div>
  );

  const power = <GatePicker gate={gate} disabled={locked} canTurnOn={canTurnOn} describedBy={missing} onPick={pick} />;
  const shadowText = gate === "decides" ? "Council decides whether a pull request passes." : "Council reviews alongside Review Gate. Its findings never block a pull request.";
  const finalWord = deciding.length > 0 ? `Council makes the final decision on ${inWords(deciding.map((project) => project.name))}. Review Gate makes it elsewhere.` : gate === "decides" ? "Council makes the final decision." : "Review Gate makes the final decision.";
  const shadowTitle = gate === "decides" ? "Council review" : "Shadow review";

  const availability = on ? (
    <section aria-label="Shadow review" className={`mt-[31px] flex min-h-[88px] items-start rounded-[10px] bg-(--set-raised) pr-[26px] pl-5 ${outlined}`}>
      <GateOnIcon className="mt-8 shrink-0 text-(--set-accent-text)" />
      <div className="mt-[18px] mb-5 ml-[15px] min-w-0 flex-1">
        <h2 className="text-[16px] leading-[19px] font-semibold text-(--set-text)">{shadowTitle}</h2>
        <p className={`mt-[9px] leading-4 ${small}`}>{shadowText}</p>
      </div>
      <div className="mt-[27px] ml-4 flex shrink-0">{power}</div>
    </section>
  ) : (
    <section aria-labelledby={`${id}-state`} className={`mt-[31px] flex min-h-[109px] items-start rounded-[10px] bg-(--set-raised) pr-[26px] pl-[22px] ${outlined}`}>
      {unable ? <LockIcon className="mt-10 shrink-0 text-(--set-muted)" /> : <GateOffIcon className="mt-10 shrink-0 text-(--set-accent-text)" />}
      <div className="mt-6 mb-5 ml-5 min-w-0 flex-1">
        <h2 id={`${id}-state`} className="text-[17px] leading-[21px] font-semibold text-(--set-text)">
          {unable ? "Set up Council first" : voting.state === "ready" ? "Council is ready" : voting.state === "failed" ? "Council could not be checked" : "Checking Council…"}
        </h2>
        <p className={`mt-3 leading-4 ${small}`}>{unable ? SETUP : starting ? START : RUN}</p>
      </div>
      {unable ? (
        <Link {...councilPage} className={`mt-9 -mr-px h-[35px] w-[148px] shrink-0 ${fillButton}`}>
          Set up Council
        </Link>
      ) : (
        <div className="mt-[37px] ml-4 flex shrink-0">{power}</div>
      )}
    </section>
  );

  const narrowAvailability = (
    <>
      <section aria-label="Shadow review" className={`flex min-h-[69px] flex-wrap items-start gap-3 rounded-xl px-4 pt-3 pb-[17px] ${card}`}>
        <div className="min-w-[180px] flex-1">
          <p className="text-[15px] leading-[18px] text-(--set-text)">{shadowTitle}</p>
          <p className="mt-[7px] text-[12.5px] leading-[15px] text-(--set-muted)">{gate === "decides" ? shadowText : on ? "Findings never block a PR." : unable ? "Set up Council to enable review." : voting.state === "ready" ? "Council is ready for review." : voting.title}</p>
        </div>
        <div className="mt-1 flex">{power}</div>
      </section>
      <p className="mt-3 ml-0.5 text-[13px] leading-[18px] text-(--set-muted)">Each seat reviews the PR independently. {finalWord}</p>
      {!on && unable && (
        <Link {...councilPage} className={`mt-3.5 ${fillButton} ${narrowButton}`}>
          Set up Council
        </Link>
      )}
    </>
  );

  const headerButtons = (
    <>
      <button type="button" disabled={locked} onClick={addALens} className={`flex h-[30px] items-center gap-1.5 rounded-md bg-(--set-card) px-[11px] text-[12px] font-semibold whitespace-nowrap text-(--set-text) hover:bg-(--set-raised) disabled:opacity-50 ${outlined} ${focusRing}`}>
        <PlusIcon />
        <span className="mt-0.5">Add lens</span>
      </button>
      <button ref={addSeat} type="button" disabled={locked} onClick={addASeat} className={`${pageAction} ${focusRing}`}>
        <PlusIcon />
        <span className="mt-0.5">Add seat</span>
      </button>
    </>
  );

  const diversityNotice = (className: string) =>
    diversity && (
      <GateNotice tone={diversity.one ? "warn" : "accent"} icon={diversity.one ? <OneProviderIcon /> : <ProvidersIcon />} title={diversity.title} className={className}>
        {diversity.text}
      </GateNotice>
    );

  const warnings = (
    <>
      {moved && (
        <div role="status" className="mt-3 text-[13px] leading-[18px] text-(--set-warn)">
          <p>
            The list of seats changed elsewhere since you edited it. It is now {inWords(seatLabels(rows.map((row) => row.lens), saved.lenses))}. {unread ? "Look again before you save over it; Discard shows it." : "Save replaces it with this one; Discard shows it."}
          </p>
          {seatsNow(base, rows, saved.lenses, state.accounts).map((line) => (
            <p key={line} className="mt-1">
              {line}
            </p>
          ))}
        </div>
      )}
      {general?.on === "seats" && <Alert className="mt-3">{general.message}</Alert>}
    </>
  );

  const bar = dirty && (
    <section aria-label="Pending changes" className={`mt-8 flex min-h-[77px] items-start rounded-[10px] bg-(--set-raised) pr-[21px] pl-[21px] max-md:flex-col max-md:px-4 max-md:pb-4 ${outlined}`}>
      {!narrow && <BranchIcon className="mt-[29px] shrink-0 text-(--set-accent-text)" />}
      <div className={`mt-4 mb-4 min-w-0 flex-1 ${narrow ? "" : "ml-[15px]"}`}>
        <p className="text-[14px] leading-[17px] font-semibold text-(--set-text)">{plural(changes.length, "pending change")}</p>
        <p className={`mt-[9px] leading-4 break-words ${small}`}>{changes.join(" ")}</p>
      </div>
      <div className={`flex gap-3.5 ${narrow ? "w-full" : "mt-[21px] ml-4 shrink-0"}`}>
        <button type="button" disabled={pending} onClick={discard} className={`h-[35px] min-w-24 max-md:flex-1 ${outlineButton}`}>
          Discard
        </button>
        <button type="button" disabled={locked} onClick={() => void save()} className={`h-[35px] min-w-[130px] px-3 max-md:flex-1 ${fillButton}`}>
          {unread ? "Look again" : `Save ${plural(changes.length, "change")}`}
        </button>
      </div>
    </section>
  );

  const library = (className: string) => !dirty && <LensLibrary narrow={narrow} lenses={allLenses(saved.lenses)} count={storedCount} disabled={locked} className={className} onOpen={(lens) => show({ kind: "lens", lens })} onAdd={addALens} />;

  const sideways = diagram ? "mx-[103px]" : "";
  const wideSeats = (
    <section aria-labelledby={`${id}-seats`} className={on ? "mt-[34px]" : "mt-12"}>
      <div className="flex min-h-[55px] items-start justify-between gap-6">
        <div className="min-w-0 pt-1">
          <h2 id={`${id}-seats`} className={heading}>
            Review seats
          </h2>
          <p className={`mt-2 leading-4 ${small}`}>Each seat uses one lens. Multiple seats can use the same lens.</p>
        </div>
        {on ? diversityNotice("w-[504px] shrink") : <div className="flex shrink-0 gap-3">{headerButtons}</div>}
      </div>
      {!on && diversityNotice("mt-4")}
      <div className={`mt-4 ${diagram ? "grid grid-cols-[103px_minmax(0,1fr)_103px]" : ""}`}>
        {diagram && <FlowSide count={seats.length} side="in" />}
        <div data-testid="seat-table" className={`overflow-hidden rounded-[10px] pb-px ${card}`}>
          <div aria-hidden="true" className={`${seatColumns} h-[45px] items-center bg-(--set-raised) text-[12px] font-semibold text-(--set-muted)`}>
            <span>Seat</span>
            <span>Review lens</span>
            <span>Agent & account</span>
            <span>Model</span>
            <span>Effort</span>
          </div>
          <ul aria-label="Review seats">
            {views.map((view) => (
              <SeatTableRow
                key={view.at}
                view={view}
                fleet={fleet}
                lenses={saved.lenses}
                disabled={locked}
                onChange={(next) => put(seats.map((s, i) => (i === view.at ? { ...next, texts: backToClaude(s.texts, next.texts, storedSeat(s)) } : s)))}
                onRemove={seats.length > 1 ? () => remove(view.at) : undefined}
              />
            ))}
          </ul>
        </div>
        {diagram && <FlowSide count={seats.length} side="out" />}
      </div>
      {warnings}
      {bar}
      {library(`${done ? "mt-[19px]" : "mt-[35px]"} ${sideways}`)}
      {done && <GateSaved text={done} className={`mt-[22px] pl-px ${sideways}`} />}
    </section>
  );

  const narrowSeats = (
    <>
      {diversity && (
        <section aria-label="Providers" className={`mt-3.5 rounded-[13px] px-4 pt-[15px] pb-[11px] ${card}`}>
          <p className="text-[13px] leading-4 text-(--set-muted)">{diversity.title}</p>
          <p className="mt-2 text-[22px] leading-[27px] text-(--set-text)">{plural(seats.length, "independent review")}</p>
          <p className="mt-[7px] text-[13px] leading-[17px] text-(--set-muted)">{diversity.one ? "A second provider may catch issues these seats miss." : diversity.text}</p>
          <div aria-hidden="true" className="mt-[13px] flex gap-[3px]">
            {seats.map(({ texts }, at) => (
              <span key={at} className={`h-1.5 flex-1 rounded-[3px] ${providerBar[texts.provider] ?? "bg-(--set-dim)"}`} />
            ))}
          </div>
        </section>
      )}
      <div className="mt-[26px] flex items-baseline justify-between">
        <h2 className={narrowHeading}>Review seats</h2>
        <button type="button" disabled={locked} onClick={addASeat} className={`min-w-[99px] rounded-sm text-left disabled:opacity-50 ${accentLink} ${focusRing}`}>
          Add seat +
        </button>
      </div>
      <ul aria-label="Review seats" className={`mt-[13px] overflow-hidden rounded-xl ${card}`}>
        {views.map((view) => (
          <SeatNarrowRow key={view.at} view={view} fleet={fleet} lenses={saved.lenses} disabled={locked} onOpen={() => show({ kind: "seat", at: view.at, seat: view.draft, list })} />
        ))}
      </ul>
      {warnings}
      {bar}
      <div className="mt-3 flex gap-2.5">
        <button type="button" disabled={locked} onClick={addALens} className={`flex-[158] ${outlineButton} ${narrowButton}`}>
          Add lens
        </button>
        <button ref={addSeat} type="button" disabled={locked} onClick={addASeat} className={`flex-[190] ${fillButton} ${narrowButton}`}>
          Add seat
        </button>
      </div>
      {done && <GateSaved text={done} className="mt-[22px]" />}
      {library("mt-[26px]")}
    </>
  );

  const membersLink = (
    <Link {...councilPage} className={`mt-3 flex h-[54px] items-center justify-between rounded-xl px-4 text-[15px] text-(--set-text) ${card} ${focusRing}`}>
      Council members
      <ChevronRightIcon className="text-(--set-muted)" />
    </Link>
  );

  const intro = running ? `Each seat reviews the pull request independently in a read-only session. ${finalWord}` : "Run Council in shadow mode alongside Review Gate. Only Review Gate decides whether a pull request passes.";

  return (
    <div ref={root}>
      <Page title="Council Review Gate" intro={narrow ? undefined : intro} action={narrow || !on ? undefined : <div className="flex gap-4">{headerButtons}</div>}>
        {narrow ? (
          <div className="-mt-2">
            {narrowAvailability}
            {notices}
            {!on && <HowReviewsWork narrow decides={deciding.length > 0} />}
            {narrowSeats}
            {membersLink}
          </div>
        ) : (
          <>
            {availability}
            {notices}
            {!on && <HowReviewsWork narrow={false} decides={deciding.length > 0} />}
            {wideSeats}
          </>
        )}
      </Page>
      {open?.kind === "seat" && (
        <SeatDialog
          key={`${open.at}-${open.seat.lens}`}
          fleet={fleet}
          seats={seats}
          lenses={saved.lenses}
          at={open.at}
          seat={open.seat}
          stored={storedSeat(open.seat)}
          disabled={locked}
          problem={problem?.on === "seat" ? problem.message : undefined}
          onClose={() => show(undefined)}
          onApply={(seat) => inSeat(open, () => apply(open.at, seat))}
          onRemove={open.at !== undefined && seats.length > 1 ? () => inSeat(open, () => remove(open.at!)) : undefined}
          onAddLens={(seat) => show({ kind: "lens", back: { at: open.at, seat, list: open.list } })}
        />
      )}
      {open?.kind === "lens" && (
        <LensDialog
          key={open.lens?.lens ?? "new"}
          lens={open.lens}
          builtIn={open.lens !== undefined && isBuiltIn(open.lens.lens)}
          seats={seats}
          fleet={fleet}
          disabled={pending}
          problem={problem?.on === "lens" ? problem.message : undefined}
          onEdit={() => setProblem(undefined)}
          onClose={() => show(open.back && { kind: "seat", ...open.back })}
          onSubmit={({ name, question }) => {
            const { lens, back } = open;
            const held = saved.lenses ?? [];
            if (!lens) void putLens([...held, { name, question }], back);
            else inLens(lens, () => void putLens(held.map((l) => (l.id === lens.lens ? { ...l, question } : l)), back));
          }}
          onRemove={() => inLens(open.lens!, () => void putLens((saved.lenses ?? []).filter((l) => l.id !== open.lens!.lens)))}
          onSeat={(at) => show({ kind: "seat", at, seat: seats[at]!, list })}
          onAddSeat={() => show({ kind: "seat", seat: { ...newSeat(fleet), lens: open.lens!.lens }, list })}
        />
      )}
      {asking && <DecidesDialog projects={state.settings.projects} back="Council Review Gate" onConfirm={decide} onClose={() => setAsking(false)} />}
    </div>
  );
}

export const SettingsCouncilGate: FC<PageProps> = ({ state, machines, here }) => {
  const council = useCouncil({ state, machines });
  return <CouncilGatePage {...council} access={settingAccess("council_gate", actingCoordinator(machines, here), state.protocols, state.protocol)} />;
};
