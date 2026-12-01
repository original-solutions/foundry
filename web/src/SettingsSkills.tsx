import { useMutation } from "@tanstack/react-query";
import { useRef, useState, useSyncExternalStore } from "react";
import type { Skill, SharedSettings } from "./api";
import { sizeText } from "./Attachments";
import { button, dangerButton, primaryButton } from "./Modal";
import { Page, type PageProps } from "./SettingsPage";
import { removeSkill, uploadSkill } from "./skillApi";
import * as handles from "./skillHandles";
import { bundle, canPick, choose, countText, inspect, pick, review, type Candidate, type Row } from "./skillPicker";

const NEEDS_CHROME = "Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS.";
const NO_SKILL = "That folder has no SKILL.md, and no folder in it has one.";

type Outcome = { kind: "imported"; name: string; replaced: boolean; kept: boolean } | { kind: "failed"; message: string };

const messageOf = (error: unknown, fallback: string) => (error instanceof Error || error instanceof DOMException ? error.message : fallback);

interface Review {
  root: FileSystemDirectoryHandle;
  candidates: Candidate[];
  rows: Row[];
  outcomes: Record<number, Outcome>;
  at: { n: number; of: number } | null;
  finished: boolean;
}

interface Adding {
  reading: boolean;
  picked: Review | null;
  none: boolean;
  problem: string | null;
}

const fresh: Adding = { reading: false, picked: null, none: false, problem: null };
let adding = fresh;
const listeners = new Set<() => void>();
function change(next: (now: Adding) => Adding) {
  adding = next(adding);
  for (const listener of listeners) listener();
}
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
const read = () => adding;

function changeReview(next: (now: Review) => Review) {
  change((now) => (now.picked ? { ...now, picked: next(now.picked) } : now));
}

export function forgetAdding() {
  change(() => fresh);
}

type Stamps = SharedSettings["stamps"];

function newer(a: { seq: number; by: string }, b: { seq: number; by: string }): boolean {
  return a.seq > b.seq || (a.seq === b.seq && a.by < b.by);
}

function duplicates(skills: Skill[], stamps: Stamps): Set<string> {
  const stampOf = (s: Skill) => stamps[`skill:${s.id}`] ?? { seq: -1, by: "" };
  const flagged = new Set<string>();
  for (const s of skills) {
    if (skills.some((other) => other.id !== s.id && other.name === s.name && newer(stampOf(other), stampOf(s)))) flagged.add(s.id);
  }
  return flagged;
}

export function SettingsSkills({ state }: PageProps) {
  const skills = Object.values(state.settings.skills ?? {}).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id < b.id ? -1 : 1));
  const flagged = duplicates(skills, state.settings.stamps);
  const { reading, picked, none, problem } = useSyncExternalStore(subscribe, read);
  const supported = canPick();

  const add = async () => {
    change((now) => ({ ...now, reading: true, none: false, problem: null }));
    try {
      const root = await choose();
      if (!root) return;
      const found = await pick(root);
      const candidates: Candidate[] = [];
      for (const f of found) candidates.push(await inspect(f));
      if (found.length === 0) {
        change((now) => ({ ...now, none: true }));
        return;
      }
      const picked: Review = { root, candidates, rows: review(candidates, skills), outcomes: {}, at: null, finished: false };
      change((now) => ({ ...now, picked }));
    } catch (error) {
      change((now) => ({ ...now, problem: messageOf(error, "Could not read that folder.") }));
    } finally {
      change((now) => ({ ...now, reading: false }));
    }
  };

  return (
    <Page title="Skills">
      <p className="text-sm text-neutral-400">Skills you add here are kept for the whole fleet, each named by its slash command. Sessions do not get them yet. Add one skill folder, or a library folder holding several.</p>
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button type="button" onClick={() => void add()} disabled={!supported || reading || picked !== null} className={button}>
          Add skills
        </button>
        {!supported && <p className="text-xs text-neutral-500">{NEEDS_CHROME}</p>}
      </div>
      {none && (
        <p role="status" className="mt-3 text-sm text-amber-300">
          {NO_SKILL}
        </p>
      )}
      {problem && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          {problem}
        </p>
      )}
      {picked && <Importing picked={picked} onClose={() => change((now) => ({ ...now, picked: null }))} />}
      <Library skills={skills} flagged={flagged} />
    </Page>
  );
}

