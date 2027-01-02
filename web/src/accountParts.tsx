import { useMutation } from "@tanstack/react-query";
import { AlertDialog } from "radix-ui";
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ButtonHTMLAttributes, type DragEvent, type HTMLAttributes, type KeyboardEvent, type ReactNode, type RefObject, type SyntheticEvent } from "react";
import { fullOrder, groupAccounts, isKey, moved, saveDefaults, saveOrder, sendAction, sessionDefaults, withAction, withDefaults, withOrder, type AccountAction, type Identity } from "./accounts";
import { focusRing } from "./AccountDialog";
import { AddAccount, outlined, useAntigravitySignIn, type AddAccountOpen, type AddProvider } from "./AddAccount";
import type { AccountKind, AccountSettings, IdentityKey, SessionDefaults } from "./generated/wire";
import { inCoordinatorOrder } from "./fleet";
import { lostFocus } from "./Modal";
import { actingCoordinator, settingAccess } from "./settingAccess";
import type { PageProps } from "./SettingsRow";

export const mainLook =
  "flex min-h-full flex-row items-start bg-(--set-bg) px-10 py-7 font-flow leading-[normal] max-md:px-4 max-md:py-5 min-[720px]:bg-[linear-gradient(var(--set-border),var(--set-border)),linear-gradient(var(--set-border),var(--set-border))] min-[720px]:bg-[length:calc(100%-4px)_1px,1px_100%] min-[720px]:bg-no-repeat";

export const menu = `z-50 flex min-w-40 flex-col rounded-md bg-(--set-card) p-1 font-flow shadow-lg ${outlined}`;
export const menuItem = "flex cursor-default items-center gap-2 rounded px-2 py-1.5 text-[12px] text-(--set-text) outline-none select-none data-highlighted:bg-(--set-raised) data-[state=checked]:font-semibold";

export const menuKeys = ["Enter", " ", "ArrowDown", "ArrowUp"];

export function ignoreWhile(pending: boolean, keys?: string[]) {
  return (e: SyntheticEvent) => {
    if (pending && (!keys || ("key" in e && keys.includes(String(e.key))))) e.preventDefault();
  };
}

export function RowButton({ children, danger, pending, onClick, ...rest }: { children: string; danger?: boolean; pending?: boolean } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      {...rest}
      aria-disabled={pending || undefined}
      onClick={(e) => {
        ignoreWhile(pending ?? false)(e);
        if (!e.defaultPrevented) onClick?.(e);
      }}
      className={`flex h-7 items-center rounded-md px-2.5 text-[12px] font-medium whitespace-nowrap aria-disabled:opacity-50 ${danger ? "text-(--set-err)" : "text-(--set-text)"} ${outlined} ${focusRing}`}>
      {children}
    </button>
  );
}

const removeWords = (kind: AccountKind) =>
  isKey(kind)
    ? "Foundry deletes this key on every machine that has it. An offline machine deletes it when it next joins. To stop the key now, revoke it with its vendor."
    : "Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched.";

export interface Removal {
  email: string;
  consequence: string;
  confirm: () => void;
  from?: HTMLElement | null;
  unlocked?: boolean;
}

function RemoveDialog({ asked, open, pending, onClose, fallback }: { asked: Removal | undefined; open: boolean; pending: boolean; onClose: () => void; fallback: RefObject<HTMLElement | null> }) {
  return (
    <AlertDialog.Root open={open} onOpenChange={(next) => !next && onClose()}>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="fixed inset-0 z-50 bg-(--set-scrim)" />
        <AlertDialog.Content
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            (asked?.from?.isConnected ? asked.from : fallback.current)?.focus();
          }}
          className={`fixed top-1/2 left-1/2 z-50 flex w-[min(400px,calc(100vw-24px))] -translate-x-1/2 -translate-y-1/2 flex-col gap-2 rounded-lg bg-(--set-card) p-5 font-flow leading-[normal] shadow-xl ${outlined}`}>
          <AlertDialog.Title className="text-[14px] font-semibold text-(--set-text)">{`Remove ${asked?.email ?? ""}?`}</AlertDialog.Title>
          <AlertDialog.Description className="text-[12px] leading-[17px] text-(--set-muted)">{asked?.consequence}</AlertDialog.Description>
          <div className="mt-2 flex justify-end gap-2">
            <AlertDialog.Cancel asChild>
              <RowButton>Cancel</RowButton>
            </AlertDialog.Cancel>
            <AlertDialog.Action asChild>
              <RowButton danger pending={pending} onClick={asked?.confirm}>
                Remove
              </RowButton>
            </AlertDialog.Action>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

