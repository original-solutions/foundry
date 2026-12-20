import type { RunRuling } from "../generated/wire";
import { LucideExternalLink } from "./icons";

const WORDS: Record<string, string> = { wrong: "Wrong", stands: "Stands", unsure: "Unsure" };

const TONE: Record<string, string> = { wrong: "text-(--flow-ok)", stands: "text-(--flow-err)", unsure: "text-(--flow-warn)" };

function Row({ label, children }: { label: string; children: string }) {
  return (
    <div className="flex items-start gap-3 border-b border-(--flow-border) px-0.5 py-[9px]">
      <dt className="w-24 shrink-0 text-[12px] text-(--flow-muted)">{label}</dt>
      <dd className="min-w-0 break-words text-[12px] text-(--flow-text)">{children}</dd>
    </div>
  );
}

export function ArbiterPart({ ruling }: { ruling: RunRuling }) {
  const findings = ruling.findings ?? [];
  return (
    <section aria-label="Director ruling" className="flex w-full flex-col pt-3 leading-[normal]">
      <h3 className="text-[11px] font-semibold tracking-wider text-(--flow-muted)">DIRECTOR · RULING</h3>
      <dl className="flex w-full flex-col">
        <Row label="Ruling">{String(ruling.k)}</Row>
        <Row label="Disputed">{ruling.ids.join(", ")}</Row>
        {ruling.machine !== "" && <Row label="Session">{`${ruling.workspace} · ${ruling.machine}`}</Row>}
        {ruling.login !== undefined && <Row label="Rules as">{ruling.login}</Row>}
      </dl>
      {findings.length === 0 ? (
        <p className="pt-2 text-xs text-(--flow-muted)">{ruling.could_not_rule ? "The Director could not rule" : "Ruling in progress"}</p>
      ) : (
        <>
          <p className="pt-2 text-[11px] text-(--flow-dim)">unverified text from the Director's session</p>
          <ul className="flex flex-col">
            {findings.map((finding) => (
              <li key={finding.id} className="flex flex-col gap-0.5 border-b border-(--flow-border) px-0.5 py-[9px] text-[12px]">
                <span className="flex items-center gap-2">
                  <span className="font-flow-mono text-(--flow-text)">{finding.id}</span>
                  <span className={`font-semibold ${TONE[finding.ruling] ?? "text-(--flow-text)"}`}>{WORDS[finding.ruling] ?? finding.ruling}</span>
                </span>
                <span className="break-words text-(--flow-muted)">{finding.reason}</span>
              </li>
            ))}
          </ul>
          {ruling.comment !== undefined && (
            <a href={ruling.comment} target="_blank" rel="noopener noreferrer" className="flex items-center gap-[5px] pt-2 text-xs text-(--flow-text) hover:underline">
              Comment on the pull request
              <span data-icon="external-link" aria-hidden className="shrink-0">
                <LucideExternalLink className="size-[11px]" />
              </span>
            </a>
          )}
        </>
      )}
    </section>
  );
}
