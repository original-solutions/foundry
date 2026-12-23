export const TICK = "M4.5 8.3l2.4 2.4 4.6-5";
export const CROSS = "M5 5l6 6M11 5l-6 6";

export function StatusMark({ path, className }: { path: string; className: string }) {
  return (
    <svg data-mark viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className={`size-4 shrink-0 ${className}`}>
      <path d={path} />
    </svg>
  );
}
