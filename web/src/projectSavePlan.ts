import type { FollowsAsk } from "./generated/rest";
import { parseLogins, sameLogins } from "./projectApi";

export type Values = Record<string, boolean | string>;
export type Followed = "login" | "on" | "priority";

export const FOLLOWED: Followed[] = ["login", "on", "priority"];
export const FLEET_LOGIN = "fleet:login";
export const FLEET_ON = "fleet:on";
export const FLEET_PRIORITY = "fleet:priority";
export const keyLogins = (id: string) => `${id}:logins`;
export const keyOn = (id: string) => `${id}:on`;
export const keyPriority = (id: string) => `${id}:priority`;
export const keyFollows = (id: string, setting: Followed) => `${id}:follows_${setting}`;

const valueKey: Record<Followed, (id: string) => string> = { login: keyLogins, on: keyOn, priority: keyPriority };
const defaultKey: Record<Followed, string> = { login: FLEET_LOGIN, on: FLEET_ON, priority: FLEET_PRIORITY };

export const keysOf = (id: string, settings: Followed[]): string[] => settings.flatMap((setting) => [keyFollows(id, setting), valueKey[setting](id)]);

interface ProjectPlan {
  taking: Followed[];
  overridesTheNew: Followed[];
  overridesWithTheNew: Followed[];
  onlyTaking: boolean;
}

export interface SavePlan {
  of: Record<string, ProjectPlan>;
  beforeDefaults: string[];
  afterDefaults: string[];
  defaultsRefused: string[];
}

export function planSave(values: Values, changed: string[]): SavePlan {
  const isChanged = new Set(changed);
  const ids = [...new Set(changed.map((key) => key.slice(0, key.lastIndexOf(":"))))].filter((id) => id !== "fleet");
  const planOf = (id: string): ProjectPlan => {
    const moving = FOLLOWED.filter((setting) => isChanged.has(defaultKey[setting]) && isChanged.has(keyFollows(id, setting)));
    const follows = (setting: Followed) => values[keyFollows(id, setting)] === true;
    const equalsNew = (setting: Followed) => {
      const [own, next] = [String(values[valueKey[setting](id)]), String(values[defaultKey[setting]])];
      return setting === "login" ? sameLogins(parseLogins(own), parseLogins(next)) : own === next;
    };
    const taking = moving.filter(follows);
    const overriding = moving.filter((setting) => !follows(setting));
    const takingKeys = keysOf(id, taking);
    return {
      taking,
      overridesTheNew: overriding.filter((setting) => !equalsNew(setting)),
      overridesWithTheNew: overriding.filter(equalsNew),
      onlyTaking: changed.every((key) => !key.startsWith(`${id}:`) || takingKeys.includes(key)),
    };
  };
  const of = Object.fromEntries(ids.map((id) => [id, planOf(id)]));
  const first = (id: string) => of[id].overridesTheNew.length > 0;
  return {
    of,
    beforeDefaults: ids.filter(first),
    afterDefaults: ids.filter((id) => !first(id) || of[id].overridesWithTheNew.length > 0 || of[id].taking.length > 0),
    defaultsRefused: ids.filter((id) => !first(id) && !of[id].onlyTaking),
  };
}

export function followsSent(id: string, now: Values, values: Values, changed: string[], waiting: Followed[]): FollowsAsk {
  const named: FollowsAsk = {};
  for (const setting of FOLLOWED) {
    if (waiting.includes(setting)) continue;
    const flag = keyFollows(id, setting);
    if (changed.includes(flag) || now[flag] === true) named[setting] = values[flag] === true;
  }
  return named;
}
