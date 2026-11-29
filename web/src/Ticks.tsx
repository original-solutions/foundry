/**
 * A daemon message as a person reads it: a command or name it quotes in backticks, such as
 * "Run `foundryd secret set gateway` on it", is drawn as code, so the backticks never show and the
 * command reads as one thing to copy. A lone backtick stays as it is.
 */
export function Ticks({ text }: { text: string }) {
  const parts = text.split(/`([^`]+)`/);
  if (parts.length === 1) return text;
  return parts.map((part, i) =>
    i % 2 === 1 ? (
      <code key={i} className="rounded bg-neutral-800 px-1 font-mono text-[0.9em] text-neutral-200">
        {part}
      </code>
    ) : (
      part
    ),
  );
}
