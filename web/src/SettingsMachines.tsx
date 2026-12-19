import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Dialog } from "radix-ui";
import { useRef, useState, type FC } from "react";
import { rankedMachines, type MachineView } from "./fleet";
import { addMachine, movePriority } from "./machineApi";
import { MachinesSideBySide } from "./MachinesSideBySide";
import { button, field, Modal, primaryButton } from "./Modal";
import { Page, pageAction, Section, type PageProps } from "./SettingsRow";
import { TokenEverywhere } from "./TokenEverywhere";
import { UpdateChecklist } from "./UpdateChecklist";

export const SettingsMachines: FC<PageProps> = ({ state, machines, here }) => (
  <Page title="Machines" intro="What spans the fleet. Each machine's name, limits, logins and keys are on its own page." action={<AddMachine machines={machines} />}>
    <div className="flex flex-col gap-8">
      <MachinesSideBySide machines={machines} held={state.held} />
      <CoordinatorOrder machines={machines} />
      <Section title="Token on every machine" sub="Store one GitHub login's token on the machines you choose. A machine's own page still sets a token for that machine alone.">
        <TokenEverywhere machines={machines} held={state.held} capabilities={state.capabilities} here={here} />
      </Section>
      <UpdateChecklist machines={machines} here={here} />
    </div>
  </Page>
);

function swapped(order: string[], from: number, to: number): string[] {
  const next = order.slice();
  [next[from], next[to]] = [next[to], next[from]];
  return next;
}

function CoordinatorOrder({ machines }: { machines: MachineView[] }) {
  const ranked = rankedMachines(machines);
  const order = ranked.map((m) => m.id);
  const [posted, setPosted] = useState<{ from: string }>();
  const shown = order.join(",");
  if (posted !== undefined && posted.from !== shown) setPosted(undefined);
  const move = useMutation({
    mutationFn: async (next: string[]) => {
      await movePriority(next);
      setPosted({ from: shown });
    },
  });
  const moving = move.isPending || posted?.from === shown;
  return (
    <Section title="Coordinator order" sub="The first machine online in this order coordinates the fleet.">
      {move.error && (
        <p role="alert" className="mt-2 rounded-lg border border-red-400/30 bg-red-400/10 px-3 py-2 text-xs text-red-300">
          {move.error.message}
        </p>
      )}
      <ol aria-label="Coordinator order" className="flex flex-col divide-y divide-neutral-800 border-b border-neutral-800">
        {ranked.map((machine, i) => (
          <li key={machine.id} aria-label={machine.name} className="flex items-center gap-3 py-2 text-sm">
            <span className="w-5 text-right text-xs text-neutral-500 tabular-nums">{i + 1}</span>
            <Link to="/settings/machines/$machine" params={{ machine: machine.id }} className="min-w-0 truncate font-medium text-neutral-100 hover:underline">
              {machine.name}
            </Link>
            {machine.acting && <span className="rounded-full bg-sky-400/10 px-2 py-px text-[11px] font-medium text-sky-300">Coordinator</span>}
            {order.length >= 2 && (
              <span className="ml-auto flex gap-1">
                <button
                  type="button"
                  className={button}
                  aria-label={`Move ${machine.name} up in the coordinator order`}
                  disabled={moving || i === 0}
                  onClick={() => move.mutate(swapped(order, i, i - 1))}
                >
                  ↑
                </button>
                <button
                  type="button"
                  className={button}
                  aria-label={`Move ${machine.name} down in the coordinator order`}
                  disabled={moving || i === order.length - 1}
                  onClick={() => move.mutate(swapped(order, i, i + 1))}
                >
                  ↓
                </button>
              </span>
            )}
          </li>
        ))}
      </ol>
    </Section>
  );
}

function AddMachine({ machines }: { machines: MachineView[] }) {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const command = useRef<HTMLElement>(null);
  const add = useMutation({ mutationFn: addMachine });
  const added = add.data;
  const joined =
    added !== undefined &&
    machines.some((m) => m.listed && (m.name.trim().toLowerCase() === added.name.toLowerCase() || m.address === added.address));
  const change = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setName("");
      setCopied(null);
      add.reset();
    }
  };
  const copy = async (text: string) => {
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
    <Modal
      open={open}
      onOpenChange={change}
      trigger={
        <button type="button" className={pageAction}>
          Add machine
        </button>
      }
      title="Add machine"
      description={added ? `Run this on ${added.name}, where foundryd is installed.` : "Type the new machine's Tailscale name to get the command to run on it."}
    >
      {added ? (
        <div className="mt-3 flex flex-col gap-2">
          <div className="flex items-start gap-2">
            <pre className="min-w-0 flex-1 overflow-x-auto rounded bg-neutral-950 px-2 py-1.5 text-xs">
              <code ref={command}>{added.command}</code>
            </pre>
            <button type="button" className={button} onClick={() => void copy(added.command)}>
              {copied === "copied" ? "Copied" : "Copy"}
            </button>
          </div>
          <p className="text-xs text-neutral-500">
            {copied === "selected" ? "Selected: press Ctrl+C or ⌘C to copy it. " : ""}
            The code works once and expires in {Math.round(added.expiresInSecs / 60)} minutes.
          </p>
          {joined ? (
            <p role="status" className="text-xs text-emerald-400">
              {added.name} joined
            </p>
          ) : (
            <p className="text-xs text-neutral-500">Waiting for {added.name} to join…</p>
          )}
          <div className="flex justify-end">
            <Dialog.Close className={button}>Done</Dialog.Close>
          </div>
        </div>
      ) : (
        <form
          className="mt-3 flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (name.trim() && !add.isPending) add.mutate(name.trim());
          }}
        >
          <label className="text-xs text-neutral-400">
            Name
            <input
              autoFocus
              autoComplete="off"
              spellCheck={false}
              value={name}
              placeholder="Tailscale name, e.g. trilogy-mac"
              onChange={(e) => setName(e.target.value)}
              className={field}
            />
          </label>
          {add.isError && (
            <p role="alert" className="text-xs text-red-400">
              {add.error.message}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Dialog.Close className={button}>Cancel</Dialog.Close>
            <button type="submit" className={primaryButton} disabled={!name.trim() || add.isPending}>
              Add
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
