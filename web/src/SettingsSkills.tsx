import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { focusRing, outlined } from "./AccountDialog";
import { CheckIcon } from "./accountIcons";
import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { LucideCopy, LucideSparkles } from "./flow/icons";
import type { HeldLesson } from "./generated/rest";
import { listed, plural } from "./labels";
import { listLessons, removeLesson } from "./lessonsApi";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { Page, type PageProps } from "./SettingsRow";
import { finds, wordsOf } from "./findSkills";
import { FindSkill, Marked } from "./SkillFinder";
import { useCopyCommand } from "./useCopyCommand";

const LESSON_LINES = 3;
const NO_WRITER = "No machine writes lessons yet. To have them written to your skills automatically, run this once on the machine that holds your skills source:";
const WRITE_HERE = "foundryd lessons write-here on";
const AFTER_WRITE_HERE = "From then on, that machine adds each new lesson to the skill's references/field-lessons.md by itself. It never commits.";
const SELECTED = "Selected: press Ctrl+C or ⌘C to copy it.";
const NAME_RULE = "a skill name is lowercase letters, digits and hyphens.";

const INTRO = "Named by slash command. Claude sessions use their own machine's skills.";
const rowShape = `h-[26px] shrink-0 rounded-md px-[9px] text-xs leading-[normal] font-semibold disabled:opacity-50 ${focusRing}`;
const rowButton = `${rowShape} text-(--set-text) ${outlined} enabled:hover:bg-(--set-raised)`;
const dangerRowButton = `${rowShape} text-(--set-err) outline -outline-offset-[0.5px] outline-(--set-err) enabled:hover:bg-(--set-err)/10`;

const lessonsKey = ["lessons"];

interface HubRow {
  name: string;
  description: string;
  machines: string[];
}

const byName = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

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
  if (writers.length === 2) return `${listed(writers)} both write lessons. Turn it off on one.`;
  return `${listed(writers)} all write lessons. Leave it on for one.`;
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
  const ranked = [...rows, ...lessonOnly].sort((a, b) => byName(a.name, b.name)).sort((a, b) => (fresh.get(b.name)?.length ?? 0) - (fresh.get(a.name)?.length ?? 0));

  return (
    <div className="isolate md:-mt-px [&>section>header]:relative [&>section>header]:z-20">
      <Page title="Skills" intro={INTRO}>
        <div className="@container">
          <div className="-mt-1 flex flex-col gap-5">
            {list.isError && (
              <p role="alert" className="text-[13px] leading-[18px] text-(--set-err)">
                Could not read the lessons: {list.error.message}
              </p>
            )}
            {freshCount > 0 && (
              <div className={`flex flex-col gap-2 rounded-[13px] bg-(--set-card) px-[15px] py-[15px] leading-[normal] @3xl:flex-row @3xl:items-center @3xl:gap-3 @3xl:rounded-lg @3xl:bg-(--set-accent-wash) @3xl:px-3.5 @3xl:py-3 @3xl:outline-(--flow-accent-line) ${outlined}`}>
                <LucideSparkles className={`hidden size-[15px] shrink-0 text-(--set-accent-text) @3xl:block [&_path]:fill-current ${writers.length === 0 ? "self-start" : ""}`} />
                <p className="text-[13px] text-(--set-muted) @3xl:hidden">{plural(ranked.length, "skill")}</p>
                <section aria-label="Lessons" className="min-w-0 flex-1">
                  <p className="flex flex-col gap-2 @3xl:gap-0.5">
                    <span className="text-[22px] text-(--set-text) @3xl:text-[13px] @3xl:font-semibold">{`${plural(freshCount, "new lesson")} in ${plural(fresh.size, "skill")}.`}</span>{" "}
                    <span className="text-[13px] leading-[17px] text-(--set-muted) @3xl:text-xs @3xl:leading-[normal]">{writerLine(writers)}</span>
                  </p>
                  {writers.length === 0 && <WriteHereCommand />}
                </section>
              </div>
            )}
            <Library rows={ranked} fresh={fresh} lessonsRead={list.data !== undefined} lessonReason={lessonReason} />
            {noHub.length > 0 && (
              <ul className="space-y-1 text-xs text-(--set-muted)">
                {noHub.map((name) => (
                  <li key={name}>{`${name} has no skills hub.`}</li>
                ))}
              </ul>
            )}
            {skipped.length > 0 && (
              <ul aria-label="Skipped" className="space-y-1 text-xs text-(--set-warn)">
                {skipped.map(({ id, line }) => (
                  <li key={id}>{line}</li>
                ))}
              </ul>
            )}
          </div>
        </div>
      </Page>
    </div>
  );
}

