import { useLocation } from "@tanstack/react-router";
import { useEffect, useRef, type RefObject } from "react";
import { integrations } from "./integrations";
import { limitKeys } from "./machineLimits";

export interface Spot {
  mark: string;
  kept: boolean;
  login?: string;
}

export const gatewayKeys = { key: "gateway", management: "gateway-management" } as const;

const kept: string[] = Object.values(gatewayKeys);
const shared: string[] = [...limitKeys, "update"];
const github = "github:";

const project = "project:";

export const loginSpot = (login: string) => `${github}${login}`;

export const projectSpot = (id: string, part?: string) => `${project}${id}${part === undefined ? "" : `/${part}`}`;

function projectParts(hash: string): { id: string; part?: string } | undefined {
  const at = hash.startsWith("#") ? hash.slice(1) : hash;
  if (!at.startsWith(project)) return undefined;
  const [id, ...rest] = at.slice(project.length).split("/");
  return id ? { id, ...(rest.length > 0 && { part: rest.join("/") }) } : undefined;
}

export function readProject(hash: string): Spot | undefined {
  const at = projectParts(hash);
  return at && { mark: projectSpot(at.id), kept: false };
}

export function readProjectPart(hash: string): Spot | undefined {
  const at = projectParts(hash);
  return at?.part ? { mark: projectSpot(at.id, at.part), kept: false } : undefined;
}

export const STATUS_SPOT = "status";

export const readStatusSpot = (hash: string): Spot | undefined => readProject(hash) ?? (hash.replace(/^#/, "") === STATUS_SPOT ? { mark: STATUS_SPOT, kept: false } : undefined);

export function readSpot(hash: string): Spot | undefined {
  const at = hash.startsWith("#") ? hash.slice(1) : hash;
  if (at.startsWith(github)) {
    const login = at.slice(github.length);
    return login ? { mark: "github", kept: true, login } : undefined;
  }
  if (kept.includes(at) || integrations.some((i) => i.token === at)) return { mark: at, kept: true };
  if (shared.includes(at)) return { mark: at, kept: false };
  return undefined;
}

function glow(tone: string): Keyframe[] {
  const wash = `color-mix(in oklab, ${tone} 10%, var(--set-bg))`;
  const lit = { borderRadius: "6px", backgroundColor: wash, boxShadow: `0 0 0 8px ${wash}, 0 0 0 9px ${tone}` };
  return [
    { ...lit, offset: 0 },
    { ...lit, offset: 0.55 },
    { borderRadius: "6px", backgroundColor: "transparent", boxShadow: "0 0 0 8px transparent, 0 0 0 9px transparent", offset: 1 },
  ];
}

export function land(root: HTMLElement, spot: Spot): HTMLElement | undefined {
  const marked = (name: string) => root.querySelector<HTMLElement>(`[data-land="${name}"]`);
  const locked = spot.kept ? marked("locked") : null;
  const target = locked ?? marked(spot.mark);
  if (!target) return undefined;
  const still = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  const box = target.closest<HTMLElement>("[data-row]") ?? target;
  box.scrollIntoView?.({ block: "center", behavior: still ? "auto" : "smooth" });
  const control = target.matches("input, select, button") ? target : (target.querySelector<HTMLElement>("input[type=password], [role=radio][aria-checked=true]:not(:disabled)") ?? target.querySelector<HTMLElement>("input, select, button:not(:disabled):not([data-term]):not([data-dismissal]):not([data-step])"));
  if (control) control.focus({ preventScroll: true });
  else {
    if (!target.hasAttribute("tabindex")) target.tabIndex = -1;
    target.focus({ preventScroll: true });
  }
  if (!still) box.animate?.(glow(locked ? "var(--set-warn)" : "var(--set-accent)"), { duration: 2200, easing: "ease-out" });
  return target;
}

export function useLanding(root: RefObject<HTMLElement | null>, page: string, read: (hash: string) => Spot | undefined = readSpot): Spot | undefined {
  const hash = useLocation({ select: (l) => l.hash });
  const entry = useLocation({ select: (l) => l.state.__TSR_key });
  const spot = read(hash);
  const landed = useRef<{ at: string; on: HTMLElement } | undefined>(undefined);
  useEffect(() => {
    const at = `${page}#${hash}@${entry ?? ""}`;
    const was = landed.current;
    if (!spot || !root.current) return;
    if (was?.at === at && (was.on.dataset.land !== "locked" || was.on.isConnected)) return;
    const on = land(root.current, spot);
    if (on) landed.current = { at, on };
  });
  return spot;
}
