import type { Step } from "./api";

export function Now({ step, className = "" }: { step: Step; className?: string }) {
  const look = step.kind === "ask" ? "text-amber-300" : step.kind === "tool" ? "font-mono text-[11px] text-neutral-400" : "text-neutral-500 italic";
  return (
    <span data-now={step.kind} className={`block truncate text-xs leading-4 ${look} ${className}`}>
      {step.kind === "prompt" ? `“${step.text}”` : step.text}
    </span>
  );
}

export function Named({ name, title, step }: { name: string; title?: string; step?: Step }) {
  if (step)
    return (
      <span className="flex min-w-0 flex-1 items-baseline gap-2">
        <span className={`max-w-1/2 shrink-0 truncate ${title ? "text-neutral-500" : ""}`}>{name}</span> {title && <span className="sr-only">{title}</span>} <Now step={step} className="min-w-0 flex-1" />
      </span>
    );
  if (!title) return <span className="min-w-0 flex-1 truncate">{name}</span>;
  return (
    <span className="min-w-0 flex-1 truncate">
      <span className="text-neutral-500">{name}</span> {title}
    </span>
  );
}
