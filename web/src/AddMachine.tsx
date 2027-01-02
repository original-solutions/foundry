import { useMutation } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useState } from "react";
import { PlusIcon } from "./accountIcons";
import type { MachineView } from "./fleet";
import { addMachine } from "./machineApi";
import { button, field, Modal, primaryButton } from "./Modal";
import { pageAction } from "./SettingsRow";
import { useCopyCommand } from "./useCopyCommand";

export interface Adding {
  open: boolean;
  setOpen: (open: boolean) => void;
}

export function useAdding(): Adding {
  const [open, setOpen] = useState(false);
  return { open, setOpen };
}

export function AddMachineButton({ adding, plain }: { adding: Adding; plain?: string }) {
  return (
    <button type="button" aria-haspopup="dialog" aria-expanded={adding.open} onClick={() => adding.setOpen(true)} className={plain ?? `${pageAction} leading-[15px]`}>
      {plain === undefined && <PlusIcon />}
      Add machine
      {plain !== undefined && <span aria-hidden>{"  +"}</span>}
    </button>
  );
}

export function AddMachine({ machines, adding: { open, setOpen } }: { machines: MachineView[]; adding: Adding }) {
  const [name, setName] = useState("");
  const { copied, command, copy, forget } = useCopyCommand();
  const add = useMutation({ mutationFn: addMachine });
  const added = add.data;
  const joined =
    added !== undefined &&
    machines.some((m) => m.listed && (m.name.trim().toLowerCase() === added.name.toLowerCase() || m.address === added.address));
  const change = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setName("");
      forget();
      add.reset();
    }
  };
  return (
    <Modal
      open={open}
      onOpenChange={change}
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
