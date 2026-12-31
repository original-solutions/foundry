import type { FactoryStatus } from "./api";
import { PrLink } from "./FactoryMark";
import { Issue, RunPlace, RunWorkspace, WorkspaceLink } from "./FactoryRun";
import { prNumber, runParts } from "./factory";
import type { MachineView } from "./fleet";
import { integrationOf } from "./integrations";

const childRow = "text-xs text-(--set-text) @max-3xl:flex @max-3xl:flex-wrap @max-3xl:gap-x-3 @max-3xl:px-4 @max-3xl:py-2.5";
const childCell = "px-3 py-1.5 align-top @max-3xl:p-0 @max-3xl:empty:hidden";
const treeCell = "border-l border-(--set-border) py-1.5 pr-3 pl-4 align-top @max-3xl:w-full @max-3xl:border-l-0 @max-3xl:p-0 @max-3xl:pb-1";

export const heldPlace = (machine: string, name: (id: string) => string) => integrationOf(machine)?.label ?? name(machine);

export const hasRuns = (status: FactoryStatus | undefined) => (status?.runs?.length ?? 0) + (status?.held_up?.length ?? 0) > 0;

export function ChildRows({ status, machines, name }: { status: FactoryStatus | undefined; machines: MachineView[]; name: (id: string) => string }) {
  const runs = status?.runs ?? [];
  const held = status?.held_up ?? [];
  const empty = !status ? "No status yet." : !hasRuns(status) ? "No runs right now." : undefined;
  if (empty) {
    return (
      <tr data-child="" className={childRow}>
        <td className="@max-3xl:hidden" />
        <td colSpan={6} className={`${treeCell} text-(--set-dim)`}>
          {empty}
        </td>
      </tr>
    );
  }
  return (
    <>
      {runs.map((run) => {
        const parts = runParts(run);
        const pr = run.pr_url;
        const number = prNumber(pr);
        return (
          <tr key={run.run} data-child="" className={childRow}>
            <td className="@max-3xl:hidden" />
            <td className={treeCell}>
              <p className="break-words text-(--set-text)">{run.title}</p>
              <p className="text-(--set-dim)">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{run.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>
              <RunPlace run={run} name={name} />
            </td>
            <td className={`${childCell} text-(--set-accent-text)`}>{run.step}</td>
            <td className={childCell}>{run.minutes_used} min</td>
            <td className={childCell}>{pr && number !== undefined && <PrLink url={pr} number={number} />}</td>
            <td className={`${childCell} text-right`}>
              <RunWorkspace run={run} machines={machines}>
                ↗
              </RunWorkspace>
            </td>
          </tr>
        );
      })}
      {held.map((item) => {
        const parts = runParts(item);
        const number = prNumber(item.pr_url ?? undefined);
        const stuck = item.kind === "stuck";
        return (
          <tr key={item.run} data-child="" className={childRow}>
            <td className="@max-3xl:hidden" />
            <td className={treeCell}>
              {item.title && <p className="break-words text-(--set-text)">{item.title}</p>}
              <p className="text-(--set-dim)">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{item.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>{item.machine ? heldPlace(item.machine, name) : "—"}</td>
            <td className={`${childCell} ${stuck ? "text-(--set-err)" : "text-(--set-warn)"}`}>{stuck ? "stuck" : "needs info"}</td>
            <td className={childCell} />
            <td className={childCell}>
              <div className="flex min-w-0 items-center gap-2">
                {item.pr_url && number !== undefined && <PrLink url={item.pr_url} number={number} />}
                <span title={item.reason} className="line-clamp-3 min-w-0 break-words text-(--set-muted)">
                  {item.reason}
                </span>
              </div>
            </td>
            <td className={`${childCell} text-right`}>
              <WorkspaceLink workspaces={item.workspaces} sessions={item.sessions} machines={machines} missing="workspace not here">
                ↗
              </WorkspaceLink>
            </td>
          </tr>
        );
      })}
    </>
  );
}
