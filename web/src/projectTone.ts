import type { CSSProperties } from "react";

export const chipShape = "rounded px-[5px] py-0.5 font-flow-mono text-[10px] leading-[normal] font-semibold";

const TONES = 5;

export function projectTone(id: string, projects: { id: string }[]): string {
  const at = projects.findIndex((p) => p.id === id);
  return at < 0 ? "var(--set-dim)" : `var(--set-project-${(at % TONES) + 1})`;
}

export const chipStyle = (tone: string): CSSProperties => ({ color: tone, backgroundColor: `color-mix(in srgb, ${tone} var(--set-project-fill), transparent)` });
