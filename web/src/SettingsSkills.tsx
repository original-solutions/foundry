import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import type { HeldLesson } from "./generated/rest";
import { plural } from "./labels";
import { listLessons, removeLesson } from "./lessonsApi";
import { button, dangerButton } from "./Modal";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { Page, type PageProps } from "./SettingsRow";
import { finds, wordsOf } from "./findSkills";
import { FindSkill, Marked } from "./SkillFinder";

const LESSON_LINES = 3;
const NO_WRITER = "No machine writes lessons. Run foundryd lessons write-here on on the machine that holds your skills source.";
const NAME_RULE = "a skill name is lowercase letters, digits and hyphens.";

const lessonsKey = ["lessons"];

interface HubRow {
  name: string;
  description: string;
  machines: string[];
}

const byName = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

function joinNames(names: string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

function hubRows(held: Record<string, MachineHeld>, nameOf: (id: string) => string): { rows: HubRow[]; aliases: Map<string, string> } {
  const rows = new Map<string, HubRow>();
  const aliases = new Map<string, string>();
  for (const id of Object.keys(held).sort()) {
    for (const s of held[id]?.hub ?? []) {
      const row = rows.get(s.name) ?? { name: s.name, description: "", machines: [] };
      if (row.description === "" && s.description !== "") row.description = s.description;
      if (!row.machines.includes(nameOf(id))) row.machines.push(nameOf(id));
      rows.set(s.name, row);
      if (s.alias && !aliases.has(s.alias)) aliases.set(s.alias, s.name);
    }
  }
  return { rows: [...rows.values()].sort((a, b) => byName(a.name, b.name)), aliases };
}

function writerLine(writers: string[]): string {
  if (writers.length === 0) return NO_WRITER;
  if (writers.length === 1) return `${writers[0]} writes them to its skills folders.`;
  if (writers.length === 2) return `${joinNames(writers)} both write lessons. Turn it off on one.`;
  return `${joinNames(writers)} all write lessons. Leave it on for one.`;
}

export function SettingsSkills({ state, machines, here }: PageProps) {
  const acting = actingCoordinator(machines, here);
  const lessonAccess = settingAccess("lesson", acting, state.protocols, state.protocol);
  const lessonReason = lessonAccess.editable ? undefined : lessonAccess.reason;
  const held = state.held ?? {};
  const nameOf = machineName(machines);
  const ids = Object.keys(held).sort();
  const { rows, aliases } = hubRows(held, nameOf);
  const names = new Set(rows.map((r) => r.name));
  const rowOf = (skill: string) => (names.has(skill) ? skill : (aliases.get(skill) ?? skill));
  const list = useQuery({ queryKey: [...lessonsKey, state.settings.seq], queryFn: listLessons, retry: false, placeholderData: (previous) => previous });
  const fresh = new Map<string, HeldLesson[]>();
  for (const lesson of list.data ?? []) {
    const name = rowOf(lesson.skill);
    fresh.set(name, [...(fresh.get(name) ?? []), lesson]);
  }
  const freshCount = [...fresh.values()].reduce((n, l) => n + l.length, 0);
  const writers = ids.filter((id) => held[id]?.writes_lessons).map(nameOf);
  const noHub = ids.filter((id) => held[id]?.hub === undefined).map(nameOf);
  const skipped = ids.filter((id) => (held[id]?.skipped ?? []).length > 0).map((id) => ({ id, line: `${nameOf(id)} skips ${held[id]!.skipped!.join(", ")}: ${NAME_RULE}` }));
  const lessonOnly = [...fresh.keys()].filter((name) => !names.has(name)).map((name) => ({ name, description: "", machines: [] }));
  const ranked = [...rows, ...lessonOnly].sort((a, b) => byName(a.name, b.name)).sort((a, b) => (fresh.has(a.name) ? 0 : 1) - (fresh.has(b.name) ? 0 : 1));

  return (
    <Page title="Skills" intro="Every skill in a machine's skills hub, named by its slash command. Lessons the fleet's sessions capture wait here until the machine with the lessons switch on writes them to its skills folders.">
      {list.isError && (
        <p role="alert" className="mt-3 text-sm text-(--set-err)">
          Could not read the lessons: {list.error.message}
        </p>
      )}
      {freshCount > 0 && (
        <section aria-label="Lessons" className="mt-4 rounded-md border border-(--set-accent)/30 bg-(--set-accent-wash) px-3 py-2.5">
          <p className="text-sm text-(--set-text)">{`${plural(freshCount, "new lesson")} in ${plural(fresh.size, "skill")}. ${writerLine(writers)}`}</p>
        </section>
      )}
      <Library rows={ranked} fresh={fresh} lessonReason={lessonReason} />
      {noHub.length > 0 && (
        <ul className="mt-4 space-y-1 text-xs text-(--set-muted)">
          {noHub.map((name) => (
            <li key={name}>{`${name} has no skills hub.`}</li>
          ))}
        </ul>
      )}
      {skipped.length > 0 && (
        <ul aria-label="Skipped" className="mt-4 space-y-1 text-xs text-(--set-warn)">
          {skipped.map(({ id, line }) => (
            <li key={id}>{line}</li>
          ))}
        </ul>
      )}
    </Page>
  );
}

function machineName(machines: MachineView[]) {
  const names = new Map(machines.map((m) => [m.id, m.name]));
  return (id: string) => names.get(id) ?? id;
}

function Library({ rows, fresh, lessonReason }: { rows: HubRow[]; fresh: Map<string, HeldLesson[]>; lessonReason: string | undefined }) {
  const [query, setQuery] = useState("");
  if (rows.length === 0) return null;
  const words = wordsOf(query);
  const shown = rows.filter((s) => finds(s, words));
  return (
    <>
      <FindSkill query={query} onQuery={setQuery} shown={shown.length} total={rows.length} />
      <ul aria-label="Library" className="mt-1">
        {shown.map((s) => (
          <LibraryRow key={s.name} row={s} words={words} lessons={fresh.get(s.name) ?? []} lessonReason={lessonReason} />
        ))}
      </ul>
    </>
  );
}

function LibraryRow({ row, words, lessons, lessonReason }: { row: HubRow; words: string[]; lessons: HeldLesson[]; lessonReason: string | undefined }) {
  const [open, setOpen] = useState(false);
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const command = useRef<HTMLElement>(null);
  useEffect(() => {
    if (copied !== "copied") return;
    const back = setTimeout(() => setCopied(null), 2000);
    return () => clearTimeout(back);
  }, [copied]);
  const any = lessons.length > 0;
  const text = `/${row.name}`;
  const firstLine = row.description.split("\n")[0];
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied("copied");
    } catch {
      const range = document.createRange();
      if (command.current) range.selectNodeContents(command.current);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setCopied("selected");
    }
  };
  return (
    <li aria-label={row.name} data-skill={row.name} className="border-b border-(--set-border) py-3.5">
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-[1_1_15rem] space-y-0.5">
          <p className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium text-(--set-text)">
            <span>
              <Marked text={row.name} words={words} />
            </span>
            <span className="text-xs font-normal text-(--set-dim)">{row.machines.length === 1 ? `${row.machines[0]} only` : row.machines.join(", ")}</span>
          </p>
          {words.length > 0 ? (
            <p className="text-xs whitespace-pre-line text-(--set-muted)">
              <Marked text={row.description} words={words} />
            </p>
          ) : (
            <p className="truncate text-xs text-(--set-muted)" title={firstLine}>
              {firstLine}
            </p>
          )}
          {any && <p className="text-xs text-(--set-accent-text)">{plural(lessons.length, "new lesson")}</p>}
          <p className="flex items-center gap-2 text-xs">
            <code ref={command} className="font-mono text-(--set-text)">
              {text}
            </code>
            <button type="button" onClick={() => void copy()} aria-label={`${copied === "copied" ? "Copied" : "Copy"} ${text}`} className={button}>
              {copied === "copied" ? "Copied" : "Copy"}
            </button>
          </p>
          {copied === "selected" && <p className="text-xs text-(--set-dim)">Selected: press Ctrl+C or ⌘C to copy it.</p>}
        </div>
        {any && (
          <div className="flex shrink-0 items-center gap-2">
            <button type="button" onClick={() => setOpen((now) => !now)} aria-expanded={open} aria-label={`${open ? "Hide" : "Show"} lessons for ${row.name}`} className={button}>
              {open ? "Hide lessons" : "Lessons"}
            </button>
          </div>
        )}
      </div>
      {any && <LockedReason reason={lessonReason} />}
      {open && any && (
        <ul aria-label="New lessons" className="mt-2 space-y-2 border-l border-(--set-border) pl-3">
          {lessons.map((l) => (
            <LessonItem key={l.id} lesson={l} reason={lessonReason} />
          ))}
        </ul>
      )}
    </li>
  );
}

