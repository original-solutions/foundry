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

export const glyphText: Record<Glyph, string> = {
  starting: "text-neutral-300",
  working: "text-sky-400",
  waiting: "text-amber-400",
  ready: "text-neutral-400",
  done: "text-neutral-400",
  failed: "text-red-400",
  stuck: "text-orange-400",
  away: "text-neutral-500",
};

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

export function StateGlyph({ glyph, still = false }: { glyph: Glyph; still?: boolean }) {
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
