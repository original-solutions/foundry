export function LineCounts({ added, removed }: { added: number; removed: number | null }) {
  return (
    <>
      <span className="text-emerald-400">+{added}</span> <span className={removed ? "text-red-400" : "text-neutral-600"}>−{removed}</span>
    </>
  );
}
