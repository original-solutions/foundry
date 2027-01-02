import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Fragment, useEffect, useState } from "react";
import { providerLabel } from "./accounts";
import { useLeaving } from "./Archive";
import { changesQuery } from "./changesRead";
import { totals } from "./changes";
import { issueShown } from "./factory";
import { ageText, type FlowCard } from "./flow/place";
import { branchOf, locate, rows, RUN_ENDED, workspaceIn, type Located, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { workOf, type Destination } from "./jump";
import { addsSteps, words, type Glyph } from "./labels";
import { topFiles } from "./lanes";
import { LineCounts } from "./LineCounts";
import { MD, useMediaQuery } from "./media";
import { Now } from "./Now";
import { chosenText } from "./jumpTask";
import { ProjectFace } from "./ProjectFace";
import { BOARD_BUSY_EVERY, gone, pollEvery, readAgainOnlyOnChange, useRereadTrailsOnChange } from "./poll";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { StepRow, useNow } from "./StepsPanel";
import { Icon, useTerminalActions, type Act } from "./TerminalMenu";
import { bars, heading } from "./spans";
import { agoText, tally, took, untilText } from "./trail";
import { STEPS_EVERY, trailQuery } from "./trailRead";

export const PEEK_REST = 180;

export function useWide(): boolean {
  return useMediaQuery(MD, false);
}

function TerminalPreview({ terminal, machines, read }: { terminal: string; machines: MachineView[]; read: boolean }) {
  const found = locate(machines, terminal);
  if (!found) return null;
  const away = found.machine.status === "offline";
  const reviewer = found.workspace.reviewers?.find((s) => s.terminal === terminal);
  const row = rows(found.workspace).find((r) => r.terminal === terminal) ?? reviewer;
  const session = reviewer ?? found.workspace.sessions.find((s) => s.terminal === terminal);
  return (
    <>
      <Head state={found} since={away ? undefined : row?.since} name={found.name} named={session?.named} workspace={found.workspace} machine={found.machine.name} many={machines.length > 1} />
      {session ? (
        <>
          {session.title && !session.named && <Said heading="Asked">“{session.title}”</Said>}
          {row?.now && (
            <Part heading="Now">
              <Now step={row.now} className="whitespace-normal" />
            </Part>
          )}
          {away ? null : <LastTurn key={session.id} session={session.id} glyph={found.glyph} asked={session.named ? undefined : session.title} read={read} />}
          {row?.said && (
            <Part heading={`${providerLabel(session.provider ?? "claude")} said`}>
              <p className="line-clamp-8 border-l-2 border-sky-400/40 pl-2 text-xs leading-[1.125rem] whitespace-pre-line text-neutral-300">{row.said.replace(/\n{2,}/g, "\n")}</p>
            </Part>
          )}
        </>
      ) : (
        <p className="text-xs text-neutral-500">A shell has no steps. Open it to see its screen.</p>
      )}
      {away ? <Unreachable machine={found.machine.name} /> : <Changed workspace={found.workspace.id} glyphs={rows(found.workspace).map((r) => r.glyph)} read={read} />}
    </>
  );
}

function useRested(key: string | undefined, ms = PEEK_REST): string | undefined {
  const [rested, setRested] = useState<string>();
  useEffect(() => {
    const id = setTimeout(() => setRested(key), ms);
    return () => clearTimeout(id);
  }, [key, ms]);
  return rested;
}

export function Peek({ at, machines, acts = [], below = false }: { at: Destination | undefined; machines: MachineView[]; acts?: Act[]; below?: boolean }) {
  const rested = useRested(at?.key);
  const Shell = below ? Above : Beside;
  if (!at) return <Shell>{null}</Shell>;
  const ready = rested === at.key;
  if (at.kind === "terminal") {
    if (!locate(machines, at.terminal)) return <Shell>{null}</Shell>;
    return (
      <Shell label={`Preview of ${at.path}`}>
        <TerminalPreview terminal={at.terminal} machines={machines} read={ready} />
      </Shell>
    );
  }
  if (at.kind === "settled") {
    return (
      <Shell label={`Preview of ${at.title}`}>
        <SettledPreview at={at} machines={machines} read={ready} below={below} />
        <TabLists acts={acts} />
      </Shell>
    );
  }
  if (at.kind === "shell") {
    const found = workspaceIn(machines, at.workspace);
    if (!found) return <Shell>{null}</Shell>;
    const { machine: owner, workspace } = found;
    const all = rows(workspace);
    return (
      <Shell label={`Preview of ${workspace.name}`}>
        <Head workspace={workspace} machine={owner.name} many={machines.length > 1} name={workspace.name} />
        <p className="text-xs text-neutral-400">
          Starts a shell in {workspace.name}, in its worktree on {branchOf(workspace)}.
        </p>
        <Terminals heading="Its terminals" workspace={workspace} />
        {owner.status === "offline" ? <Unreachable machine={owner.name} /> : <Changed workspace={workspace.id} glyphs={all.map((r) => r.glyph)} read={ready} />}
        <TabLists acts={acts} />
      </Shell>
    );
  }
  if (at.kind === "command") {
    const c = at.command;
    return (
      <Shell label={`Preview of ${c.title}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">{c.group}</p>
          <h3 className="flex items-center gap-2 text-base font-semibold text-neutral-50 [&_svg]:size-4">
            {c.icon}
            {c.title}
          </h3>
        </header>
        <p className="text-xs leading-5 text-neutral-400">{c.about}</p>
        {(c.hint || c.keys) && (
          <p className="flex items-center gap-2 text-xs text-neutral-500">
            {c.hint && <span className="text-neutral-300">{c.hint}</span>}
            {c.keys && (
              <span>
                Shortcut: <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-300">{c.keys}</kbd>
              </span>
            )}
          </p>
        )}
      </Shell>
    );
  }
  if (at.kind === "setting") {
    const s = at.setting;
    return (
      <Shell label={`Preview of ${s.label}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">Settings › {s.where}</p>
          <h3 className="text-base font-semibold text-neutral-50">{s.label}</h3>
        </header>
        <p className="text-xs leading-5 text-neutral-400">{s.help}</p>
        {s.value !== undefined && (
          <p className="text-xs text-neutral-500">
            Now: <span className="font-mono text-neutral-200">{s.value}</span>
          </p>
        )}
        <p className="text-xs leading-5 text-neutral-500">Opens its page at this field, ready to change.</p>
      </Shell>
    );
  }
  if (at.kind === "archive") {
    const w = at.workspace;
    return (
      <Shell label={`Preview of ${at.title}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">Archive</p>
          <h3 className="text-base font-semibold text-neutral-50">{w.name}</h3>
        </header>
        <p className="text-xs leading-5 text-neutral-400">
          Asks first, then archives {w.name}: its worktree is removed and branch <span className="font-mono text-neutral-200">{w.branch ?? ""}</span> stays.
        </p>
      </Shell>
    );
  }
  if (at.kind === "card") {
    return (
      <Shell label={`Preview of ${at.title}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">{at.subtitle}</p>
          <h3 className="text-base font-semibold text-neutral-50">{at.title}</h3>
        </header>
        <UnderWay card={at.card} many={machines.length > 1} />
        {!below && <p className="text-xs leading-5 text-neutral-400">{at.card.kind === "ready" ? "Opens the issue on GitHub in a new tab." : "Opens the Flow board with this card selected."}</p>}
        <TabLists acts={acts} />
      </Shell>
    );
  }
  if (at.kind === "family") {
    return (
      <Shell label={`Preview of ${at.title}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">{`${at.members.length} to pick from`}</p>
          <h3 className="flex items-center gap-2 text-base font-semibold text-neutral-50 [&_svg]:size-4">
            {at.members[0].kind === "command" && at.members[0].command.icon}
            {at.title}
          </h3>
        </header>
        <p className="text-xs leading-5 text-neutral-400">Enter lists them here. Type a few letters of one to narrow the list, then Enter opens it.</p>
        <ul aria-label={`In ${at.title}`} className="space-y-1 text-xs text-neutral-300">
          {at.names.map((name, i) => (
            <li key={at.members[i].key} className="truncate">
              {name}
              {at.on.includes(name) && <span className="text-neutral-500"> · On</span>}
            </li>
          ))}
        </ul>
      </Shell>
    );
  }
  if (at.kind === "found") {
    return (
      <Shell label={`Preview of ${at.title}`}>
        <header className="space-y-1.5">
          <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">{at.subtitle}</p>
          <h3 className="text-base font-semibold text-neutral-50">
            <span className="font-flow-mono text-neutral-400">#{at.item.number}</span> {at.item.title}
          </h3>
          <p className="truncate font-mono text-[11px] text-neutral-500">{at.item.url.replace(/^https?:\/\//, "")}</p>
        </header>
        {at.free && <p className="text-xs leading-5 text-neutral-300">Nothing on the Flow board works on it yet.</p>}
        {!below && <p className="text-xs leading-5 text-neutral-400">Opens it on GitHub in a new tab.</p>}
        <TabLists acts={acts} />
      </Shell>
    );
  }
  if (at.kind !== "workspace") return <Shell>{null}</Shell>;
  const project = at.project;
  return (
    <Shell label={`Preview of ${at.title}`}>
      <header className="space-y-1.5">
        <p className="text-[11px] font-medium tracking-wide text-neutral-500 uppercase">New task</p>
        <h3 className="line-clamp-4 text-base font-semibold break-words text-neutral-50">{at.name}</h3>
      </header>
      {project && at.chosen && (
        <p className="flex items-start gap-2 text-xs leading-5 text-neutral-300">
          <ProjectFace project={project.name} className="mt-0.5 size-4 text-[8px]" />
          <span>
            In <span className="font-medium text-neutral-100">{project.name}</span>. {chosenText[at.chosen]}
          </span>
        </p>
      )}
      {!below && (
        <p className="text-xs leading-5 text-neutral-400">
          {`Opens the task box with this as Claude's task${project ? `, set to ${project.name}` : ""}. Start there makes a workspace for it and lands you in its session, already at work.`}
        </p>
      )}
      <TabLists acts={acts} />
    </Shell>
  );
}

function TabLists({ acts }: { acts: Act[] }) {
  if (acts.length === 0) return null;
  return (
    <Part heading="Tab lists">
      <ul aria-label="Tab lists" className="space-y-1">
        {acts.map((a) => (
          <li key={a.key} className="flex items-center gap-2 text-xs text-neutral-300">
            <span className="flex w-4 justify-center text-neutral-500">
              <Icon d={a.icon} />
            </span>
            {a.label}
          </li>
        ))}
      </ul>
    </Part>
  );
}

function resumeText(at: Extract<Destination, { kind: "settled" }>, resuming = false): string {
  if (at.ended.run !== undefined) return at.ended.stuck ?? RUN_ENDED;
  if (resuming) return "Resuming it now.";
  return at.unreachable ? `Its machine, ${at.machine}, is unreachable.` : `You can resume it until ${untilText(at.ended.until)}.`;
}

function SettledPreview({ at, machines, read, below }: { at: Extract<Destination, { kind: "settled" }>; machines: MachineView[]; read: boolean; below: boolean }) {
  const s = at.ended;
  const resuming = !!useTerminalActions()?.resuming.has(s.id);
  const owner = machines.find((m) => m.settled?.some((e) => e.id === s.id));
  const workspace = s.archived ? undefined : owner?.workspaces.find((w) => w.id === s.workspaceId);
  const many = machines.length > 1;
  const place = workspace ? `${workspace.project} · ${branchOf(workspace)}${many ? ` · ${at.machine}` : ""}` : many ? at.machine : undefined;
  return (
    <>
      <header className="space-y-1">
        <p className="flex items-center gap-2 text-xs font-medium text-neutral-400">
          <ClockIcon className="size-3.5 shrink-0" />
          {`Ended ${at.ago}`}
        </p>
        <h3 className="text-base font-semibold text-neutral-50">
          {s.name === s.workspace ? (
            s.name
          ) : (
            <>
              <span className="text-neutral-400">{s.workspace} /</span> {s.name}
            </>
          )}
        </h3>
        {place && <p className="truncate font-mono text-[11px] text-neutral-500">{place}</p>}
      </header>
      <p className="text-xs leading-5 text-neutral-400">
        {`${/^[aeiou]/i.test(s.model) ? "An" : "A"} ${s.model} session. ${resumeText(at, resuming)}`}
      </p>
      {s.archived && <p className="text-xs leading-5 text-neutral-400">Its workspace was archived. Its branch stays.</p>}
      {workspace && (rows(workspace).length > 0 ? <Terminals heading="Its workspace now" workspace={workspace} /> : <p className="text-xs text-neutral-500">Nothing is open in its workspace.</p>)}
      {workspace && owner && owner.status !== "offline" && <Changed workspace={workspace.id} glyphs={rows(workspace).map((r) => r.glyph)} read={read} />}
      {!below && <p className="text-xs leading-5 text-neutral-500">{s.run === undefined ? "Opens its page. Resume picks up its last conversation in a new terminal." : "Opens its page."}</p>}
    </>
  );
}

function Terminals({ heading, workspace }: { heading: string; workspace: WorkspaceView }) {
  const all = rows(workspace);
  if (all.length === 0) return null;
  return (
    <Part heading={heading}>
      <ul className="space-y-1">
        {all.map((r) => (
          <TerminalItem key={r.terminal} row={r} />
        ))}
      </ul>
    </Part>
  );
}

function TerminalItem({ row }: { row: Row }) {
  return (
    <li className="flex items-center gap-2 text-xs">
      <StateGlyph glyph={row.glyph} />
      <span className="min-w-0 flex-1 truncate text-neutral-200">
        {row.name}
        {row.title && <span className="text-neutral-500"> {row.title}</span>}
      </span>
      <StateLabel of={row} className={glyphText[row.glyph]} />
    </li>
  );
}

function UnderWay({ card, many }: { card: FlowCard; many: boolean }) {
  const open = card.workspaces.filter(({ workspace }) => rows(workspace).length > 0);
  if (open.length === 0) return <p className="text-xs leading-5 text-neutral-300">No terminal works on it now.</p>;
  return (
    <Part heading="Under way">
      <ul aria-label="Under way" className="space-y-1">
        {open.map(({ workspace, machine }) => (
          <Fragment key={workspace.id}>
            <li role="presentation" className="truncate pt-0.5 font-flow-mono text-[11px] text-neutral-500 first:pt-0">
              {[workspace.name, many ? machine?.name : undefined].filter(Boolean).join(" · ")}
            </li>
            {rows(workspace).map((r) => (
              <TerminalItem key={r.terminal} row={r} />
            ))}
          </Fragment>
        ))}
      </ul>
    </Part>
  );
}

export function ClockIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 5v3l2 1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function Beside({ label, children }: { label?: string; children: React.ReactNode }) {
  return (
    <section
      aria-label={label}
      data-peek
      className="hidden min-h-0 w-[24rem] shrink-0 flex-col gap-3.5 overflow-y-auto border-l border-neutral-800 bg-neutral-950/40 p-4 md:flex"
    >
      {children}
    </section>
  );
}

function Above({ label, children }: { label?: string; children: React.ReactNode }) {
  if (!label) return null;
  return (
    <section aria-label={label} data-peek="above" className="flex max-h-[45dvh] shrink-0 flex-col gap-3 overflow-y-auto border-b border-neutral-800 bg-neutral-950/40 px-4 py-3">
      {children}
    </section>
  );
}

function Head({ state, since, name, named, workspace, machine, many }: { state?: Pick<Located, "glyph" | "label" | "fullLabel">; since?: number; name: string; named?: string; workspace: WorkspaceView; machine: string; many: boolean }) {
  const work = state && workOf(workspace.factory);
  return (
    <header className="space-y-1">
      {state && (
        <p className={`flex items-center gap-2 text-xs font-medium ${glyphText[state.glyph]}`}>
          <StateGlyph glyph={state.glyph} />
          <span>
            <StateLabel of={state} />
            {since !== undefined && <Lasted since={since} />}
          </span>
        </p>
      )}
      <h3 className="text-base font-semibold text-neutral-50">
        {work ? (
          <>
            <span className="font-flow-mono text-neutral-400">{issueShown(work.issue)}</span> {work.title}
          </>
        ) : named ? (
          named
        ) : state ? (
          <>
            <span className="text-neutral-400">{workspace.name} /</span> {name}
          </>
        ) : (
          name
        )}
      </h3>
      {(work || named) && (
        <p className="truncate font-flow-mono text-xs text-neutral-400">
          {workspace.name} / {name}
        </p>
      )}
      <p className="truncate font-mono text-[11px] text-neutral-500">
        {workspace.project} · {branchOf(workspace)}
        {many && ` · ${machine}`}
      </p>
    </header>
  );
}

function Part({ heading, children }: { heading: string; children: React.ReactNode }) {
  return (
    <div>
      <h4 className="mb-1 text-[11px] font-medium tracking-wide text-neutral-500 uppercase">{heading}</h4>
      {children}
    </div>
  );
}

function Said({ heading, children }: { heading: string; children: React.ReactNode }) {
  return (
    <Part heading={heading}>
      <p className="line-clamp-3 text-sm text-neutral-100">{children}</p>
    </Part>
  );
}

function LastTurn({ session, glyph, asked, read }: { session: string; glyph: Glyph; asked?: string; read: boolean }) {
  const now = useNow();
  const client = useQueryClient();
  const { data } = useQuery({
    ...trailQuery(session),
    ...readAgainOnlyOnChange(client, trailQuery(session).queryKey),
    enabled: (query) => read || gone(query.state.error),
    retry: false,
    refetchInterval: pollEvery(STEPS_EVERY, addsSteps.includes(glyph)),
  });
  useRereadTrailsOnChange(read ? `${session}=${glyph}` : "");
  const busy = addsSteps.includes(glyph);
  const last = data ? bars(data, busy, now).filter((b) => !b.nudge).at(-1) : undefined;
  if (!last) return null;
  return (
    <Part heading={last.open ? "This turn" : "Last turn"}>
      {last.prompt !== asked && <p className="mb-1 line-clamp-2 text-xs text-neutral-200">{heading(last)}</p>}
      <p className="mb-1 flex gap-2 text-xs text-neutral-500">
        <span>{tally(last.steps)}</span>
        <span className="font-mono">{took(last.end - last.start)}</span>
        <span className="ml-auto">{agoText(last.start, now)}</span>
      </p>
      {last.steps.length > 0 && (
        <ol aria-label="Its newest steps" className="ml-1 border-l border-neutral-800 pl-2.5">
          {last.steps.slice(-6).map((step, i) => (
            <StepRow key={i} step={step} now={now} />
          ))}
        </ol>
      )}
    </Part>
  );
}

function Changed({ workspace, glyphs, read }: { workspace: string; glyphs: Glyph[]; read: boolean }) {
  const leaving = useLeaving(workspace);
  const { data, error } = useQuery({
    ...changesQuery(workspace),
    enabled: read && !leaving,
    staleTime: BOARD_BUSY_EVERY,
    retry: false,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, glyphs.includes("working")),
  });
  let body: React.ReactNode;
  if (leaving) body = <p className="text-xs text-neutral-500">Archiving…</p>;
  else if (error) body = <p className="text-xs text-neutral-500">{words.unreadable}.</p>;
  else if (!data) body = <p className="text-xs text-neutral-600">Reading…</p>;
  else if (data.files.length === 0 && data.commits.length === 0) body = <p className="text-xs text-neutral-500">{words.noChanges}.</p>;
  else {
    const t = totals(data);
    const top = topFiles(data, 4);
    const newest = data.commits.at(0);
    body = (
      <>
        <p className="flex flex-wrap gap-x-2.5 text-xs text-neutral-400">
          <span className="font-mono">
            <LineCounts added={t.added} removed={t.removed} />
          </span>
          <span>
            {t.files} file{t.files === 1 ? "" : "s"}
          </span>
          {data.commits.length > 0 && (
            <span>
              {data.commits.length} commit{data.commits.length === 1 ? "" : "s"}
            </span>
          )}
          {t.uncommitted > 0 && <span className="text-amber-300">{t.uncommitted} uncommitted</span>}
        </p>
        {top.names.length > 0 && (
          <ul className="mt-1 space-y-0.5 font-mono text-[11px] text-neutral-300">
            {top.names.map((name) => (
              <li key={name} className="truncate">
                {name}
              </li>
            ))}
            {top.more > 0 && <li className="text-neutral-500">and {top.more} more</li>}
          </ul>
        )}
        {newest && (
          <p className="mt-1.5 flex gap-2 text-xs">
            <span className="font-mono text-neutral-500">{newest.hash.slice(0, 7)}</span>
            <span className="min-w-0 truncate text-neutral-300">{newest.subject}</span>
          </p>
        )}
      </>
    );
  }
  return <Part heading="Its workspace changed">{body}</Part>;
}

function Lasted({ since }: { since: number }) {
  const now = useNow();
  return <span className="font-normal text-neutral-500"> for {ageText(now - since)}</span>;
}

function Unreachable({ machine }: { machine: string }) {
  return <p className="text-xs text-neutral-500">Its machine, {machine}, is unreachable, so its steps and changes can't be read until it is back.</p>;
}
