import type { Piece } from "./paint";
import type { Tone } from "./syntax";

const tones: Record<Tone, string> = {
  keyword: "text-violet-300",
  call: "text-amber-200",
  type: "text-sky-300",
  string: "text-orange-300",
  number: "text-emerald-300",
  comment: "text-neutral-500 italic",
  heading: "text-sky-300 font-semibold",
};

const changed = { added: "bg-emerald-400/25", removed: "bg-red-400/30" };

export function CodeLine({ pieces, kind }: { pieces: Piece[]; kind: "added" | "removed" | "same" }) {
  return pieces.map((p, i) => {
    const tone = p.tone ? tones[p.tone] : undefined;
    return p.changed && kind !== "same" ? (
      <mark key={i} data-tone={p.tone} className={`rounded-[2px] ${changed[kind]} ${tone ?? "text-inherit"}`}>
        {p.text}
      </mark>
    ) : (
      <span key={i} data-tone={p.tone} className={tone}>
        {p.text}
      </span>
    );
  });
}
