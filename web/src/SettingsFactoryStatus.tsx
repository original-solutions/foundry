import { Link } from "@tanstack/react-router";
import { type ReactNode, useRef } from "react";
import type { AnyRecord, FactoryOverview, PoolLine, PoolMode, ToRemove as ToRemoveItem } from "./api";
import { CreateConfig, type Fleet as FleetNow } from "./CreateConfig";
import { Dismissed, DismissButton, type DismissedRow } from "./Dismissal";
import { issueShown, workspaceName } from "./factory";
import { poolLine, readFactory, type Problem, type Shown, type Standing, type Todo } from "./factoryReadout";
import { liveMachines, machineName, shortId, type FleetState, type LiveMachine, type MachineView } from "./fleet";
import { useTelemetry } from "./FleetView";
import { projectSpot, readStatusSpot, STATUS_SPOT, useLanding } from "./landing";
import { Section } from "./SettingsRow";
import { Dotted, OffNames, RunningMap, sharedLines } from "./StatusFleet";
import { Defined } from "./Term";

export function List({ label, children, quiet = false, cards = false, level = 3 }: { label: string; children: ReactNode; quiet?: boolean; cards?: boolean; level?: 3 | 4 | 5 | 6 }) {
  const Heading = `h${level}` as const;
  return (
    <div className="mt-2 first:mt-0">
      <Heading className={quiet ? "sr-only" : "text-[0.6875rem] font-medium uppercase tracking-wide text-neutral-500"}>{label}</Heading>
      <ul aria-label={label} className={`mt-1 space-y-1.5 text-sm text-neutral-300 ${cards ? "[&>li]:rounded-md [&>li]:border [&>li]:border-neutral-800 [&>li]:bg-neutral-950 [&>li]:px-2 [&>li]:py-1.5" : ""}`}>
        {children}
      </ul>
    </div>
  );
}

export function PoolStatus({ pool, mode }: { pool: PoolLine; mode: PoolMode }) {
  return <p className="mt-2 text-sm text-neutral-300">{poolLine(pool, mode)}</p>;
}

export function ToRemove({ items, level }: { items: ToRemoveItem[]; level?: 3 | 6 }) {
  if (items.length === 0) return null;
  return (
    <div className="mt-3">
      <List label="Workspaces still to be removed" level={level}>
        {items.map((w) => (
          <li key={`${w.run}:${w.name}`} className="font-mono text-xs">
            {w.name}
          </li>
        ))}
      </List>
    </div>
  );
}

interface Refusal {
  key: string;
  line: string;
}

function refusals(live: LiveMachine[], records: AnyRecord[], name: (id: string) => string): Refusal[] {
  const refusedName = (owner: string, id: string) => {
    const found = records.find((r) => r.kind === "workspace" && !r.deleted && r.owner === owner && r.body.id === id);
    return found?.kind === "workspace" ? workspaceName(found.body) : id;
  };
  return live.flatMap((machine) =>
    (machine.sample?.archive_refused ?? []).map((refused) => ({
      key: `${machine.id}:${refused.workspace}`,
      line: `${refusedName(machine.id, refused.workspace)} on ${name(machine.id)}: ${refused.reason}`,
    })),
  );
}

export function TodoLine({ todo, name, known }: { todo: Todo; name: (id: string) => string; known: (id: string) => boolean }) {
  return (
    <p className={`mt-0.5 flex items-baseline gap-2 pl-3.5 text-[0.8125rem] ${todo.act ? "text-(--set-text)" : "text-(--set-muted)"}`}>
      <span aria-hidden className={todo.act ? "text-(--set-warn)" : "text-(--set-dim)"}>
        →
      </span>
      <span>
        {todo.parts.map((part, i) => {
          if (typeof part === "string") return part;
          if ("code" in part)
            return (
              <code key={i} className="rounded bg-(--set-raised) px-1 py-px font-mono text-xs whitespace-nowrap text-(--set-text) select-all">
                {part.code}
              </code>
            );
          if ("href" in part)
            return (
              <a key={i} href={part.href} target="_blank" rel="noreferrer" className="underline decoration-(--set-dim) underline-offset-2 hover:text-(--set-text)">
                {part.link}
              </a>
            );
          if (!known(part.machine)) return name(part.machine);
          return (
            <Link key={i} to="/settings/machines/$machine" params={{ machine: part.machine }} className="underline decoration-(--set-dim) underline-offset-2 hover:text-(--set-text)">
              {name(part.machine)}
            </Link>
          );
        })}
      </span>
    </p>
  );
}

