import { useNavigate } from "@tanstack/react-router";
import { BoardIcon, MachinesIcon, TimelineIcon } from "./Board";
import { railKey } from "./collapsed";
import { SparkIcon } from "./FirstPrompt";
import type { Command } from "./jump";
import type { Needing } from "./needing";
import { nextKey } from "./NextUp";
import { FactoryIcon } from "./FactoryMark";
import { categories } from "./settingsNav";
import { settingsKey } from "./shortcut";
import { PanelIcon } from "./Sidebar";
import { StateGlyph } from "./StateGlyph";
import { SettingsIcon } from "./ThemeButton";
import { setTheme, useTheme, type Theme } from "./theme";

interface Options {
  /** What is on screen now, from the route, so its view says "Here": a terminal, the board (grouped by attention or by shipping), the timeline, the machines, the factory or Settings. */
  screen: "terminal" | "board" | "shipping" | "timeline" | "machines" | "factory" | "settings";
  /** The terminal that needs you next, and how many others do, when any does. */
  next?: { next: Needing; others: number };
  onNext: (terminal: string) => void;
  onCreate: () => void;
  onKeys: () => void;
  /** Collapses or expands the sidebar, where the screen is wide enough to keep it beside; `rail` says which it is now. */
  sidebar?: { rail: boolean; flip: () => void };
  /** The open terminal's workspace, whose changes can be opened from here. */
  changes?: { workspace: string; open: () => void };
}

/**
 * What the jump palette offers besides the fleet's terminals: every view of the app (the board,
 * its shipping grouping, the timeline, the machines, the factory and Settings), each at a URL of its own, so each is a few letters away from anywhere,
 * a phone included, and the app's actions with the key that does each from anywhere, the theme's flip among them.
 */
export function useCommands({ screen, next, onNext, onCreate, onKeys, sidebar, changes }: Options): Command[] {
  const navigate = useNavigate();
  const theme = useTheme();
  const nextTheme: Theme = theme === "dark" ? "light" : "dark";
  const here = (view: typeof screen) => (screen === view ? "Here" : undefined);
  const views: Command[] = [
    {
      key: "board",
      title: "Board",
      group: "Go to",
      about: "Every workspace in lanes by what it needs: you, working, or quiet.",
      also: "home workspaces cards lanes",
      hint: here("board"),
      icon: <BoardIcon />,
      run: () => void navigate({ to: "/" }),
    },
    {
      key: "shipping",
      title: "Shipping",
      group: "Go to",
      about: "The same workspaces grouped by how far their work has gone: only here, pushed, in review, merged.",
      also: "pushed review merged pull request",
      hint: here("shipping"),
      icon: <ShippingIcon />,
      run: () => void navigate({ to: "/shipping" }),
    },
    {
      key: "timeline",
      title: "Timeline",
      group: "Go to",
      about: "Every session's turns on one clock.",
      also: "turns clock",
      hint: here("timeline"),
      icon: <TimelineIcon />,
      run: () => void navigate({ to: "/timeline" }),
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
      key: "factory",
      title: "Factory",
      group: "Go to",
      about: "The issues the factory builds: ready, building, held up and finished.",
      also: "issues runs github",
      hint: here("factory"),
      icon: <FactoryIcon className="size-3.5" />,
      run: () => void navigate({ to: "/factory" }),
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
    ...(sidebar
      ? [
          {
            key: "sidebar",
            title: sidebar.rail ? "Expand sidebar" : "Collapse sidebar",
            group: "Do" as const,
            about: sidebar.rail ? "Show every workspace and terminal by name." : "Fold the workspaces list to a rail.",
            also: "sidebar rail workspaces list",
            keys: railKey,
            icon: <PanelIcon className="size-3.5" />,
            run: sidebar.flip,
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
  ];
  // After the actions, so a word that names one finds it first.
  const pages: Command[] = categories.map(({ category, label }) => ({
    key: `settings-${category}`,
    title: `Settings: ${label}`,
    group: "Do",
    about: `Open the ${label} page of Settings.`,
    also: "preferences options configure",
    icon: <SettingsIcon className="size-3.5" />,
    run: () => void navigate({ to: "/settings/$category", params: { category } }),
  }));
  return [...views, ...actions, ...pages];
}

/** A bar with an arrow leaving it: work on its way out. */
function ShippingIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M2 3v10M5 8h8M10 5l3 3-3 3" />
    </svg>
  );
}

/** The theme button's marks: a sun while dark (it would switch to light), a moon while light. */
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

function ChangesIcon() {
  return (
    // The header's Changes button's mark: a plus over a bar, as a diff counts lines.
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <path d="M8 2.5v6M5 5.5h6M5 12.5h6" />
    </svg>
  );
}
