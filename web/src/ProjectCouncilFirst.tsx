import { useId } from "react";
import { MembersIcon } from "./councilIcons";
import { COUNCIL_FIRST_HELP, COUNCIL_FIRST_LABEL, keyCouncilFirst } from "./projectFields";
import { ProjectNote } from "./ProjectNote";
import { LockedReason } from "./SettingsFactory";
import { PowerSwitch } from "./Switch";
import type { ProjectsDraft } from "./useProjectsDraft";
import type { Project } from "./generated/wire";

export function ProjectCouncilFirst({ project: p, draft }: { project: Project; draft: ProjectsDraft }) {
  const { values, set, councilFirstLock, markOf } = draft;
  const key = keyCouncilFirst(p.id);
  const mark = markOf(key);
  const help = useId();
  const lock = useId();
  return (
    <div {...mark.attributes} className={`border-t border-t-(--set-border) px-6 py-4 max-sm:px-0 ${mark.className}`}>
      <div data-testid="council-first" className="text-(--set-text)">
        <div className="flex min-h-[81px] gap-[13px] rounded-lg bg-(--set-raised) pt-[13px] pr-5 pb-6 pl-[17px] max-sm:min-h-[69px] max-sm:rounded-xl max-sm:bg-(--set-card) max-sm:pt-3 max-sm:pr-[15px] max-sm:pb-[17px] max-sm:pl-[15px] max-sm:outline-1 max-sm:outline-offset-[-0.5px] max-sm:outline-(--set-border) max-sm:outline-solid">
          <MembersIcon className="mt-[5px] text-(--set-accent-text) max-sm:hidden" />
          <div className="min-w-0 flex-1 pt-0.5 leading-[normal] max-sm:pt-0">
            <p className="text-sm leading-[normal] font-semibold max-sm:hidden">{COUNCIL_FIRST_LABEL}</p>
            <p className="text-[15px] leading-[normal] sm:hidden">Ask Council first</p>
            <p id={help} className="mt-2.5 text-xs leading-[normal] font-medium text-(--set-muted) max-sm:hidden">{COUNCIL_FIRST_HELP}</p>
            <p className="mt-[7px] text-[12.5px] leading-[normal] text-(--set-muted) sm:hidden">Check the issue and project files.</p>
            <div id={lock}>
              <LockedReason reason={councilFirstLock} />
            </div>
            <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
          </div>
          <span className="max-sm:mt-[9px]">
            <PowerSwitch size="large" label={`${COUNCIL_FIRST_LABEL} for ${p.name}`} checked={values[key] === true} disabled={!!councilFirstLock} describedBy={councilFirstLock ? `${help} ${lock}` : help} onChange={(next) => set(p.id, key, next)} />
          </span>
        </div>
        <p className="mt-3 px-0.5 text-sm leading-[19px] text-(--set-muted) sm:hidden">If Council cannot answer, the run waits for you. A second question always comes back to you.</p>
      </div>
    </div>
  );
}
