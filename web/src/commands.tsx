import { useNavigate } from "@tanstack/react-router";
import { useContext } from "react";
import { clearFlowFilter, filterOn, toggleMachine, toggleProject, useFlowFilter } from "./flow/filter";
import { FleetViewContext } from "./FleetView";
import { BoardIcon, MachinesIcon } from "./icons";
import { SparkIcon } from "./FirstPrompt";
import type { Command } from "./jump";
import { jumpKey } from "./JumpPalette";
import type { Needing } from "./needing";
import { categories } from "./settingsNav";
import { settingsKey } from "./shortcut";
import { StateGlyph } from "./StateGlyph";
import { SettingsIcon } from "./ThemeButton";
import { setTheme, useTheme, type Theme } from "./theme";

const nextKey = jumpKey === "⌘K" ? "⌘J" : "Ctrl J";

interface Options {
  screen: "terminal" | "board" | "machines" | "director" | "settings";
  next?: { next: Needing; others: number };
  onNext: (terminal: string) => void;
  onCreate: () => void;
  onKeys: () => void;
  changes?: { workspace: string; open: () => void };
}

export function useCommands({ screen, next, onNext, onCreate, onKeys, changes }: Options): Command[] {
  const navigate = useNavigate();
  const theme = useTheme();
  const nextTheme: Theme = theme === "dark" ? "light" : "dark";
  const here = (view: typeof screen) => (screen === view ? "Here" : undefined);
  const views: Command[] = [
    {
      key: "board",
      title: "Flow",
      group: "Go to",
      about: "Every issue and workspace in five columns, from what needs you to what waits for merge.",
      also: "home board workspaces issues cards columns",
      hint: here("board"),
      icon: <BoardIcon />,
      run: () => void navigate({ to: "/" }),
    },
    {
      key: "machines",
      title: "Machines",
      group: "Go to",
      about: "Each machine's load, memory and disk, its terminals, and where the next task goes.",
      also: "load memory disk",
      hint: here("machines"),
      icon: <MachinesIcon />,
      run: () => void navigate({ to: "/machines" }),
    },
    {
      key: "director",
      title: "Director",
      group: "Go to",
      about: "What the Director drafted, ruled and summed up, in order, with the work behind it.",
      also: "thread drafts rulings summary work",
      hint: here("director"),
      icon: <DirectorIcon />,
      run: () => void navigate({ to: "/director" }),
    },
    {
      key: "settings",
      title: "Settings",
      group: "Go to",
      about: "The factory's, the fleet's and this browser's settings, by category.",
      also: "preferences options configure",
      hint: here("settings"),
      keys: settingsKey,
      icon: <SettingsIcon className="size-3.5" />,
      run: () => void navigate({ to: "/settings" }),
    },
  ];
  const needs = next ? next.others : 0;
  const fleet = useContext(FleetViewContext);
  const filter = useFlowFilter();
  const filtering = (half: "project" | "machine", id: string, name: string, about: string): Command => ({
    key: `filter-${half}-${id}`,
    title: `Filter Flow: ${name}`,
    group: "Do",
    about,
    also: "filter flow show only",
    hint: filter[half] === id ? "On" : undefined,
    family: "Filter Flow:",
    icon: <BoardIcon />,
    run: () => {
      if (half === "project") toggleProject(id);
      else toggleMachine(id);
      void navigate({ to: "/" });
    },
  });
  const filters: Command[] = [
    ...(fleet?.state.settings.projects ?? []).map((project) => filtering("project", project.id, project.name, `Show only ${project.name}'s cards on Flow, or every project's again.`)),
    ...(fleet?.machines ?? []).map((machine) => filtering("machine", machine.id, machine.name, `Show only the cards on ${machine.name} on Flow, or every machine's again.`)),
    ...(filterOn(filter)
      ? [
          {
            key: "filter-clear",
            title: "Clear Flow filter",
            group: "Do" as const,
            about: "Show every card on Flow again.",
            also: "filter flow show all",
            icon: <BoardIcon />,
            run: clearFlowFilter,
          },
        ]
      : []),
  ];
  const actions: Command[] = [
    {
      key: "new-task",
      title: "New task",
      group: "Do",
      about: "Give Claude a task in a workspace and branch of its own.",
      also: "start create workspace",
      icon: <SparkIcon className="size-3.5 text-emerald-400" />,
      run: onCreate,
    },
    ...(next
      ? [
          {
            key: "next",
            title: "Next that needs you",
            group: "Do" as const,
            about: `${next.next.workspace} / ${next.next.name}: ${next.next.fullLabel}.`,
            also: "needs you waiting answer",
            hint: `${needs} ${needs === 1 ? "needs" : "need"} you`,
            keys: nextKey,
            icon: <StateGlyph glyph={next.next.glyph} still />,
            run: () => onNext(next.next.terminal),
          },
        ]
      : []),
    ...(changes
      ? [
          {
            key: "changes",
            title: `Changes in ${changes.workspace}`,
            group: "Do" as const,
            about: "What this workspace changed since it left its base branch, to read and comment on.",
            also: "diff review files commits",
            icon: <ChangesIcon />,
            run: changes.open,
          },
        ]
      : []),
    {
      key: "theme",
      title: `Switch to ${nextTheme} theme`,
      group: "Do",
      about: `Show every screen in the ${nextTheme} theme.`,
      also: "appearance dark light colour",
      icon: <ThemeIcon theme={theme} />,
      run: () => setTheme(nextTheme),
    },
    {
      key: "keys",
      title: "Keyboard shortcuts",
      group: "Do",
      about: "Every key Foundry answers, by where it works.",
      also: "keys help",
      keys: "?",
      icon: <KeyIcon />,
      run: onKeys,
    },
    ...filters,
  ];
  const pages: Command[] = categories.map(({ category, label }) => ({
    key: `settings-${category}`,
    title: `Settings: ${label}`,
    group: "Do",
    about: `Open the ${label} page of Settings.`,
    also: "preferences options configure",
    family: "Settings:",
    icon: <SettingsIcon className="size-3.5" />,
    run: () => void navigate({ to: "/settings/$category", params: { category } }),
  }));
  return [...views, ...actions, ...pages];
}

function ThemeIcon({ theme }: { theme: Theme }) {
  return theme === "dark" ? (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="8" cy="8" r="3" />
      <path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.06 1.06M11.54 11.54l1.06 1.06M3.4 12.6l1.06-1.06M11.54 4.46l1.06-1.06" strokeLinecap="round" />
    </svg>
  ) : (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M13.5 9.6A5.75 5.75 0 0 1 6.4 2.5a5.75 5.75 0 1 0 7.1 7.1Z" strokeLinejoin="round" />
    </svg>
  );
}

function KeyIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <rect x="1.5" y="4" width="13" height="8" rx="1.5" />
      <path d="M4.5 7h.01M7 7h.01M9.5 7h.01M12 7h.01M5 9.5h6" />
    </svg>
  );
}

function DirectorIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <path d="M3 3.5v9M6.5 4h6.5M6.5 8h6.5M6.5 12h4" />
    </svg>
  );
}

function ChangesIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <path d="M8 2.5v6M5 5.5h6M5 12.5h6" />
    </svg>
  );
}
