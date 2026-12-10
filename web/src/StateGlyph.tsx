import type { ReactElement } from "react";
import type { Glyph } from "./labels";
import type { Row } from "./fleet";

export const shapes: Record<Glyph, string> = {
  starting: "....#....",
  working: ".#.###.#.",
  waiting: "####.####",
  ready: "#########",
  done: "..##.#.#.",
  failed: "#.#.#.#.#",
  stuck: "#.##.##.#",
  away: "#.#...#.#",
};

export const glyphColour: Record<Glyph, { text: string; hex: string }> = {
  starting: { text: "text-neutral-300", hex: "#d4d4d4" },
  working: { text: "text-sky-400", hex: "#38bdf8" },
  waiting: { text: "text-amber-400", hex: "#fbbf24" },
  ready: { text: "text-neutral-400", hex: "#a3a3a3" },
  done: { text: "text-neutral-400", hex: "#a3a3a3" },
  failed: { text: "text-red-400", hex: "#f87171" },
  stuck: { text: "text-orange-400", hex: "#fb923c" },
  away: { text: "text-neutral-500", hex: "#737373" },
};

export const glyphText = Object.fromEntries(Object.entries(glyphColour).map(([glyph, colour]) => [glyph, colour.text])) as Record<Glyph, string>;

export const glyphFill: Record<Glyph, string> = {
  starting: "bg-neutral-400",
  working: "bg-sky-400",
  waiting: "bg-amber-400",
  ready: "bg-neutral-500",
  done: "bg-neutral-600",
  failed: "bg-red-400",
  stuck: "bg-orange-400",
  away: "bg-neutral-700",
};

const ring = [2, 1, 2, 1, 0, 1, 2, 1, 2];

function buildGlyph(glyph: Glyph, still: boolean): ReactElement {
  const shape = shapes[glyph];
  const moving = glyph === "working" && !still;
  return (
    <svg
      key={glyph}
      viewBox="0 0 13 13"
      aria-hidden="true"
      data-glyph={glyph}
      className={`size-3.25 shrink-0 motion-safe:animate-state-in ${glyphText[glyph]} ${glyph === "waiting" ? "drop-shadow-[0_0_3px_var(--color-amber-400)]" : ""}`}
    >
      {ring.map((r, i) => {
        const lit = shape[i] === "#";
        return (
          <circle
            key={i}
            cx={2 + (i % 3) * 4.5}
            cy={2 + Math.floor(i / 3) * 4.5}
            r={1.6}
            fill="currentColor"
            data-lit={lit || undefined}
            opacity={lit ? 1 : 0.18}
            className={moving ? "motion-safe:animate-ripple" : undefined}
            style={moving ? { animationDelay: `${r * 160}ms` } : undefined}
          />
        );
      })}
    </svg>
  );
}

const glyphList = Object.keys(shapes) as Glyph[];
const animatedGlyphs = Object.fromEntries(glyphList.map((g) => [g, buildGlyph(g, false)])) as Record<Glyph, ReactElement>;
const stillGlyphs = Object.fromEntries(glyphList.map((g) => [g, buildGlyph(g, true)])) as Record<Glyph, ReactElement>;

export function StateGlyph({ glyph, still = false }: { glyph: Glyph; still?: boolean }) {
  return still ? stillGlyphs[glyph] : animatedGlyphs[glyph];
}

export function StateLabel({ of, className }: { of: Pick<Row, "label" | "fullLabel">; className?: string }) {
  if (of.fullLabel === of.label) return <span className={className}>{of.label}</span>;
  return (
    <span className={className}>
      <span title={of.fullLabel} aria-hidden="true">
        {of.label}
      </span>
      <span className="sr-only">{of.fullLabel}</span>
    </span>
  );
}
