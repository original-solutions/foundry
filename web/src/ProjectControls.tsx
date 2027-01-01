import { Link } from "@tanstack/react-router";
import { Fragment, type ReactNode } from "react";
import type { FactoryStatus, Project } from "./api";
import { coverage } from "./coverage";
import { appInstallUrl } from "./factoryReadout";
import type { MachineView } from "./fleet";
import { githubRepo } from "./integrations";
import { ModelPicker } from "./ModelPicker";
import { fleetKeyOf, NOT_SET, PRIORITIES, SETTING_LABEL, settingKey, type Setting } from "./projectFields";
import { ChangedNote } from "./ProjectNote";
import { type MemberLook, SettingEffort, SettingPick, SettingSelect } from "./SettingSelect";
import type { PageProps } from "./SettingsRow";
import type { ProjectsDraft } from "./useProjectsDraft";

const ON_OPTIONS = [
  { value: "true", label: "Enabled" },
  { value: "false", label: "Disabled" },
];

const withValue = (offered: readonly string[], value: string) => [...offered, ...(value && !offered.includes(value) ? [value] : [])].map((v) => ({ value: v, label: v }));

const loginChoices = (held: readonly string[], value: string) => (value === "" ? [{ value: "", label: "None" }, ...withValue(held, value)] : withValue(held, value));

export function Machines({ ids, machines }: { ids: string[]; machines: MachineView[] }) {
  return ids.map((id, i) => (
    <Fragment key={id}>
      {i > 0 && ", "}
      <Link to="/settings/machines/$machine" params={{ machine: id }} className="text-(--set-accent-text) hover:underline">
        {machines.find((m) => m.id === id)?.name ?? id}
      </Link>
    </Fragment>
  ));
}

export function CoverageLine({ login, state, machines, readByActing = false }: { login: string; state: PageProps["state"]; machines: MachineView[]; readByActing?: boolean }) {
  const found = coverage(login, state.held, machines);
  if (!found) return null;
  const acting = readByActing ? machines.find((m) => m.acting === true) : undefined;
  const lacking = acting !== undefined && (found.missing.includes(acting.id) || found.unknown.includes(acting.id)) ? acting : undefined;
  if (lacking) {
    const others = (ids: string[]) => ids.filter((id) => id !== lacking.id);
    return <CoverageParts login={login} machines={machines} holding={found.holding} missing={others(found.missing)} unknown={others(found.unknown)} acting={lacking} />;
  }
  if (machines.length > 0 && found.holding.length === machines.length) {
    return (
      <p data-testid="coverage" title={login.trim()} className={`mt-1 text-xs ${found.none ? "text-(--set-warn)" : "text-(--set-muted)"}`}>
        held on {machines.length}/{machines.length} machines
      </p>
    );
  }
  if (found.none) {
    return (
      <p data-testid="coverage" className="mt-1 text-xs text-(--set-warn)">
        No online machine reports holding this login.
      </p>
    );
  }
  return <CoverageParts login={login} machines={machines} holding={found.holding} missing={found.missing} unknown={found.unknown} />;
}

function CoverageParts({ login, machines, holding, missing, unknown, acting }: { login: string; machines: MachineView[]; holding: string[]; missing: string[]; unknown: string[]; acting?: MachineView }) {
  const parts: [string, string[]][] = [
    ["held on", holding],
    ["not on", missing],
    ["unknown on", unknown],
  ];
  return (
    <p data-testid="coverage" className={`mt-1 text-xs ${acting ? "text-(--set-warn)" : "text-(--set-muted)"}`}>
      {login.trim()}
      {parts
        .filter(([, ids]) => ids.length > 0)
        .map(([label, ids]) => (
          <Fragment key={label}>
            {" · "}
            {label} <Machines ids={ids} machines={machines} />
          </Fragment>
        ))}
      {acting && (
        <>
          {" · "}
          not on <Machines ids={[acting.id]} machines={machines} />, the acting coordinator
        </>
      )}
    </p>
  );
}

export function LoginHint({ logins, current, machines }: { logins: string[]; current: string; machines: MachineView[] }) {
  if (logins.some((login) => login !== current)) return null;
  const acting = machines.find((m) => m.acting === true);
  return (
    <p className="mt-1.5 text-xs text-(--set-dim)">
      To offer another login here, open {acting ? <Machines ids={[acting.id]} machines={machines} /> : "the coordinator"} in Settings → Machines, click Add login, then Sign in with GitHub. Or run <code className="rounded bg-(--set-raised) px-1 py-px font-mono text-(--set-text) select-all">foundryd secret set github:&lt;login&gt;</code> on the coordinator.
    </p>
  );
}