function LessonItem({ lesson, reason }: { lesson: HeldLesson; reason: string | undefined }) {
  const client = useQueryClient();
  const [whole, setWhole] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const discard = useMutation({ mutationFn: () => removeLesson(lesson.id), onSuccess: () => client.invalidateQueries({ queryKey: lessonsKey }), onSettled: () => setConfirming(false) });
  const lines = lesson.text.split("\n");
  const long = lines.length > LESSON_LINES;
  const date = new Date(lesson.at).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  return (
    <li className="text-xs">
      <pre className="font-mono whitespace-pre-wrap text-(--set-text)">{whole || !long ? lesson.text : lines.slice(0, LESSON_LINES).join("\n")}</pre>
      {long && (
        <button type="button" onClick={() => setWhole((now) => !now)} className="text-(--set-accent-text) hover:underline">
          {whole ? "Show less" : "Show all"}
        </button>
      )}
      <div className="mt-1 flex flex-wrap items-center gap-2 text-(--set-dim)">
        <span>{lesson.project_name ?? "no project"}</span>
        <span>·</span>
        <span>{date}</span>
        {confirming ? (
          <>
            <button type="button" onClick={() => setConfirming(false)} disabled={discard.isPending} className={button}>
              Cancel
            </button>
            <button type="button" onClick={() => discard.mutate()} disabled={discard.isPending || reason !== undefined} className={dangerButton}>
              Discard lesson
            </button>
          </>
        ) : (
          <button
            type="button"
            onClick={() => {
              discard.reset();
              setConfirming(true);
            }}
            disabled={reason !== undefined}
            className={button}
          >
            Discard
          </button>
        )}
      </div>
      {discard.error && (
        <p role="alert" className="mt-1 text-(--set-err)">
          {discard.error.message}
        </p>
      )}
    </li>
  );
}
