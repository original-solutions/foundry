import type { FoundState, Project } from "./api";
import type { Command } from "./jump";
import { SCOPES, type Part, type Scope } from "./jumpScope";
import { viewLook } from "./Modal";
import { onMac } from "./shortcut";

const STATES: [FoundState | "any", string][] = [
  ["any", "Any"],
  ["open", "Open"],
  ["closed", "Closed"],
  ["merged", "Merged"],
];

export const scopeKey = onMac() ? "⌥" : "Alt ";

export function scopeAt(event: Pick<React.KeyboardEvent, "altKey" | "ctrlKey" | "metaKey" | "code" | "getModifierState">): Scope | undefined {
  const plainAlt = event.altKey && !event.ctrlKey && !event.metaKey && !event.getModifierState("AltGraph");
  const n = plainAlt ? /^Digit([1-9])$/.exec(event.code)?.[1] : undefined;
  return n === undefined ? undefined : SCOPES[Number(n) - 1]?.id;
}

const keep = (event: React.MouseEvent) => event.preventDefault();

interface Props {
  scope: Scope;
  counts: Record<Part, number>;
  onScope: (scope: Scope) => void;
  projects: Project[];
  project: string;
  onProject: (project: string) => void;
  state: FoundState | "any";
  onState: (state: FoundState | "any") => void;
  views?: Command[];
  onView?: (view: Command) => void;
}

export function ScopeRow({ scope, counts, onScope, projects, project, onProject, state, onState, views = [], onView }: Props) {
  return (
    <div className="flex min-h-11 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b border-neutral-800 px-2 py-1.5 text-xs sm:px-3">
      <div role="group" aria-label="Show" className="flex min-w-0 max-w-full gap-0.5 overflow-x-auto">
        {SCOPES.map((s, i) => {
          const on = scope === s.id;
          const count = s.id === "all" ? undefined : counts[s.id];
          return (
            <button
              key={s.id}
              type="button"
              aria-pressed={on}
              title={`${s.about} (${scopeKey}${i + 1})`}
              onMouseDown={keep}
              onClick={() => onScope(s.id)}
              className={`flex shrink-0 items-baseline gap-1.5 rounded-md px-2 py-1.5 sm:py-1 ${on ? "bg-neutral-800 text-neutral-50" : "text-neutral-400 hover:bg-neutral-800/60 hover:text-neutral-100"}`}
            >
              {s.name}
              {count !== undefined && (
                <>
                  {" "}
                  <span className={`font-flow-mono text-[11px] tabular-nums ${count === 0 ? "text-neutral-600" : on ? "text-neutral-300" : "text-neutral-500"}`}>{count}</span>
                </>
              )}
            </button>
          );
        })}
      </div>
      {views.length > 0 && (
        <nav aria-label="Views" className="flex w-full gap-1 sm:ml-auto sm:w-auto">
          {views.map((c) => {
            const here = c.hint === "Here";
            return (
              <button
                key={c.key}
                type="button"
                aria-current={here ? "page" : undefined}
                title={c.about}
                onClick={() => onView?.(c)}
                className={`flex min-w-0 flex-1 items-center justify-center gap-1.5 rounded-full border px-2.5 py-1.5 font-medium transition-colors sm:flex-none sm:py-1 [&_svg]:size-3.5 ${
                  here ? `border-transparent ${viewLook.on}` : `border-neutral-700 ${viewLook.off} hover:border-neutral-500 hover:bg-neutral-800`
                }`}
              >
                {c.icon}
                {c.title}
              </button>
            );
          })}
        </nav>
      )}
      {scope === "issues" && (
        <div className="flex flex-wrap items-center gap-2 sm:ml-auto">
          <select
            aria-label="Project"
            value={project}
            onChange={(event) => onProject(event.target.value)}
            className="min-w-0 max-w-48 truncate rounded-md border border-neutral-700 bg-neutral-900 px-2 py-1 text-neutral-200 outline-none focus-visible:border-neutral-500"
          >
            <option value="">All projects</option>
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
          <div role="group" aria-label="State" className="flex gap-1">
            {STATES.map(([value, name]) => (
              <button
                key={value}
                type="button"
                aria-pressed={state === value}
                onMouseDown={keep}
                onClick={() => onState(value)}
                className={`rounded-md px-2 py-1 ${state === value ? "bg-neutral-800 text-neutral-50" : "text-neutral-400 hover:bg-neutral-800/60 hover:text-neutral-100"}`}
              >
                {name}
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
