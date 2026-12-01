import type { LiveRun } from "./api";
import { issueUrl, type Repo } from "./factory";
import { integrationOf } from "./integrations";

export function Issue({ number, repo }: { number: number; repo?: Repo }) {
  if (!repo) return <span>#{number}</span>;
  return (
    <a href={issueUrl({ ...repo, issue: number })} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
      #{number}
    </a>
  );
}

export function RunPlace({ run, name }: { run: LiveRun; name: (id: string) => string }) {
  return run.host ? <span>{integrationOf(run.host.kind)?.label ?? run.host.kind}</span> : <span>{name(run.machine)}</span>;
}
