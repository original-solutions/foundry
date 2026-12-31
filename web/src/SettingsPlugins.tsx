import { Link } from "@tanstack/react-router";
import { useId } from "react";
import { directorDefaults } from "./directorApi";
import { claimsPaused, factoryWatched } from "./factoryReadout";
import type { FleetState } from "./fleet";
import { LucideChevronRight } from "./flow/icons";
import { decidable } from "./flow/NeedYou";
import { vimsSettings } from "./integrations";
import { plural } from "./labels";
import { overflowReads } from "./projectApi";
import type { PageProps } from "./SettingsRow";
import { categories, categoryLink, type Category } from "./settingsNav";
import { councilSeats } from "./settingSpots";
import { pooled, uncounted } from "./VimsPool";

type Tone = "ok" | "warn" | "off";

interface Standing {
  usedBy: string;
  status: string;
  tone: Tone;
  more?: string;
  line: string[];
}

interface BuiltIn {
  category: Category;
  does: string;
  turnedOn: "For the fleet" | "For each project";
  standing: (state: FleetState) => Standing;
}

const tones: Record<Tone, string> = { ok: "text-(--set-ok-text)", warn: "text-(--set-warn)", off: "text-(--set-muted)" };

const namesOf = ({ settings }: FleetState, uses: (project: string) => boolean): string => settings.projects.filter((p) => uses(p.id)).map((p) => p.name).join(", ");

function directorStanding({ settings, factory = {} }: FleetState): Standing {
  const { paused } = settings.director ?? directorDefaults;
  const status = paused ? "Paused" : "Running";
  const held = Object.entries(factory).flatMap(([project, f]) => (factoryWatched(settings, project) ? f.held_up : []));
  const drafts = held.filter((h) => decidable(h.draft)).length;
  const count = drafts > 0 ? plural(drafts, "draft") : undefined;
  return {
    usedBy: "All projects",
    status,
    tone: paused ? "warn" : "ok",
    more: count && `${count} to review`,
    line: ["All projects", status.toLowerCase(), ...(count ? [count] : [])],
  };
}

function councilUse(state: FleetState): string {
  const { settings, factory = {} } = state;
  const runs = (project: string) => factoryWatched(settings, project) && !claimsPaused(settings, project, settings.project_factory?.[project]);
  const uses = namesOf(state, (project) => {
    const role = factory[project]?.council;
    return runs(project) && (role === "advises" || role === "decides");
  });
  const unknown = namesOf(state, (project) => {
    const status = factory[project];
    const unread = Boolean(status?.idle) && status?.council === undefined;
    return runs(project) && (!status?.holds || unread);
  });
  if (!unknown) return uses || "No projects";
  return uses ? `${uses}, not known yet for ${unknown}` : "Not known yet";
}

function councilStanding(state: FleetState): Standing {
  const usedBy = councilUse(state);
  const members = plural(councilSeats(state.settings.council).length, "voting member");
  return { usedBy, status: "Ready", tone: "ok", more: members, line: [usedBy, members] };
}

function vimsStanding(state: FleetState): Standing {
  const { settings, factory = {}, hostWorkspaces = [], hostSessions = [] } = state;
  const usedBy = namesOf(state, (project) => {
    const host = settings.project_host?.[project];
    return host !== undefined && overflowReads(host);
  });
  const { inUse, unsized, unreachable } = pooled(factory, hostWorkspaces, hostSessions);
  const { unheard, unheld } = uncounted(factory, settings);
  const missing = unheard.length > 0 || unheld.length > 0 || unsized.length > 0;
  const doubt = missing ? ", some not counted" : unreachable ? ", may be out of date" : "";
  const used = `${inUse} of ${vimsSettings(settings.host).vcpu_limit} vCPU in use${doubt}`;
  const shown = usedBy || "No projects";
  return { usedBy: shown, status: usedBy ? "On" : "Off", tone: !usedBy ? "off" : doubt ? "warn" : "ok", more: used, line: [shown, used] };
}