export const eachMachine = "Each machine uses the first account in the list that was added there.";

export function keyOf(identity: Identity | undefined): Pick<AddAccountOpen, "method" | "id"> | undefined {
  if (identity?.kind !== "api_key" && identity?.kind !== "endpoint") return undefined;
  return { method: identity.kind, id: identity.identity.replace(/^key\//, "") };
}

export function another(identity: Identity, provider: AddProvider, machines: string[]): { words: string; open: AddAccountOpen } | undefined {
  const held = identity.signins.map((s) => s.machine);
  if (machines.every((m) => held.includes(m))) return undefined;
  const open = { provider, held, email: identity.email };
  const key = keyOf(identity);
  if (key) return { words: "Add to another machine", open: { ...open, ...key } };
  return identity.signins.every((s) => s.record.status === "ready") ? { words: "Sign in on another machine", open } : undefined;
}

export function Refusal({ message, className }: { message: string; className: string }) {
  return (
    <p role="alert" className={`text-[12px] text-(--set-err) ${className}`}>
      {message}
    </p>
  );
}

export interface Edit {
  where: "defaults" | AddProvider;
  next: AccountSettings;
  send: () => Promise<void>;
}

export interface Refused {
  where: Edit["where"];
  message: string;
}

export interface Sent {
  seq: number;
  accounts: AccountSettings;
}

export function useEdits(seq: number, saved: AccountSettings | undefined, open = true) {
  const [sent, setSent] = useState<Sent>();
  const [refusal, setRefusal] = useState<Refused>();
  const [was, setWas] = useState(open);
  const busy = useRef(false);
  if (was !== open) {
    setWas(open);
    if (!open) setRefusal(undefined);
  }
  if (sent !== undefined && sent.seq !== seq) setSent(undefined);
  const shown = sent?.seq === seq ? sent.accounts : saved;
  const edit = useMutation({
    mutationFn: (e: Edit) => e.send(),
    onMutate: (e: Edit) => {
      const before = sent;
      setRefusal(undefined);
      setSent({ seq, accounts: e.next });
      return { before };
    },
    onError: (error, e, context) => {
      setSent(context?.before);
      setRefusal({ where: e.where, message: error.message });
    },
    onSettled: () => {
      busy.current = false;
    },
  });
  const apply = (e: Edit) => {
    if (busy.current) return;
    busy.current = true;
    edit.mutate(e);
  };
  return { shown, refusal, apply, pending: edit.isPending };
}

const SharedEdits = createContext<ReturnType<typeof useEdits> | undefined>(undefined);

export function AccountEdits({ settings, open, children }: { settings: PageProps["state"]["settings"]; open: boolean; children: ReactNode }) {
  return <SharedEdits value={useEdits(settings.seq, settings.accounts, open)}>{children}</SharedEdits>;
}

export interface Ordered {
  enabled: Identity[];
  disabled: Identity[];
  dropTarget: (identity: IdentityKey) => Pick<HTMLAttributes<HTMLElement>, "onDragOver" | "onDrop">;
  grip: (identity: Identity) => ButtonHTMLAttributes<HTMLButtonElement>;
  act: (identity: Identity, action: AccountAction) => void;
  askRemove: (identity: Identity, from?: HTMLElement | null) => void;
}

interface Landing {
  identity: IdentityKey;
  action: AccountAction;
  sent: boolean;
  placed?: Element | null;
}

export type Accounts = ReturnType<typeof useAccounts>;

export function useAccounts(props: PageProps, root: RefObject<HTMLDivElement | null>) {
  const { state, here } = props;
  const machines = inCoordinatorOrder(props.machines);
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  const own = useEdits(state.settings.seq, state.settings.accounts);
  const { shown, refusal, apply, pending } = useContext(SharedEdits) ?? own;
  const access = settingAccess("account", actingCoordinator(machines, here), state.protocols, state.protocol);
  const editable = access.editable;
  const held = pending || !editable;
  const defaults = sessionDefaults(shown);
  const fleet = machines.map((m) => m.id);
  const [adding, setAdding] = useState<AddAccountOpen>();
  const [asked, setAsked] = useState<Removal>();
  const [asking, setAsking] = useState(false);
  const [dragging, setDragging] = useState<{ provider: AddProvider; identity: IdentityKey }>();
  const landing = useRef<Landing>(undefined);
  const add = useRef<HTMLElement>(null);
  const holdAdd = useCallback((el: HTMLElement | null) => {
    add.current = el;
  }, []);
  const focusAdd = useCallback(() => add.current?.focus(), []);
  useEffect(() => {
    const at = landing.current;
    if (at === undefined) return;
    if (lostFocus() || document.activeElement === at.placed) {
      const row = Array.from(root.current?.querySelectorAll<HTMLElement>("[data-landing]") ?? []).find((el) => el.dataset.landing === at.identity);
      const target = row ?? (at.action === "disable" ? root.current?.querySelector<HTMLElement>("[data-disabled-accounts]") : undefined) ?? add.current;
      target?.focus();
      at.placed = target;
    }
    if (pending) at.sent = true;
    else if (at.sent) landing.current = undefined;
  }, [pending, shown, root]);
  const choose = (change: Partial<SessionDefaults>) => {
    const next = { ...defaults, ...change };
    apply({ where: "defaults", next: withDefaults(shown, next), send: () => saveDefaults(next) });
  };
  const ask = (removal: Removal) => {
    setAsked(removal);
    setAsking(true);
  };
  const google = useAntigravitySignIn({ here, back: "AI accounts" });
  const provider = (name: AddProvider): Ordered => {
    const { enabled, disabled } = groupAccounts(state.accounts, shown, nameOf, name);
    const keys = [...enabled, ...disabled].map((i) => i.identity);
    const reorderTo = (from: IdentityKey, to: IdentityKey) => {
      if (!editable) return;
      const order = moved(fullOrder(shown, keys, name), from, to);
      if (order) apply({ where: name, next: withOrder(shown, order, name), send: () => saveOrder(order, name) });
    };
    const act = ({ identity }: Identity, action: AccountAction) => {
      landing.current = { identity, action, sent: false };
      apply({ where: name, next: withAction(shown, action, identity, name), send: () => sendAction(action, identity, name) });
    };
    return {
      enabled,
      disabled,
      act,
      askRemove: (identity, from) => ask({ email: identity.email, consequence: removeWords(identity.kind), from, confirm: () => act(identity, "remove") }),
      dropTarget: (identity) => ({
        onDragOver: (e: DragEvent) => {
          if (dragging?.provider === name) e.preventDefault();
        },
        onDrop: (e: DragEvent) => {
          if (dragging?.provider !== name) return;
          e.preventDefault();
          setDragging(undefined);
          reorderTo(dragging.identity, identity);
        },
      }),
      grip: ({ identity, email }) => ({
        draggable: !held,
        "aria-disabled": held || undefined,
        onDragStart: (e: DragEvent<HTMLButtonElement>) => {
          setDragging({ provider: name, identity });
          e.dataTransfer?.setData("text/plain", email);
          const row = e.currentTarget.closest("li");
          if (row) e.dataTransfer?.setDragImage(row, 0, 0);
        },
        onDragEnd: () => setDragging(undefined),
        onKeyDown: (e: KeyboardEvent) => {
          const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : undefined;
          if (by === undefined) return;
          e.preventDefault();
          const target = enabled[enabled.findIndex((i) => i.identity === identity) + by];
          if (!held && target) reorderTo(identity, target.identity);
        },
      }),
    };
  };
  const dialogs = (
    <>
      {google.dialog}
      <AddAccount open={adding} onClose={() => setAdding(undefined)} machines={props.machines} here={here} fleet={state} back="AI accounts" />
      <RemoveDialog asked={asked} open={asking} pending={held && !asked?.unlocked} onClose={() => setAsking(false)} fallback={add} />
    </>
  );
  return { state, machines, here, shown, refusal, held, reason: access.editable ? undefined : access.reason, fleet, defaults, choose, setAdding, signInToAntigravity: google.signIn, ask, holdAdd, focusAdd, provider, dialogs };
}
