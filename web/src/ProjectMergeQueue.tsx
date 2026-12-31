import { useQuery } from "@tanstack/react-query";
import { useId, useRef, type ReactNode } from "react";
import { get, type Project } from "./api";
import type { MergeQueueGate } from "./generated/rest";
import type { MergeQueue } from "./generated/wire";
import { projectSpot, readProjectPart, useLanding } from "./landing";
import { keyMergeQueue, keyReleaseManager, MERGE_QUEUES } from "./projectFields";
import { LockedReason } from "./SettingsFactory";
import { SettingSelect } from "./SettingSelect";
import { Row } from "./SettingsRow";
import { Switch } from "./Switch";

async function readQueueGate(project: string): Promise<Required<MergeQueueGate>> {
  const json = await get(`/api/projects/${project}/merge-queue`);
  return {
    open: json.open === true,
    waits_for: Array.isArray(json.waits_for) ? json.waits_for.filter((name: unknown): name is string => typeof name === "string") : [],
    refused: typeof json.refused === "string" ? json.refused : "",
  };
}

export function MergeQueueBlock({
  project,
  stored,
  mode,
  releaseManager,
  locked,
  marksOf,
  noteFor,
  onChange,
}: {
  project: Project;
  stored: MergeQueue;
  mode: string;
  releaseManager: boolean;
  locked: string | undefined;
  marksOf: (key: string) => { changed: boolean; stale: boolean };
  noteFor: (key: string) => ReactNode;
  onChange: (key: string, value: boolean | string) => void;
}) {
  const id = useId();
  const gate = useQuery({ queryKey: ["merge-queue", project.id], queryFn: () => readQueueGate(project.id), retry: false }).data;
  const modeKey = keyMergeQueue(project.id);
  const block = useRef<HTMLDivElement>(null);
  const spot = projectSpot(project.id, "merge-queue");
  useLanding(block, "merge-queue", readProjectPart);
  if (gate === undefined) return null;
  if (!gate.open) {
    if (stored === "off") return null;
    return (
      <div ref={block} className="px-3 pb-3">
        <Row
          label="Merges through its queue"
          land={spot}
          help="This build has no merge queue yet. While this is on, Foundry merges none of this project's pull requests."
          htmlFor={`${id}-stored`}
          {...marksOf(modeKey)}
          note={
            <>
              {noteFor(modeKey)}
              <LockedReason reason={locked} />
            </>
          }
        >
          <Switch id={`${id}-stored`} label={`Merges through its queue for ${project.name}`} checked={mode !== "off"} disabled={locked !== undefined} onChange={(next) => onChange(modeKey, next ? stored : "off")} />
        </Row>
      </div>
    );
  }
  const onlyOff = gate.waits_for.length > 0 || gate.refused !== "";
  const managerKey = keyReleaseManager(project.id);
  return (
    <div ref={block} className="px-3 pb-3">
      <div data-testid="merge-queue-block" className="mt-1 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Merge queue</h4>
        <Row
          label="Mode"
          land={spot}
          help="When I press: only a person's press adds a pull request to the queue. Automatic: a pull request that passed its gate and its review joins by itself."
          htmlFor={`${id}-mode`}
          {...marksOf(modeKey)}
          note={
            <>
              {gate.waits_for.length > 0 && <p className="mt-1 text-xs text-(--set-warn)">Waits for {gate.waits_for.join(", ")} to update.</p>}
              {gate.refused !== "" && <p className="mt-1 text-xs text-(--set-warn)">{gate.refused}</p>}
              {mode === "auto" && (
                <p className="mt-1 text-xs text-(--set-muted)">
                  Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.
                </p>
              )}
              {noteFor(modeKey)}
              <LockedReason reason={locked} />
            </>
          }
        >
          <SettingSelect
            id={`${id}-mode`}
            aria-label={`Merge queue for ${project.name}`}
            value={mode}
            disabled={locked !== undefined}
            onChange={(e) => onChange(modeKey, e.target.value)}
            options={MERGE_QUEUES.map((o) => ({ ...o, disabled: onlyOff && o.value !== "off" }))}
          />
        </Row>
        <Row
          label="Release Manager orders the queue"
          help="The Release Manager decides the order of the pull requests that wait. Off leaves the order to the queue's rules."
          htmlFor={`${id}-manager`}
          {...marksOf(managerKey)}
          note={
            <>
              {noteFor(managerKey)}
              <LockedReason reason={locked} />
            </>
          }
        >
          <Switch id={`${id}-manager`} label={`Release Manager orders the queue for ${project.name}`} checked={releaseManager} disabled={locked !== undefined} onChange={(next) => onChange(managerKey, next)} />
        </Row>
      </div>
    </div>
  );
}