const builtIn: BuiltIn[] = [
  { category: "director", does: "Helps a run that has stopped", turnedOn: "For the fleet", standing: directorStanding },
  { category: "council", does: "Answers questions and reviews", turnedOn: "For each project", standing: councilStanding },
  { category: "vims", does: "Extra machines for builds", turnedOn: "For each project", standing: vimsStanding },
];

const columns = "grid grid-cols-[minmax(0,250px)_minmax(0,190px)_minmax(140px,1fr)_minmax(0,356px)_16px] gap-4 px-5 max-[719px]:grid-cols-[minmax(0,1fr)_16px] max-[719px]:gap-2.5 max-[719px]:px-[15px]";
const wide = "max-[719px]:hidden";

export function SettingsPlugins({ state }: PageProps) {
  const id = useId();
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={`${id}-intro`} className="flex flex-col gap-[26px] leading-[normal] text-(--set-text) max-[719px]:gap-3.5">
      <header data-testid="plugins-head" className="flex flex-col gap-[7px] max-[719px]:px-0.5">
        <h2 id={`${id}-title`} className="text-[22px] font-semibold max-[719px]:text-[26px]">
          Plugins
        </h2>
        <p id={`${id}-intro`} className="text-[13px] text-(--set-muted) max-[719px]:text-sm max-[719px]:leading-5">
          <span className={wide}>What the factory can use: </span>
          <span className="max-[719px]:inline-block max-[719px]:first-letter:uppercase">built into Foundry, or added by you.</span>
        </p>
      </header>
      <section aria-labelledby={`${id}-built-in`} data-testid="plugins-built-in" className="flex flex-col gap-3 max-[719px]:gap-3.5">
        <header className="flex flex-col gap-1.5 max-[719px]:px-0.5 max-[719px]:pt-1.5">
          <h3 id={`${id}-built-in`} className="text-[17px] font-semibold">
            Built in
          </h3>
          <p className={`${wide} text-[13px] text-(--set-muted)`}>Part of Foundry. Open one to change its settings.</p>
        </header>
        <div role="table" aria-labelledby={`${id}-built-in`} className="divide-y divide-(--set-border) overflow-hidden rounded-xl border border-(--set-border) bg-(--set-card)">
          <div role="row" className={`${columns} ${wide} bg-(--set-raised) py-2.5 text-[12px] font-semibold text-(--set-muted)`}>
            {["Plugin", "Turned on", "Used by", "Status"].map((head) => (
              <span key={head} role="columnheader">
                {head}
              </span>
            ))}
          </div>
          {builtIn.map((plugin) => (
            <BuiltInRow key={plugin.category} plugin={plugin} standing={plugin.standing(state)} />
          ))}
        </div>
      </section>
    </section>
  );
}

function BuiltInRow({ plugin: { category, does, turnedOn }, standing }: { plugin: BuiltIn; standing: Standing }) {
  const label = categories.find((c) => c.category === category)!.label;
  return (
    <div role="row" className={`${columns} relative items-center py-3 text-[13px] font-medium hover:bg-(--set-raised)`}>
      <div role="cell" className="flex min-w-0 flex-col gap-1 max-[719px]:gap-[5px]">
        <Link {...categoryLink(category)} className="text-[14px] font-semibold after:absolute after:inset-0 focus-visible:outline-none focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-(--set-accent) max-[719px]:text-[15px] max-[719px]:font-medium">
          {label}
        </Link>
        <p className={`${wide} text-[12px] font-normal text-(--set-muted)`}>{does}</p>
        <p data-line className="hidden text-[12.5px] leading-[18px] font-normal break-words text-(--set-muted) max-[719px]:block">
          {standing.line.join(" · ")}
        </p>
      </div>
      <div role="cell" className={wide}>
        <p>{turnedOn}</p>
      </div>
      <div role="cell" className={`${wide} min-w-0`}>
        <p className="break-words">{standing.usedBy}</p>
      </div>
      <div role="cell" className={`${wide} flex min-w-0 flex-col gap-1`}>
        <p className={tones[standing.tone]}>{standing.status}</p>
        {standing.more && <p className="text-[12px] font-normal text-(--set-muted)">{standing.more}</p>}
      </div>
      <LucideChevronRight className="size-4 [&_path]:fill-(--set-muted)" />
    </div>
  );
}
