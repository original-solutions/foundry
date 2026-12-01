export const markShape = "#####.#..";

export function Mark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 13 13" aria-hidden="true" data-mark className={className}>
      {[...markShape].map((cell, i) => (
        <circle key={i} cx={2 + (i % 3) * 4.5} cy={2 + Math.floor(i / 3) * 4.5} r={1.6} fill="currentColor" opacity={cell === "#" ? 1 : 0.18} />
      ))}
    </svg>
  );
}