function Lines({ shown, fleet, name, known }: { shown: Shown; fleet: FleetNow } & Names) {
  const { status, facts } = shown;
  return (
    <>
      {facts.problems.map((problem) => (
        <div key={problem.key} className="mt-2.5">
          {problem.line && (
            <p className={`flex items-baseline gap-2 text-sm text-(--set-text) ${problem.todo.act ? "font-medium" : ""}`}>
              <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px rounded-full ${problem.todo.act ? "bg-(--set-warn)" : "bg-(--set-dim)"}`} />
              <span>
                <Defined text={problem.line} />
              </span>
            </p>
          )}
          {problem.list === "to_remove" && status && <ToRemove items={status.to_remove ?? []} level={6} />}
          {problem.list === "foreign" && (
            <List label="Foreign claims" level={6}>
              {(problem.claims ?? []).map((claim) => (
                <li key={claim.issue}>{`${issueShown(claim.issue)} ${claim.title} · ${claim.state}`}</li>
              ))}
            </List>
          )}
          <TodoLine todo={problem.todo} name={name} known={known} />
          {problem.createConfig && <CreateConfig shown={shown} fleet={fleet} />}
        </div>
      ))}
      {facts.routine.length > 0 && <Dotted lines={facts.routine} className={facts.problems.length > 0 ? "mt-2.5 border-t border-(--set-border) pt-2" : ""} />}
    </>
  );
}

type Names = { name: (id: string) => string; known: (id: string) => boolean };

function Card({ shown, fleet, name, known }: { shown: Shown; fleet: FleetNow } & Names) {
  const todo = shown.facts.todo;
  return (
    <section aria-label={shown.entry.name} data-land={projectSpot(shown.entry.id)} className={`rounded-lg border border-l-2 border-(--set-border) bg-(--set-card) px-3 py-2.5 ${todo > 0 ? "border-l-(--set-warn)" : "border-l-(--set-dim)"}`}>
      <div className="flex items-baseline gap-2">
        <h5 className="min-w-0 truncate font-medium text-(--set-text)">{shown.entry.name}</h5>
        <span className={`ml-auto shrink-0 text-xs ${todo > 0 ? "font-medium text-(--set-warn)" : "text-(--set-dim)"}`}>{todo > 0 ? `${todo} to do` : "Nothing to do"}</span>
        <DismissButton cards={shown.facts.problems.flatMap((problem) => problem.cards)} />
      </div>
      <Lines shown={shown} fleet={fleet} name={name} known={known} />
    </section>
  );
}

function problemWords(problem: Problem, shown: Shown): string {
  if (problem.line) return problem.line;
  if (problem.claims) return `Foreign claims: ${problem.claims.map((claim) => issueShown(claim.issue)).join(", ")}`;
  return `Workspaces still to be removed: ${(shown.status?.to_remove ?? []).map((w) => w.name).join(", ")}`;
}

function dismissedRow(shown: Shown): DismissedRow {
  const { dismissed } = shown.facts;
  return { key: shown.entry.id, name: shown.entry.name, lines: dismissed.map((problem) => problemWords(problem, shown)), cards: dismissed.flatMap((problem) => problem.cards) };
}

function Fleet({ line, todo, name, known }: { line: string; todo: Todo | undefined } & Names) {
  return (
    <div className="mt-3">
      <p className={`flex flex-wrap items-baseline gap-x-2 text-sm ${todo ? `text-(--set-text) ${todo.act ? "font-medium" : ""}` : "text-(--set-muted)"}`}>
        <span className="text-[0.6875rem] font-medium tracking-wide text-(--set-dim) uppercase">Fleet</span>
        {todo && <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px self-center rounded-full ${todo.act ? "bg-(--set-warn)" : "bg-(--set-dim)"}`} />}
        <span className={todo?.act ? "max-sm:order-1" : ""}>{line}</span>
        {todo?.act && <span className="ml-auto shrink-0 text-xs font-medium text-(--set-warn)">1 to do</span>}
      </p>
      {todo && (
        <div className="sm:pl-[2.875rem]">
          <TodoLine todo={todo} name={name} known={known} />
        </div>
      )}
    </div>
  );
}

function Group({ label, note = [], children, plain = false }: { label: string; note?: string[]; children: ReactNode; plain?: boolean }) {
  return (
    <div className="mt-5">
      <div className="flex flex-wrap items-baseline gap-x-3">
        <h4 className="text-[0.6875rem] font-medium tracking-wide text-(--set-dim) uppercase">{label}</h4>
        {note.length > 0 && <Dotted lines={note} />}
      </div>
      <div className={plain ? "mt-2 space-y-2" : "mt-2 overflow-hidden rounded-lg border border-(--set-border) bg-(--set-card)"}>{children}</div>
    </div>
  );
}

export function SettingsFactoryStatus({ state, machines, here, overview }: { state: FleetState; machines: MachineView[]; here?: string; overview: FactoryOverview | undefined }) {
  const telemetry = useTelemetry();
  const listed = machineName(machines, state.settings);
  const known = (id: string) => listed(id) !== id;
  const name = (id: string) => (known(id) ? listed(id) : `machine ${shortId(id)}`);
  const projects = overview?.projects ?? [];
  const refused = refusals(liveMachines(machines, state.records, telemetry?.latest), state.records, name);
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "factory-status", readStatusSpot);
  const { shown, pool } = readFactory(overview, state.factory, state.settings, name);
  const of = (standing: Standing) => shown.filter((s) => s.standing === standing);
  const attention = of("attention").sort((a, b) => Number(b.facts.todo > 0) - Number(a.facts.todo > 0));
  const running = of("running");
  const off = of("off");
  return (
    <div ref={root}>
      <Section title="Status" land={STATUS_SPOT} className="mb-10">
        {overview && projects.length === 0 && refused.length === 0 && <p className="mt-2 text-sm text-neutral-500">No factory status yet.</p>}
        {pool && <Fleet line={pool.line} todo={pool.todo} name={name} known={known} />}
        {attention.length > 0 && (
          <Group label={`Needs a look · ${attention.length}`} plain>
            {attention.map((s) => (
              <Card key={s.entry.id} shown={s} fleet={{ state, machines, here }} name={name} known={known} />
            ))}
          </Group>
        )}
        {running.length > 0 && (
          <Group label={`Running · ${running.length}`} note={sharedLines(running)}>
            <RunningMap running={running} name={name} known={known} />
          </Group>
        )}
        {off.length > 0 && (
          <Group label={`Factory off · ${off.length}`}>
            <OffNames off={off} />
          </Group>
        )}
        <Dismissed rows={shown.filter((s) => s.facts.dismissed.length > 0).map(dismissedRow)} look="settings" className="mt-5" />
        {refused.length > 0 && (
          <div className="mt-5">
            <List label="Workspaces the tidy will not archive" level={4}>
              {refused.map((r) => (
                <li key={r.key}>{r.line}</li>
              ))}
            </List>
          </div>
        )}
      </Section>
    </div>
  );
}
