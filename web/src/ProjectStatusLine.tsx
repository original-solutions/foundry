import { statusLine, type StatusTone, type StatusWords } from "./projectStatus";

const TONE: Record<StatusTone, { dot: string; text: string }> = {
  busy: { dot: "bg-(--set-accent)", text: "text-(--set-text)" },
  quiet: { dot: "bg-(--set-dim)", text: "text-(--set-muted)" },
  stopped: { dot: "bg-(--set-err)", text: "text-(--set-err)" },
  problem: { dot: "bg-(--set-err)", text: "text-(--set-err)" },
};

export function ProjectStatusLine({ id, words, className = "" }: { id: string; words: StatusWords | undefined; className?: string }) {
  if (!words) return null;
  const line = statusLine(words);
  const tone = TONE[words.tone];
  return (
    <span className={`flex min-w-0 items-center gap-2 text-xs ${className}`}>
      <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${tone.dot}`} />
      <span id={id} className={`min-w-0 truncate ${tone.text}`} title={line}>
        {line}
      </span>
    </span>
  );
}