function machineName(machines: MachineView[]) {
  const names = new Map(machines.map((m) => [m.id, m.name]));
  return (id: string) => names.get(id) ?? id;
}

function Library({ rows, fresh, lessonsRead, lessonReason }: { rows: HubRow[]; fresh: Map<string, HeldLesson[]>; lessonsRead: boolean; lessonReason: string | undefined }) {
  const [query, setQuery] = useState("");
  if (rows.length === 0) return null;
  const words = wordsOf(query);
  const shown = rows.filter((s) => finds(s, words));
  return (
    <>
      <FindSkill query={query} onQuery={setQuery} shown={shown.length} total={rows.length} />
      {shown.length === 0 && <p className="text-[13px] leading-[18px] text-(--set-muted)">{`No skill matches "${query.trim()}".`}</p>}
      <ul aria-label="Library" className={`rounded-xl bg-(--set-card) @3xl:rounded-[10px] @3xl:bg-transparent ${shown.length > 0 ? outlined : ""}`}>
        {shown.map((s) => (
          <LibraryRow key={s.name} row={s} words={words} lessons={fresh.get(s.name) ?? []} lessonsRead={lessonsRead} lessonReason={lessonReason} />
        ))}
      </ul>
    </>
  );
}

function useBriefCopy() {
  const { copied, command, copy, forget } = useCopyCommand();
  useEffect(() => {
    if (copied !== "copied") return;
    const back = setTimeout(forget, 2000);
    return () => clearTimeout(back);
  }, [copied, forget]);
  return { copied, command, copy };
}

function WriteHereCommand() {
  const { copied, command, copy } = useBriefCopy();
  const label = copied === "copied" ? "Copied" : "Copy";
  return (
    <div className="mt-2.5 flex flex-col items-start gap-2 text-[13px] leading-[17px] text-(--set-muted) @3xl:text-xs @3xl:leading-[normal]">
      <div data-testid="lessons-command" className={`flex max-w-full min-w-0 items-center gap-2.5 rounded-lg bg-(--set-raised) py-1.5 pr-1.5 pl-2.5 ${outlined}`}>
        <code ref={command} className="min-w-0 font-flow-mono text-xs wrap-anywhere text-(--set-text) @3xl:text-[13px]">
          {WRITE_HERE}
        </code>
        <button type="button" onClick={() => void copy(WRITE_HERE)} aria-label={`${label} ${WRITE_HERE}`} className={`${rowButton} bg-(--set-card)`}>
          {label}
        </button>
      </div>
      {copied === "selected" && <p>{SELECTED}</p>}
      <p>{AFTER_WRITE_HERE}</p>
    </div>
  );
}

