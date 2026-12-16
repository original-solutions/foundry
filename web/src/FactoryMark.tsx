export function PrLink({ url, number }: { url: string; number: number }) {
  return (
    <a href={url} target="_blank" rel="noreferrer" title="Open its pull request" className="shrink-0 text-xs font-medium text-emerald-300 hover:underline">
      PR #{number}
    </a>
  );
}
