import { useId, type ReactNode } from "react";
import type { FactoryStatus, UnendedRun, Project, RunParts } from "./api";
import { PrLink } from "./FactoryMark";
import { Issue, RunPlace } from "./FactoryRun";
import { prNumber, runParts } from "./factory";
import { localTimes } from "./localTimes";
import { type HostView, keyGate, keyTemplate, keyVims } from "./projectFields";
import { LockedReason } from "./SettingsFactory";
import { SettingInput } from "./SettingSelect";
import { Row } from "./SettingsRow";
import { Switch } from "./Switch";
import type { ProjectsDraft } from "./useProjectsDraft";
import { heldPlace } from "./ProjectRuns";
import { ProjectNote } from "./ProjectNote";

type Unended = { run: string; parts?: RunParts; step: string; place: ReactNode; pr?: string; number?: number };

const DRAIN_GUIDANCE = "A machine in the fleet runs an older Foundry, which cannot build one project on machines and Vims at once. Update every machine, then save again.";

function unendedRuns(runs: UnendedRun[], status: FactoryStatus | undefined, name: (id: string) => string): Unended[] {
  return runs.map((run): Unended => {
    const live = status?.runs.find((r) => r.run === run.run);
    const held = status?.held_up.find((h) => h.run === run.run);
    const pr = live?.pr_url ?? held?.pr_url ?? undefined;
    const place = live ? <RunPlace run={live} name={name} /> : held?.machine && <span>{heldPlace(held.machine, name)}</span>;
    return { run: run.run, parts: runParts(run), step: run.step, place, pr, number: prNumber(pr) };
  });
}

function UnendedRuns({ runs }: { runs: Unended[] }) {
  return (
    <>
      <ul aria-label="Runs that have not ended" className="mt-2 space-y-1.5 text-xs text-(--set-text)">
        {runs.map((run) => (
          <li key={run.run} className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {run.parts ? <Issue number={run.parts.issue} repo={run.parts} /> : <span>{run.run}</span>}
            <span className="text-(--set-accent-text)">{run.step}</span>
            {run.place}
            {run.pr && run.number !== undefined && <PrLink url={run.pr} number={run.number} />}
          </li>
        ))}
      </ul>
      <p className="mt-2 text-xs text-(--set-muted)">{DRAIN_GUIDANCE}</p>
    </>
  );
}

export function VimsBlock({ project: p, savedHost, draft, status }: { project: Project; savedHost: HostView; draft: ProjectsDraft; status: FactoryStatus | undefined }) {
  const id = useId();
  const { hostAccess, hostReason, refused, nameOf, values, set, isChanged, isStale } = draft;
  const note = refused[p.id];
  const unended = note?.runs ? unendedRuns(note.runs, status, nameOf) : [];
  const listRuns = unended.length > 0;
  const overflow = values[keyVims(p.id)] === true;
  const finishing = overflow ? 0 : (status?.runs?.filter((r) => r.host?.kind === "vims").length ?? 0);
  const idle = status?.idle;
  const noteFor = (key: string) => <ProjectNote projectId={p.id} keys={[key]} draft={draft} />;
  return (
    <div className="px-3 pb-3">
      <div data-testid="vims-block" className="mt-1 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Vims</h4>
        {idle && <p className="mt-2 text-xs text-(--set-warn)">{`Idle: ${localTimes(idle)}`}</p>}
        <Row
          label="Overflow to Vims"
          help="When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on."
          htmlFor={`${id}-${p.id}-vims`}
          changed={isChanged(keyVims(p.id))}
          stale={isStale(keyVims(p.id))}
          note={
            <>
              {finishing > 0 && <p className="mt-1 text-xs text-(--set-muted)">{finishing === 1 ? "1 run still finishing on Vims" : `${finishing} runs still finishing on Vims`}</p>}
              {noteFor(keyVims(p.id))}
              {listRuns && <UnendedRuns runs={unended} />}
              <LockedReason reason={hostReason} />
            </>
          }
        >
          <Switch id={`${id}-${p.id}-vims`} label={`Overflow to Vims for ${p.name}`} checked={overflow} disabled={!hostAccess.editable} onChange={(next) => set(p.id, keyVims(p.id), next)} />
        </Row>
        <Row label="Vims template" help="The Vims template a run's workspace is made from. Overflow to Vims needs one." htmlFor={`${id}-${p.id}-template`} changed={isChanged(keyTemplate(p.id))} stale={isStale(keyTemplate(p.id))} note={
            <>
              {noteFor(keyTemplate(p.id))}
              <LockedReason reason={hostReason} />
            </>
          }
        >
          <SettingInput
            id={`${id}-${p.id}-template`}
            aria-label={`Vims template for ${p.name}`}
            value={String(values[keyTemplate(p.id)])}
            disabled={!hostAccess.editable}
            onChange={(e) => set(p.id, keyTemplate(p.id), e.target.value)}
          />
        </Row>
        <Row label="Vims gate template" help="The Vims template the gate runs in." htmlFor={`${id}-${p.id}-gate`} changed={isChanged(keyGate(p.id))} stale={isStale(keyGate(p.id))} note={
            <>
              {noteFor(keyGate(p.id))}
              <LockedReason reason={hostReason} />
            </>
          }
        >
          <SettingInput
            id={`${id}-${p.id}-gate`}
            aria-label={`Vims gate template for ${p.name}`}
            value={String(values[keyGate(p.id)])}
            disabled={!hostAccess.editable}
            onChange={(e) => set(p.id, keyGate(p.id), e.target.value)}
          />
        </Row>
        <Row label="Vims login" help="The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here." note={note?.vimsLogin && <p className="mt-1 text-xs text-(--set-err)">{note.message}</p>}>
          {savedHost.login === "" ? (
            <span data-testid="vims-login" className="text-xs text-(--set-dim)">
              written when Overflow to Vims is turned on
            </span>
          ) : (
            <span data-testid="vims-login" className="font-mono text-sm text-(--set-text)">
              {savedHost.login}
            </span>
          )}
        </Row>
      </div>
    </div>
  );
}
