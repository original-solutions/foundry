import type { Theme } from "./theme";

const nav = [
  { title: "w-[11cqw]", line: "w-[15cqw]" },
  { title: "w-[9cqw]", line: "w-[12cqw]" },
  { title: "w-[12cqw]", line: "w-[10cqw]" },
  { title: "w-[8cqw]", line: "w-[13cqw]" },
];

const browser = [
  { title: "w-[12cqw]", line: "w-[9cqw]", open: false },
  { title: "w-[13cqw]", line: "w-[5cqw]", open: true },
];

const rows: { title: string; line: string; control: "on" | "off" | "chip" }[] = [
  { title: "w-[17cqw]", line: "w-[31cqw]", control: "on" },
  { title: "w-[13cqw]", line: "w-[26cqw]", control: "off" },
  { title: "w-[20cqw]", line: "w-[22cqw]", control: "chip" },
  { title: "w-[15cqw]", line: "w-[28cqw]", control: "on" },
];

function NavItem({ title, line, open = false }: { title: string; line: string; open?: boolean }) {
  return (
    <span className={`flex flex-col gap-[0.8cqw] rounded-[0.8cqw] px-[1.4cqw] py-[1cqw] ${open ? "bg-(--set-raised)" : ""}`}>
      <span className={`h-[1.1cqw] rounded-full ${title} ${open ? "bg-(--set-text)" : "bg-(--set-muted)"}`} />
      <span className={`h-[0.7cqw] rounded-full bg-(--set-dim) opacity-70 ${line}`} />
    </span>
  );
}

function Control({ kind }: { kind: "on" | "off" | "chip" }) {
  if (kind === "chip") {
    return (
      <span className="flex h-[2.6cqw] w-[9cqw] items-center justify-center rounded-full border-[0.25cqw] border-(--set-ok)">
        <span className="h-[0.8cqw] w-[5cqw] rounded-full bg-(--set-ok)" />
      </span>
    );
  }
  const on = kind === "on";
  return (
    <span className={`flex h-[2.8cqw] w-[5cqw] items-center rounded-full p-[0.4cqw] ${on ? "justify-end bg-(--set-accent)" : "bg-(--set-raised)"}`}>
      <span className={`aspect-square h-full rounded-full ${on ? "bg-(--set-on-accent)" : "bg-(--set-dim)"}`} />
    </span>
  );
}

export function ThemePreview({ look }: { look: Theme }) {
  return (
    <span data-look={look} aria-hidden="true" className="@container block max-[719px]:hidden">
      <span className="flex aspect-[16/9] flex-col overflow-hidden bg-(--set-bg)">
        <span className="flex h-[7.5cqw] shrink-0 items-center gap-[2cqw] border-b border-(--flow-border) bg-(--flow-bg) px-[3cqw]">
          <span className="aspect-square h-[2.6cqw] rounded-[0.5cqw] border-[0.35cqw] border-(--flow-accent)" />
          <span className="h-[1.4cqw] w-[9cqw] rounded-full bg-(--flow-text)" />
          <span className="ml-[1cqw] h-[1cqw] w-[5cqw] rounded-full bg-(--flow-muted)" />
          <span className="h-[1cqw] w-[6cqw] rounded-full bg-(--flow-muted)" />
          <span className="h-[1cqw] w-[5cqw] rounded-full bg-(--flow-text)" />
          <span className="ml-auto h-[3.6cqw] w-[20cqw] rounded-[0.8cqw] border border-(--flow-border) bg-(--flow-card)" />
          <span className="h-[3.6cqw] w-[10cqw] rounded-[0.8cqw] bg-(--flow-accent)" />
        </span>
        <span className="flex min-h-0 flex-1">
          <span className="flex w-[27cqw] shrink-0 flex-col gap-[0.6cqw] border-r border-(--set-border) px-[1.6cqw] py-[2.4cqw]">
            <span className="mb-[0.6cqw] ml-[1.4cqw] h-[0.7cqw] w-[5cqw] rounded-full bg-(--set-dim)" />
            {nav.map((item, at) => (
              <NavItem key={at} {...item} />
            ))}
            <span className="mt-[1.4cqw] mb-[0.6cqw] ml-[1.4cqw] h-[0.7cqw] w-[9cqw] rounded-full bg-(--set-dim)" />
            {browser.map((item, at) => (
              <NavItem key={at} {...item} />
            ))}
          </span>
          <span className="flex min-w-0 flex-1 flex-col px-[5cqw] py-[3.4cqw]">
            <span className="h-[2cqw] w-[19cqw] rounded-full bg-(--set-text)" />
            <span className="mt-[2.4cqw] h-[0.9cqw] w-[38cqw] rounded-full bg-(--set-dim)" />
            <span className="mt-[2.4cqw] flex flex-col rounded-[1.2cqw] border border-(--set-border) bg-(--set-card)">
              {rows.map((row, at) => (
                <span key={at} className={`flex items-center justify-between gap-[2cqw] px-[2.6cqw] py-[2.2cqw] ${at < rows.length - 1 ? "border-b border-(--set-border)" : ""}`}>
                  <span className="flex flex-col gap-[1cqw]">
                    <span className={`h-[1.3cqw] rounded-full bg-(--set-text) ${row.title}`} />
                    <span className={`h-[0.8cqw] rounded-full bg-(--set-muted) ${row.line}`} />
                  </span>
                  <Control kind={row.control} />
                </span>
              ))}
            </span>
          </span>
        </span>
      </span>
    </span>
  );
}
