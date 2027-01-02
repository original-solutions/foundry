import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { ApiError, refusedField, saveFactorySettings, type Priority, type Project, type ProjectFactory } from "./api";
import { FACTORY_OFF, factoryKey, keepAnswer, stillKept, type KeptAnswer } from "./factory";
import { codexSent, codexTexts } from "./factoryFields";
import { machineName, type MachineView } from "./fleet";
import { FACTORY_DEFAULTS } from "./generated/limits";
import type { FactorySettings, MergeQueue } from "./generated/wire";
import { onGithub } from "./integrations";
import { factoryRefusalField, factorySwitch, hostRefusalField, overflowSwitch, parseLogins, pausedHostBlocks, saveProjectFactory, saveProjectHost, showLogins } from "./projectApi";
import { allowedLine, type Defaults, factoryKeys, fieldsOf, flat, flatHost, FLEET_EFFORT, FLEET_MODEL, fleetKeyOf, fleetKeys, followed, followKeys, hostKeys, hostRefusalKey, type HostView, hostView, keyBuilder, keyCouncil, keyCouncilFirst, keyDirector, keyEffort, keyGate, keyMachines, keyMergeQueue, keyModel, keyReleaseManager, keyTemplate, keyVims, type ProjectRefusal, type Setting, settingKey, SETTINGS, settingText, splitIds, UNSEEDED, withoutMachine } from "./projectFields";
import { FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY, FOLLOWED, followsSent, keyFollows, keyLogins, keyOn, keyPriority, keysOf, planSave, type Followed, type Values } from "./projectSavePlan";
import { diff, type Refusal } from "./reviewDiff";
import { useUnsaved, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { changeMark, type PageProps } from "./SettingsRow";
export interface ProjectsDraftProps {
  projects: Project[];
  context: Record<string, ProjectFactory> | undefined;
  state: PageProps["state"];
  machines: MachineView[];
  here: string | undefined;
}

export type CouncilSource = "page" | "file" | "unread";

export type ProjectsDraft = ReturnType<typeof useProjectsDraft>;

export function useProjectsDraft({ projects, context, state, machines, here }: ProjectsDraftProps) {
  const acting = actingCoordinator(machines, here);
  const factoryAccess = settingAccess("factory", acting, state.protocols, state.protocol);
  const hostAccess = settingAccess("host", acting, state.protocols, state.protocol);
  const modelAccess = settingAccess("project_model", acting, state.protocols, state.protocol);
  const builderAccess = settingAccess("project_builder", acting, state.protocols, state.protocol);
  const councilAccess = settingAccess("council_gate", acting, state.protocols, state.protocol);
  const councilFirstAccess = settingAccess("council_first", acting, state.protocols, state.protocol);
  const defaultsAccess = settingAccess("project_defaults", acting, state.protocols, state.protocol);
  const factoryReason = factoryAccess.editable ? undefined : factoryAccess.reason;
  const hostReason = hostAccess.editable ? undefined : hostAccess.reason;
  const client = useQueryClient();

  const [refused, setRefused] = useState<Record<string, ProjectRefusal>>({});
  const [fleetRefusal, setFleetRefusal] = useState<Refusal | undefined>();
  const [answered, setAnswered] = useState<Record<string, KeptAnswer>>({});
  const [answeredHost, setAnsweredHost] = useState<Record<string, { value: HostView; seq: number }>>({});

  const nameOf = machineName(machines, state.settings);
  const vimsIds = new Set(projects.filter((p) => onGithub(p.repo)).map((p) => p.id));
  const hostOf = (projectId: string): HostView | undefined => {
    if (!vimsIds.has(projectId)) return undefined;
    const kept = answeredHost[projectId];
    return kept && kept.seq === state.settings.seq ? kept.value : hostView(state.settings.project_host?.[projectId]);
  };

  if (context && Object.entries(answered).some(([pid, a]) => !stillKept(a, context[pid] ?? FACTORY_OFF))) {
    setAnswered((a) => Object.fromEntries(Object.entries(a).filter(([pid, kept]) => stillKept(kept, context[pid] ?? FACTORY_OFF))));
  }

  const savedOf = (projectId: string): ProjectFactory | undefined => {
    if (!context) return undefined;
    const held = context[projectId] ?? FACTORY_OFF;
    const kept = answered[projectId];
    return kept && stillKept(kept, held) ? kept.value : held;
  };

  const fields = fieldsOf(projects, vimsIds, (value) => allowedLine(machines, value, nameOf));
  const [fleetAnswer, setFleetAnswer] = useState<{ value: FactorySettings; seq: number } | undefined>();
  const fleet = fleetAnswer && fleetAnswer.seq === state.settings.seq ? fleetAnswer.value : (state.settings.factory ?? FACTORY_DEFAULTS);
  const seeded = fleet.project_defaults !== undefined;
  const now: Values = { [FLEET_MODEL]: fleet.model, [FLEET_EFFORT]: fleet.effort, [FLEET_LOGIN]: fleet.project_defaults?.login ?? "", [FLEET_ON]: fleet.project_defaults?.on ?? false, [FLEET_PRIORITY]: fleet.project_defaults?.priority ?? "normal" };
  for (const p of projects) {
    const saved = savedOf(p.id);
    if (saved) Object.assign(now, flat(p.id, saved));
    const savedHost = hostOf(p.id);
    if (saved && savedHost) Object.assign(now, flatHost(p.id, savedHost));
  }
  const loginsKeys = new Set(projects.map((p) => keyLogins(p.id)));
  const vimsKeys = new Set(projects.map((p) => keyVims(p.id)));
  const trimmed = (v: Values): Values => Object.fromEntries(Object.entries(v).map(([k, x]) => [k, typeof x === "string" ? (loginsKeys.has(k) ? showLogins(parseLogins(x)) : x.trim()) : x]));
  const draft = useReviewDraft(
    now,
    (a, b) => diff(a, b, fields),
    (key, value) => value !== undefined && ((vimsKeys.has(key) && value === false && now[key] === "paused") || diff(trimmed(now), trimmed({ ...now, [key]: value }), fields).length === 0),
  );
  const { edits, moved, look, send } = draft;
  const values: Values = { ...draft.values };
  for (const p of projects) {
    const saved = savedOf(p.id);
    if (!saved) continue;
    for (const setting of FOLLOWED) {
      const [key, flag] = [settingKey[setting](p.id), keyFollows(p.id, setting)];
      if (now[flag] !== true && values[flag] === true) values[key] = values[fleetKeyOf[setting]];
      if (now[flag] === true && !(flag in edits) && key in edits && edits[key] !== now[key]) values[flag] = false;
    }
    if (keyVims(p.id) in edits) continue;
    if (pausedHostBlocks(hostOf(p.id), saved, { on: values[keyOn(p.id)] === true || saved.on, logins: parseLogins(String(values[keyLogins(p.id)])) }, state.settings.host?.vims?.login)) values[keyVims(p.id)] = false;
  }
  const changes = diff(trimmed(now), trimmed(values), fields);
  const stale = useUnsaved(changes, (key) => moved.has(key));

  const edit = (projectId: string, next: Values) => {
    setRefused((r) => Object.fromEntries(Object.entries(r).filter(([id]) => id !== projectId)));
    draft.set(next);
  };

  const set = (projectId: string, key: string, value: boolean | string) => {
    if (!factoryAccess.editable && (factoryKeys(projectId).includes(key) || fleetKeys.includes(key))) return;
    if (!hostAccess.editable && hostKeys(projectId).includes(key)) return;
    if (!modelAccess.editable && (key === keyModel(projectId) || key === keyEffort(projectId))) return;
    if (!builderAccess.editable && key === keyBuilder(projectId)) return;
    if (!councilAccess.editable && key === keyCouncil(projectId)) return;
    if (!councilFirstAccess.editable && key === keyCouncilFirst(projectId)) return;
    edit(projectId, { [key]: value });
  };

  const discard = () => {
    draft.discard();
    setRefused({});
    setFleetRefusal(undefined);
  };

  const firstDefault = () => changes.find((c) => fleetKeys.includes(c.key))?.key ?? FLEET_MODEL;

  const saveFleet = async (): Promise<{ landed: Values; refusal?: Refusal }> => {
    if (!changes.some((c) => fleetKeys.includes(c.key))) return { landed: {} };
    if (!factoryAccess.editable) return { landed: {}, refusal: { key: FLEET_MODEL, message: factoryAccess.reason } };
    if (!defaultsAccess.editable && changes.some((c) => [FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY].includes(c.key))) return { landed: {}, refusal: { key: FLEET_ON, message: defaultsAccess.reason } };
    try {
      const answer = await saveFactorySettings(
        {
          paused: fleet.paused,
          pool: fleet.pool ?? "ignore",
          model: String(values[FLEET_MODEL]).trim(),
          effort: String(values[FLEET_EFFORT]).trim(),
          max_runs: fleet.max_runs,
          max_gates: fleet.max_gates,
          poll_seconds: fleet.poll_seconds,
          feedback_seconds: fleet.feedback_seconds,
          ...codexSent(codexTexts(fleet.codex), false),
          ...(changes.some((c) => [FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY].includes(c.key)) ? { project_defaults: { login: String(values[FLEET_LOGIN]).trim(), on: values[FLEET_ON] === true, priority: String(values[FLEET_PRIORITY]) as Priority } } : {}),
        },
        fleet.codex,
        fleet.project_defaults,
      );
      setFleetAnswer({ value: answer, seq: state.settings.seq });
      const kept = answer.project_defaults;
      return { landed: { [FLEET_MODEL]: answer.model, [FLEET_EFFORT]: answer.effort, ...(kept ? { [FLEET_LOGIN]: kept.login, [FLEET_ON]: kept.on, [FLEET_PRIORITY]: kept.priority } : {}) } };
    } catch (e) {
      const named = refusedField(e, ["model", "effort", "project_defaults"]);
      return { landed: {}, refusal: { key: named === "effort" ? FLEET_EFFORT : named === "project_defaults" ? FLEET_ON : FLEET_MODEL, message: e instanceof Error ? e.message : "The defaults were not saved." } };
    }
  };

  const save = async (): Promise<Refusal[]> => {
    const changedKeys = changes.map((c) => c.key);
    const plan = planSave(values, changedKeys);
    const changed = projects.filter((p) => plan.of[p.id]);
    const sent = { ...edits };
    const land = send([...fleetKeys, ...changed.flatMap((p) => [...factoryKeys(p.id), ...hostKeys(p.id)])].filter((key) => key in sent));
    type Outcome = { factory?: ProjectFactory; host?: HostView; refusal?: ProjectRefusal };
    const saveOne = async (p: Project, waiting: Followed[]): Promise<Outcome> => {
      const sentValue = (setting: Followed) => (waiting.includes(setting) ? now : values)[settingKey[setting](p.id)];
      const touched = (keys: string[]) => changes.some((c) => keys.includes(c.key));
      const factoryChanged = touched(factoryKeys(p.id));
      const storedFactory = savedOf(p.id) ?? FACTORY_OFF;
      const storedHost = hostOf(p.id) ?? hostView(undefined);
      const vimsEdited = touched([keyVims(p.id)]);
      const hostChanged = touched(hostKeys(p.id));
      const outcome: Outcome = {};
      const lockedKey = (keys: string[]) => keys.find((key) => key in sent) ?? keys[0];
      if (factoryChanged && !factoryAccess.editable) return { refusal: { key: lockedKey(factoryKeys(p.id)), message: factoryAccess.reason } };
      if (hostChanged && !hostAccess.editable) return { refusal: { key: lockedKey(hostKeys(p.id)), message: hostAccess.reason } };
      if (touched([keyModel(p.id), keyEffort(p.id)]) && !modelAccess.editable) return { refusal: { key: lockedKey([keyModel(p.id), keyEffort(p.id)]), message: modelAccess.reason } };
      if (touched([keyBuilder(p.id)]) && !builderAccess.editable) return { refusal: { key: keyBuilder(p.id), message: builderAccess.reason } };
      if (touched([keyCouncil(p.id)]) && !councilAccess.editable) return { refusal: { key: keyCouncil(p.id), message: councilAccess.reason } };
      if (touched([keyCouncilFirst(p.id)]) && !councilFirstAccess.editable) return { refusal: { key: keyCouncilFirst(p.id), message: councilFirstAccess.reason } };
      if (touched(followKeys(p.id)) && !defaultsAccess.editable) return { refusal: { key: keyOn(p.id), message: defaultsAccess.reason } };
      const sendFactory = async (): Promise<boolean> => {
        try {
          outcome.factory = await saveProjectFactory(
            p.id,
            {
              ...(touched([keyOn(p.id)]) ? factorySwitch(storedFactory, sentValue("on") === true) : { on: storedFactory.on, paused: storedFactory.paused }),
              logins: parseLogins(String(sentValue("login"))),
              ...(changes.some((c) => c.key === keyDirector(p.id)) ? { director: String(values[keyDirector(p.id)]).trim() } : {}),
              ...(touched([keyMergeQueue(p.id)]) ? { merge_queue: String(values[keyMergeQueue(p.id)]) as MergeQueue } : {}),
              ...(touched([keyReleaseManager(p.id)]) ? { release_manager: values[keyReleaseManager(p.id)] === true } : {}),
              ...(changes.some((c) => c.key === keyMachines(p.id)) ? { machines: splitIds(values[keyMachines(p.id)]) } : {}),
              ...(changes.some((c) => c.key === keyModel(p.id)) ? { model: String(values[keyModel(p.id)]) } : {}),
              ...(changes.some((c) => c.key === keyEffort(p.id)) ? { effort: String(values[keyEffort(p.id)]) } : {}),
              ...(touched([keyBuilder(p.id)]) ? { builder: String(values[keyBuilder(p.id)]) } : {}),
              ...(touched([keyCouncil(p.id)]) ? { council_gate: String(values[keyCouncil(p.id)]) } : {}),
              ...(touched([keyCouncilFirst(p.id)]) ? { council_first: values[keyCouncilFirst(p.id)] === true } : {}),
              ...(seeded && defaultsAccess.editable ? { follows: followsSent(p.id, now, values, changedKeys, waiting) } : {}),
            },
            touched([keyPriority(p.id), keyFollows(p.id, "priority")]) ? (String(sentValue("priority")) as Priority) : undefined,
            { priority: String(now[keyPriority(p.id)]) as Priority, director: String(now[keyDirector(p.id)]), merge_queue: String(now[keyMergeQueue(p.id)]) as MergeQueue, machines: splitIds(now[keyMachines(p.id)]), model: String(now[keyModel(p.id)]), effort: String(now[keyEffort(p.id)]), builder: String(now[keyBuilder(p.id)]), council_gate: String(now[keyCouncil(p.id)]), council_first: now[keyCouncilFirst(p.id)] === true },
          );
          return true;
        } catch (e) {
          const field = factoryRefusalField(e instanceof ApiError ? e.field : undefined);
          const edited = factoryKeys(p.id).filter((key) => key in sent);
          const key = field ? { logins: keyLogins, on: keyOn, paused: keyOn, priority: keyPriority, director: keyDirector, merge_queue: keyMergeQueue, release_manager: keyReleaseManager, machines: keyMachines, model: keyModel, effort: keyEffort, builder: keyBuilder, council_gate: keyCouncil, council_first: keyCouncilFirst, follows: keyOn }[field](p.id) : edited.includes(keyLogins(p.id)) ? keyLogins(p.id) : (edited[0] ?? keyOn(p.id));
          outcome.refusal = { key, message: e instanceof Error ? e.message : "The factory setting was not saved." };
          return false;
        }
      };
      const sendHost = async (): Promise<boolean> => {
        try {
          const answer = hostView(
            await saveProjectHost(p.id, { ...(vimsEdited ? overflowSwitch(values[keyVims(p.id)] === true) : { on: storedHost.on, paused: storedHost.paused }), template: String(values[keyTemplate(p.id)]), gate_template: String(values[keyGate(p.id)]) }),
          );
          outcome.host = { ...answer, login: answer.login || (hostOf(p.id)?.login ?? "") };
          return true;
        } catch (e) {
          const message = e instanceof Error ? withoutMachine(e.message) : "The Vims setting was not saved.";
          const field = hostRefusalField(e instanceof ApiError ? e.field : undefined);
          outcome.refusal = field === "login" ? { vimsLogin: true, message } : { key: field && hostRefusalKey[field](p.id), message, runs: e instanceof ApiError ? e.runs : undefined };
          return false;
        }
      };
      const steps = [factoryChanged && sendFactory, hostChanged && sendHost].filter((step): step is () => Promise<boolean> => step !== false);
      if (vimsEdited && values[keyVims(p.id)] === false) steps.reverse();
      for (const step of steps) if (!(await step())) break;
      return outcome;
    };
    const saveAll = async (ids: string[], defaultsSaved: boolean) =>
      Promise.all(
        changed
          .filter((p) => ids.includes(p.id))
          .map(async (p) => {
            const waiting = defaultsSaved ? [] : plan.of[p.id].taking;
            return { p, waiting, result: await saveOne(p, waiting) };
          }),
      );
    const before = await saveAll(plan.beforeDefaults, false);
    const heldUp = before.find(({ result }) => result.refusal && !result.factory);
    const fleetSaved = heldUp ? { landed: {}, refusal: { key: firstDefault(), message: `The defaults were not saved, as ${heldUp.p.name} would have followed them: its override was not saved.` } } : await saveFleet();
    const after = await (fleetSaved.refusal ? saveAll(plan.defaultsRefused, false) : saveAll(plan.afterDefaults, true));
    const results = [...before, ...after];
    const refusals: Refusal[] = fleetSaved.refusal ? [fleetSaved.refusal] : [];
    setFleetRefusal(fleetSaved.refusal);
    const nextRefused: Record<string, ProjectRefusal> = {};
    const kept: Record<string, ProjectFactory> = {};
    const keptHost: Record<string, HostView> = {};
    const landed: Values = { ...fleetSaved.landed };
    results.forEach(({ p, waiting, result }) => {
      if (result.refusal) {
        nextRefused[p.id] = result.refusal;
        refusals.push(result.refusal);
      }
      if (result.factory) {
        kept[p.id] = result.factory;
        Object.assign(landed, flat(p.id, result.factory));
        for (const key of keysOf(p.id, waiting)) delete landed[key];
      }
      if (result.host) {
        keptHost[p.id] = result.host;
        Object.assign(landed, flatHost(p.id, result.host));
      }
    });
    for (const { p, result } of after) {
      const first = kept[p.id];
      if (!first || !result.refusal || result.factory || fleetSaved.refusal) continue;
      const taken = plan.of[p.id].overridesWithTheNew;
      kept[p.id] = { ...first, follows: { ...first.follows!, ...Object.fromEntries(taken.map((setting) => [setting, true])) } };
      for (const key of keysOf(p.id, taken)) delete landed[key];
    }
    setAnsweredHost((a) => ({ ...a, ...Object.fromEntries(Object.entries(keptHost).map(([pid, value]) => [pid, { value, seq: state.settings.seq }])) }));
    const prior = answered;
    setAnswered((a) => ({ ...a, ...Object.fromEntries(Object.entries(kept).map(([pid, value]) => [pid, keepAnswer(prior[pid], value, context?.[pid] ?? FACTORY_OFF)])) }));
    setRefused((r) => ({ ...r, ...nextRefused }));
    land(landed);
    if (Object.keys(kept).length > 0 || Object.keys(fleetSaved.landed).length > 0) void client.invalidateQueries({ queryKey: factoryKey });
    return refusals;
  };

  const defaults: Defaults = { login: String(values[FLEET_LOGIN]), on: values[FLEET_ON] === true, priority: String(values[FLEET_PRIORITY]) as Priority, model: String(values[FLEET_MODEL]), effort: String(values[FLEET_EFFORT]) };
  const valueOf = (pid: string, setting: Setting, from: Values = values) => String(from[settingKey[setting](pid)]);
  const reasonOf = (access: Access) => (access.editable ? undefined : access.reason);
  const builderLock = reasonOf(factoryAccess) ?? reasonOf(builderAccess);
  const councilLock = reasonOf(factoryAccess) ?? reasonOf(councilAccess);
  const councilFirstLock = reasonOf(factoryAccess) ?? reasonOf(councilFirstAccess);
  const councilDefault = String(state.settings?.council?.gate ?? "off");
  const hasDefault = (setting: Setting) => !followed(setting) || seeded;
  const defaultLock = (setting: Setting) => (followed(setting) ? (reasonOf(defaultsAccess) ?? (seeded ? undefined : UNSEEDED)) : undefined);
  const lockOf = (setting: Setting, forAll: boolean): string | undefined =>
    reasonOf(factoryAccess) ?? (forAll ? defaultLock(setting) : !followed(setting) ? reasonOf(modelAccess) : seeded ? reasonOf(defaultsAccess) : undefined);
  const followLock = (setting: Setting) => lockOf(setting, false) ?? defaultLock(setting);
  const isChanged = (key: string) => changes.some((c) => c.key === key);
  const isStale = (key: string) => stale.includes(key);
  const changedLine = (key: string) => (isStale(key) ? `This changed elsewhere, to ${fields.find((f) => f.key === key)?.show?.(now[key]) ?? String(now[key])}, since you edited it.` : undefined);
  const followsIn = (pid: string, setting: Setting, from: Values) => (followed(setting) ? from[keyFollows(pid, setting)] === true : valueOf(pid, setting, from) === "");
  const followers = (setting: Setting) => projects.filter((p) => savedOf(p.id) && followsIn(p.id, setting, values)).length;
  const overridesOf = (pid: string, from: Values) => SETTINGS.filter((s) => hasDefault(s) && !followsIn(pid, s, from));
  const ownsCouncil = (pid: string, from: Values) => from[keyCouncil(pid)] !== "";
  const overridden = projects.filter((p) => savedOf(p.id) && (overridesOf(p.id, now).length > 0 || ownsCouncil(p.id, now))).length;
  const markOf = (key: string) => changeMark({ changed: isChanged(key), stale: isStale(key) });

  const setDefault = (setting: Setting, next: string) => {
    if (lockOf(setting, true)) return;
    setFleetRefusal(undefined);
    draft.set({ [fleetKeyOf[setting]]: setting === "on" ? next === "true" : next });
  };

  const shownOf = (pid: string, setting: Setting) => {
    const v = valueOf(pid, setting);
    if (followsIn(pid, setting, values)) return "";
    return settingText(setting, v);
  };

  const fromDefault = (pid: string, setting: Setting): Values => {
    const key = settingKey[setting](pid);
    if (!followed(setting)) return { [key]: "" };
    const flag = keyFollows(pid, setting);
    return { [flag]: true, [key]: now[flag] === true ? now[key] : defaults[setting] };
  };

  const override = (p: Project, setting: Setting) => {
    if (lockOf(setting, false)) return;
    edit(p.id, followed(setting) ? { [keyFollows(p.id, setting)]: false } : { [settingKey[setting](p.id)]: defaults[setting] });
  };

  const resetsCouncil = (p: Project, source: CouncilSource) => source !== "file" && ownsCouncil(p.id, values);
  const resetLock = (p: Project, source: CouncilSource) => overridesOf(p.id, values).some((s) => followLock(s)) || (resetsCouncil(p, source) && (source === "unread" || !!councilLock));

  const toDefault = (p: Project, setting: Setting) => {
    if (followLock(setting)) return;
    edit(p.id, fromDefault(p.id, setting));
  };

  const resetAll = (p: Project, source: CouncilSource) => {
    if (resetLock(p, source)) return;
    edit(p.id, Object.assign({}, ...overridesOf(p.id, values).map((s) => fromDefault(p.id, s)), resetsCouncil(p, source) ? { [keyCouncil(p.id)]: "" } : {}));
  };

  return { factoryAccess, hostAccess, factoryReason, hostReason, refused, fleetRefusal, nameOf, hostOf, savedOf, seeded, now, values, changes, stale, set, discard, save, look, defaults, valueOf, hasDefault, lockOf, followLock, builderLock, councilLock, councilFirstLock, councilDefault, ownsCouncil, isChanged, isStale, changedLine, followsIn, followers, overridesOf, overridden, markOf, setDefault, shownOf, override, resetLock, toDefault, resetAll };
}