function LibraryRow({ row, words, lessons, lessonsRead, lessonReason }: { row: HubRow; words: string[]; lessons: HeldLesson[]; lessonsRead: boolean; lessonReason: string | undefined }) {
  const [open, setOpen] = useState(false);
  const { copied, command, copy } = useBriefCopy();
  const any = lessons.length > 0;
  const text = `/${row.name}`;
  const firstLine = row.description.split("\n")[0];
  return (
    <li aria-label={row.name} data-skill={row.name} className="-mb-[0.5px] ml-3.5 border-b border-(--set-border) py-3 pr-3.5 leading-[normal] last:mb-0 @3xl:ml-0 @3xl:pl-3.5 last:border-b-0 @3xl:py-[13.25px] @3xl:last:py-[13px]">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 gap-y-[7px] @3xl:flex @3xl:items-center @3xl:gap-4">
        <div className="contents @3xl:flex @3xl:min-w-0 @3xl:flex-1 @3xl:flex-col @3xl:gap-1">
          <div className="contents @3xl:flex @3xl:flex-wrap @3xl:items-center @3xl:gap-x-2.5 @3xl:gap-y-1">
            <span className="col-start-1 row-start-1 min-w-0 text-[15px] wrap-anywhere text-(--set-text) @3xl:text-[13px] @3xl:font-semibold">
              <Marked text={row.name} words={words} />
            </span>
            <span data-testid="skill-command" className="col-span-2 row-start-4 flex max-w-full min-w-0 items-center gap-1.5 justify-self-start rounded-[5px] bg-(--set-raised) px-[7px] py-0.5 text-[11px]">
              <code ref={command} className="min-w-0 font-flow-mono wrap-anywhere text-(--set-muted)">
                {text}
              </code>
              <button
                type="button"
                onClick={() => void copy(text)}
                aria-label={`${copied === "copied" ? "Copied" : "Copy"} ${text}`}
                title={`Copy ${text}`}
                className="relative flex shrink-0 items-center gap-1 rounded-sm text-(--set-dim) after:absolute after:-inset-x-2 after:-inset-y-3 hover:text-(--set-text) @3xl:after:-inset-y-2"
              >
                {copied === "copied" ? <CheckIcon size={11} /> : <LucideCopy className="size-[11px] shrink-0 [&_path]:fill-current" />}
                <span className={copied === "copied" ? "" : "sr-only"}>{copied === "copied" ? "Copied" : "Copy"}</span>
              </button>
            </span>
          </div>
          {words.length > 0 ? (
            <p className="col-span-2 row-start-3 text-xs wrap-anywhere whitespace-pre-line text-(--set-dim)">
              <Marked text={row.description} words={words} />
            </p>
          ) : (
            <p className="col-span-2 row-start-3 truncate text-xs leading-[normal] text-(--set-dim)" title={firstLine}>
              {firstLine}
            </p>
          )}
          {copied === "selected" && <p className="col-span-2 row-start-5 text-xs text-(--set-dim)">{SELECTED}</p>}
        </div>
        <div className="col-start-1 row-start-2 flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-[12.5px] text-(--set-muted) @3xl:w-[220px] @3xl:shrink-0 @3xl:text-xs @3xl:leading-[normal]">
          {any && (
            <span data-testid="skill-new" className="@3xl:rounded-lg @3xl:bg-(--set-accent)/15 @3xl:px-1.5 @3xl:py-px @3xl:font-flow-mono @3xl:text-[10px] @3xl:font-semibold @3xl:text-(--set-accent-text)">
              {`${lessons.length} new`}
              <span className="@3xl:sr-only">{lessons.length === 1 ? " lesson" : " lessons"}</span>
            </span>
          )}
          {!any && lessonsRead && <span className="@3xl:hidden">No new lessons</span>}
          {row.machines.length > 0 && (
            <>
              {(any || lessonsRead) && (
                <span aria-hidden="true" className="@3xl:hidden">
                  ·
                </span>
              )}
              <span data-testid="skill-machines" className="min-w-0 wrap-anywhere">
                {row.machines.length === 1 ? `${row.machines[0]} only` : row.machines.join(", ")}
              </span>
            </>
          )}
        </div>
        {any ? (
          <button type="button" onClick={() => setOpen((now) => !now)} aria-expanded={open} aria-label={`${open ? "Hide" : "Show"} lessons for ${row.name}`} className={`${rowButton} col-start-2 row-span-2 row-start-1 self-center`}>
            {open ? "Hide lessons" : "Lessons"}
          </button>
        ) : (
          <span className="hidden w-[68px] shrink-0 @3xl:block" />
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
            <button type="button" onClick={() => setConfirming(false)} disabled={discard.isPending} className={rowButton}>
              Cancel
            </button>
            <button type="button" onClick={() => discard.mutate()} disabled={discard.isPending || reason !== undefined} className={dangerRowButton}>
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
            className={rowButton}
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