interface PickerProps {
  setting: Setting;
  label: string;
  draft: ProjectsDraft;
  logins: string[];
  look?: MemberLook;
  icon?: ReactNode;
}

export function DefaultControl({ draft, logins, className = "", ...picker }: PickerProps & { className?: string }) {
  const { changedLine, markOf } = draft;
  const key = fleetKeyOf[picker.setting];
  const mark = markOf(key);
  return (
    <>
      <span {...mark.attributes} className={`relative -ml-0.5 block ${mark.className} ${className}`}>
        <DefaultPicker {...picker} draft={draft} logins={logins} />
      </span>
      <ChangedNote line={changedLine(key)} />
    </>
  );
}

function DefaultPicker({ setting, label, draft, logins, look = "project", icon }: PickerProps) {
  const { seeded, defaults, lockOf, setDefault } = draft;
  const locked = !!lockOf(setting, true);
  if (setting === "model")
    return (
      <ModelPicker
        model={defaults.model}
        onModel={(model) => setDefault("model", model)}
        disabled={locked}
        trigger={() => (
          <SettingPick member={look} aria-label={label} title={defaults.model} disabled={locked}>
            {defaults.model}
          </SettingPick>
        )}
      />
    );
  if (setting === "effort") return <SettingEffort member={look} aria-label={label} value={defaults.effort} disabled={locked} onChange={(next) => setDefault("effort", next)} />;
  if (!seeded) return <SettingSelect member={look} aria-label={label} icon={icon} value="" disabled options={[{ value: "", label: NOT_SET }]} />;
  const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginChoices(logins, defaults.login);
  return <SettingSelect member={look} aria-label={label} icon={icon} value={String(defaults[setting])} disabled={locked} onChange={(e) => setDefault(setting, e.target.value)} options={options} />;
}

export function OverrideControl({ project: p, setting, draft, logins, look = "project" }: { project: Project; setting: Setting; draft: ProjectsDraft; logins: string[]; look?: MemberLook }) {
  const { seeded, values, set, defaults, valueOf, lockOf } = draft;
  const key = settingKey[setting](p.id);
  const v = valueOf(p.id, setting);
  const label = `${SETTING_LABEL[setting]} for ${p.name}`;
  if (setting === "model")
    return (
      <ModelPicker
        model={v || defaults.model}
        onModel={(next) => set(p.id, key, next)}
        disabled={!!lockOf(setting, false)}
        trigger={() => (
          <SettingPick member={look} tone="override" aria-label={label} title={v || defaults.model} disabled={!!lockOf(setting, false)}>
            {v || defaults.model}
          </SettingPick>
        )}
      />
    );
  if (setting === "effort") return <SettingEffort member={look} tone="override" aria-label={label} value={v} disabled={!!lockOf(setting, false)} onChange={(next) => set(p.id, key, next)} />;
  const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginChoices(logins, v);
  return <SettingSelect member={look} tone={seeded ? "override" : "plain"} aria-label={label} value={setting === "on" ? String(values[key] === true) : v} disabled={!!lockOf(setting, false)} onChange={(e) => set(p.id, key, setting === "on" ? e.target.value === "true" : e.target.value)} options={options} />;
}

export function ActsAsLine({ repo, status }: { repo: string; status: FactoryStatus | undefined }) {
  const credential = status?.credential;
  if (!status?.holds || !credential) return null;
  const on = githubRepo(repo);
  return (
    <p data-testid="acts-as" className="mt-1 text-xs break-words text-(--set-muted)">
      {credential.kind === "app" ? `Factory acts as ${credential.slug}[bot]. Sessions use this login.` : `Factory acts as ${credential.login}.`}
      {credential.kind === "login" && status.app_to_install && on && (
        <>
          {" "}
          <a href={appInstallUrl(status.app_to_install)} target="_blank" rel="noreferrer" className="text-(--set-accent-text) hover:underline">
            Install GitHub App ↗
          </a>
          {` Add ${on.owner}/${on.repo} on GitHub. An owner of the organisation may have to approve it.`}
        </>
      )}
    </p>
  );
}