function Importing({ picked, onClose }: { picked: Review; onClose: () => void }) {
  const { outcomes, at, finished } = picked;
  const importable = picked.rows.map((row, index) => ({ row, index })).filter(({ row }) => row.state !== "refused");
  const running = at !== null && !finished;

  const run = async () => {
    for (const [n, { index }] of importable.entries()) {
      changeReview((now) => ({ ...now, at: { n: n + 1, of: importable.length } }));
      const candidate = picked.candidates[index]!;
      try {
        const uploaded = await uploadSkill(await bundle(candidate));
        let kept = true;
        try {
          await handles.put(uploaded.name, { handle: picked.root, path: candidate.path });
        } catch {
          kept = false;
        }
        changeReview((now) => ({ ...now, outcomes: { ...now.outcomes, [index]: { kind: "imported", name: uploaded.name, replaced: uploaded.replaced, kept } } }));
      } catch (error) {
        changeReview((now) => ({ ...now, outcomes: { ...now.outcomes, [index]: { kind: "failed", message: messageOf(error, "Upload failed.") } } }));
      }
    }
    changeReview((now) => ({ ...now, finished: true }));
  };

  return (
    <section aria-label="Review" className="mt-4">
      <ul aria-label="Review">
        {picked.rows.map((row, index) => (
          <ReviewRow key={picked.candidates[index]!.path} row={row} outcome={outcomes[index]} />
        ))}
      </ul>
      <div className="mt-3 flex items-center gap-2">
        {!finished && (
          <button type="button" onClick={() => void run()} disabled={running || importable.length === 0} className={primaryButton}>
            Import
          </button>
        )}
        {at && !finished && <span role="status" className="text-xs text-neutral-400">{`${at.n} of ${at.of}`}</span>}
        <button type="button" onClick={onClose} disabled={running} className={button}>
          {finished ? "Done" : "Cancel"}
        </button>
      </div>
    </section>
  );
}

const stateTone = { new: "text-emerald-300", replaces: "text-sky-300", refused: "text-red-300" };

function ReviewRow({ row, outcome }: { row: Row; outcome: Outcome | undefined }) {
  const differs = row.name !== undefined && row.name !== row.folder;
  return (
    <li aria-label={row.folder} className="border-b border-neutral-800 py-3">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <span className="text-sm font-medium text-neutral-100">{row.folder}</span>
        {differs && <span className="font-mono text-xs text-neutral-400">{row.name}</span>}
        <span className="text-xs text-neutral-500">{countText(row.files, row.size, " · ")}</span>
        <span className={`text-xs ${stateTone[row.state]}`}>{row.state}</span>
        {row.name === undefined && row.state !== "refused" && <span className="text-xs text-neutral-500">Name checked on import</span>}
      </div>
      {row.note && <p className="mt-1 text-xs text-neutral-400">{row.note}</p>}
      {row.reason && <p className="mt-1 text-xs text-red-300">{row.reason}</p>}
      {row.largest && (
        <ul className="mt-1 space-y-0.5 text-xs text-neutral-400">
          {row.largest.map((f) => (
            <li key={f.path} className="flex gap-3">
              <span className="min-w-0 flex-1 truncate font-mono">{f.path}</span>
              <span className="shrink-0">{sizeText(f.size)}</span>
            </li>
          ))}
        </ul>
      )}
      {outcome?.kind === "imported" && <p className="mt-1 text-xs text-emerald-300">{`imported as ${outcome.name}${outcome.replaced ? ", replacing the skill of that name" : ""}${outcome.kept ? "" : "; this browser could not keep the folder"}`}</p>}
      {outcome?.kind === "failed" && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {outcome.message}
        </p>
      )}
    </li>
  );
}

function Library({ skills, flagged }: { skills: Skill[]; flagged: Set<string> }) {
  if (skills.length === 0) return <p className="mt-4 text-sm text-neutral-400">No skills yet. Choose Add skills to add one.</p>;
  return (
    <ul aria-label="Library" className="mt-4">
      {skills.map((s) => (
        <LibraryRow key={s.id} skill={s} duplicate={flagged.has(s.id)} />
      ))}
    </ul>
  );
}

function LibraryRow({ skill, duplicate }: { skill: Skill; duplicate: boolean }) {
  const [confirming, setConfirming] = useState(false);
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const command = useRef<HTMLElement>(null);
  const remove = useMutation({ mutationFn: () => removeSkill(skill.id), onSettled: () => setConfirming(false) });
  const text = `/foundry:${skill.name}`;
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
    <li aria-label={skill.name} data-skill={skill.id} className="border-b border-neutral-800 py-3.5">
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 space-y-0.5">
          <p className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium text-neutral-100">
            {skill.name}
            {duplicate && <span className="text-xs font-normal text-amber-300">Duplicate name</span>}
          </p>
          <p className="truncate text-xs text-neutral-400" title={skill.description.split("\n")[0]}>
            {skill.description.split("\n")[0]}
          </p>
          <p className="text-xs text-neutral-500">{sizeText(skill.size)}</p>
          <p className="flex items-center gap-2 text-xs">
            <code ref={command} className="font-mono text-neutral-300">
              {text}
            </code>
            <button type="button" onClick={() => void copy()} aria-label={`${copied === "copied" ? "Copied" : "Copy"} ${text}`} className={button}>
              {copied === "copied" ? "Copied" : "Copy"}
            </button>
          </p>
          {copied === "selected" && <p className="text-xs text-neutral-500">Selected: press Ctrl+C or ⌘C to copy it.</p>}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {confirming ? (
            <>
              <button type="button" onClick={() => setConfirming(false)} disabled={remove.isPending} className={button}>
                Cancel
              </button>
              <button type="button" onClick={() => remove.mutate()} disabled={remove.isPending} className={dangerButton}>
                Remove skill
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={() => {
                remove.reset();
                setConfirming(true);
              }}
              aria-label={`Remove ${skill.name}`}
              className={button}
            >
              Remove
            </button>
          )}
        </div>
      </div>
      {remove.error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {remove.error.message}
        </p>
      )}
    </li>
  );
}
