import { useId } from "react";
import { outlined } from "./AccountDialog";
import { issueShown } from "./factory";
import type { FleetState } from "./fleet";
import { pooled, uncounted, vimsRunProjects } from "./vimsUse";

const tones = ["bg-(--set-accent)", "bg-(--set-codex)", "bg-(--set-antigravity)", "bg-(--set-grok)", "bg-(--set-integrations)", "bg-(--set-personal)"];
const counted = ["No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten"];
const hatch = "max-md:bg-(--set-accent) max-md:bg-[repeating-linear-gradient(45deg,#00000029_0_3px,transparent_3px_8px)]";

function told(sizes: number[], inUse: number): string {
  if (sizes.length === 0) return "No workspace is running.";
  if (sizes.length === 1) return `One workspace uses ${inUse} vCPU.`;
  const many = `${counted[sizes.length] ?? sizes.length} workspaces use`;
  return sizes.every((size) => size === sizes[0]) ? `${many} ${sizes[0]} vCPU each.` : `${many} ${inUse} vCPU together.`;
}

function useOf(state: FleetState) {
  const statuses = state.factory ?? {};
  const { running, inUse, unsized, unreachable } = pooled(statuses, state.hostWorkspaces ?? []);
  const unsaid = running.filter(({ on }) => on.power === "unknown").map(({ on }) => on.name);
  const unknown = [
    ...(state.factory ? uncounted(statuses, state.settings, unsized, vimsRunProjects(state.settings)) : ["Not heard from Foundry yet, so the vCPU in use is not known"]),
    ...(unsaid.length > 0 ? [`Vims has not said whether ${unsaid.join(", ")} ${unsaid.length === 1 ? "is" : "are"} running, so the vCPU in use is not known`] : []),
    ...(unreachable ? ["Vims cannot be reached, so the vCPU in use is not known"] : []),
    ...(state.hostsWithheld ? ["Workspaces started by hand not listed yet, so they are not counted"] : []),
  ];
  const projectName = (id: string) => state.settings.projects.find((p) => p.id === id)?.name ?? id;
  const parts = running.map(({ key, project, issue, on }) => ({
    key,
    size: on.vcpu ?? 0,
    label: issue === undefined ? on.name : issueShown(issue),
    title: `${projectName(project)} · ${on.name}`,
  }));
  return { parts, inUse, unknown };
}

export function VimsCapacity({ state, limit }: { state: FleetState; limit: number }) {
  const id = useId();
  const { parts, inUse, unknown } = useOf(state);
  const known = unknown.length === 0;
  const left = Math.max(0, limit - inUse);
  const whole = Math.max(inUse, limit);
  const share = (size: number) => `${(size / whole) * 100}%`;
  const headline = known ? `${inUse} of ${limit} vCPU in use` : "vCPU in use not known";
  return (
    <section aria-labelledby={id} className={`min-w-0 rounded-[10px] bg-(--set-card) px-[26px] pt-6 md:min-h-[164px] max-md:rounded-xl max-md:px-[15px] max-md:pt-3.5 pb-[18px] max-md:pb-3.5 ${outlined}`}>
      <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1">
        <h3 id={id} className="text-[16px] leading-[normal] font-medium text-(--set-text) max-md:sr-only">
          Pool capacity
        </h3>
        <p className="md:mt-px md:min-w-[189px] text-[17px] leading-[normal] font-medium text-(--set-text) max-md:text-[15px] max-md:font-semibold">{headline}</p>
      </div>
      {known ? (
        <>
          <div
            role="meter"
            aria-label="vCPU in use"
            aria-valuenow={Math.min(inUse, limit)}
            aria-valuemin={0}
            aria-valuemax={limit}
            aria-valuetext={headline}
            className="mt-6 flex h-[29px] gap-[3px] overflow-hidden rounded [--cut:2px] max-md:mt-[17px] max-md:h-[13px] max-md:gap-px max-md:[--cut:1px]"
          >
            {parts.map(({ key, size, label, title }, at) => (
              <span
                key={key}
                data-part={label}
                title={`${title} · ${size} vCPU`}
                className={`min-w-0 rounded ${tones[at % tones.length]} ${hatch}`}
                style={{ flex: `${left > 0 ? 0 : 1} 1 calc(${share(size)} - var(--cut))` }}
              />
            ))}
            {left > 0 && <span data-part="available" className="min-w-0 flex-1 rounded bg-(--set-border)" />}
          </div>
          <p className="mt-3.5 text-[13px] leading-[normal] font-medium text-(--set-muted) md:hidden">{told(parts.map((part) => part.size), inUse)}</p>
          <ul aria-label="Running on Vims" className="mt-[17px] flex flex-wrap gap-y-1 text-[14px] leading-[normal] font-medium text-(--set-text) max-md:mt-2 max-md:text-[13px] max-md:text-(--set-muted)">
            {parts.map(({ key, size, label, title }, at) => (
              <li key={key} title={title} className={`max-w-full min-w-max pr-3 ${at > 0 ? "pl-0.5" : ""}`} style={{ flexBasis: share(size) }}>
                <span className="block max-w-[288px] truncate max-md:max-w-[240px]">{`${label} · ${size} vCPU`}</span>
              </li>
            ))}
            {left > 0 && <li className="min-w-max flex-1">{`Available ${left} vCPU`}</li>}
          </ul>
        </>
      ) : (
        <ul className="mt-4 flex flex-col gap-1 text-[14px] leading-5 text-(--set-muted)">
          {unknown.map((why) => (
            <li key={why} className="break-words">
              {why}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
