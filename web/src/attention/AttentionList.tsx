import { useMutation, useQuery, useQueryClient, type UseMutationResult } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useState, type ReactNode } from "react";
import { couldNot } from "../labels";
import { pollEvery, RETRY_EVERY } from "../poll";
import { Ticks } from "../Ticks";
import { attentionItems, byTodo, closable, collapsed, dismissable, heading, settle, type AttentionGroup, type AttentionItem, type AttentionKind } from "./attention";

/** How often the list is read, so an item shows within 5 seconds of what raised it. */
export const ATTENTION_EVERY = 2000;

const key = ["attention"];

/** The one read of the list, shared by everything that mounts it: same key, so one fetch. */
const useAttention = () =>
  useQuery({
    queryKey: key,
    queryFn: attentionItems,
    refetchInterval: pollEvery(ATTENTION_EVERY, true),
    retry: false,
  });

/** The fleet's "factory idle" items, from the same read: the Factory view shows each on its project (`useFleetAlerts` leaves them out). */
export function useFactoryIdle(): AttentionItem[] {
  const { data } = useAttention();
  return (data ?? []).filter((item) => item.kind === "factory_idle");
}

/** The kinds the Factory view and the waiting list hold, so the fleet's alerts leave them out. */
const elsewhere: ReadonlySet<string> = new Set<AttentionKind>(["run_stuck", "run_needs_info", "factory_idle", "placement_waiting"]);

/**
 * What needs a person across the fleet and is not a session's question, stall or failure (the board's
 * Needs you section and `NextUp` lead to those), a held-up run or an idle factory (the Factory view
 * holds those) or a create waiting for a machine (`WaitingList`): the read items, and the error of the
 * read when none ever came, so a failed read is not taken for "nothing".
 */
export function useFleetAlerts(): { items: AttentionItem[]; error: Error | null; present: boolean } {
  const { data, error } = useAttention();
  const items = (data ?? []).filter((item) => !elsewhere.has(item.kind));
  const failed = data ? null : error;
  // The one rule for "there are alerts": an item, or a first read that failed, which is never taken for "nothing".
  return { items, error: failed, present: items.length > 0 || failed !== null };
}

/** What the top bar's dot and the "N alerts" chip say of the fleet's alerts: how many, whether the first read failed, and whether there is either. */
export interface FleetAlertsSummary {
  count: number;
  failed: boolean;
  present: boolean;
}

/**
 * A section's heading row as the board draws it: its icon, the title, a count pill (left out when `count` is) and a rule to
 * the edge. The board's lanes (`LaneSection`) and the Fleet alerts group under Needs you share it, so the two stay alike.
 */
export function SectionHead({ id, level: Heading = "h2", title, tone = "text-neutral-400", icon, count, hint }: { id: string; level?: "h2" | "h3"; title: string; tone?: string; icon?: ReactNode; count?: number; hint?: string }) {
  return (
    <div className="flex items-center gap-2 px-1" title={hint}>
      {icon && <span className={tone}>{icon}</span>}
      <Heading id={id} className={`text-xs font-semibold tracking-wider uppercase ${tone}`}>
        {title}
      </Heading>
      {count !== undefined && <span className="rounded-full bg-neutral-800 px-1.5 text-[11px] text-neutral-400">{count}</span>}
      <span aria-hidden="true" className="h-px flex-1 bg-neutral-800" />
    </div>
  );
}

/** The kinds that read as one line: what happened and the machine, with where to go. */
const oneLine: ReadonlySet<string> = new Set<AttentionKind>(["machine_offline", "disk_low", "gateway_unhealthy", "update_refused", "setting_overwritten", "setup_failed"]);

/** Where a one-line kind sends a person, if anywhere. */
function Where({ item }: { item: AttentionItem }) {
  // The gateway's keys are set on its machine's page (Settings → Machines → it), so that is where its alert goes.
  if (item.kind === "gateway_unhealthy")
    return (
      <Link to="/settings/machines/$machine" params={{ machine: item.machine }} className="text-sky-400 hover:text-sky-300">
        Settings
      </Link>
    );
  if (item.kind === "machine_offline" || item.kind === "disk_low")
    return (
      <Link to="/machines" className="text-sky-400 hover:text-sky-300">
        Machines
      </Link>
    );
  if (item.kind === "update_refused")
    return (
      <Link to="/settings/$category" params={{ category: "machines" }} className="text-sky-400 hover:text-sky-300">
        Settings
      </Link>
    );
  return null;
}

/**
 * The fleet's alerts as a group under the board's Needs you section, headed with its own count (the
 * items, not added to the section's): machine offline, disk low, gateway unhealthy, update refused,
 * setting overwritten and setup failed as one line each (what happened, the machine, then
 * its link and buttons: a "setting overwritten" item is dismissed here, and a "setup failed" item
 * clears by closing its exited terminal here), every other kind as a card of its own
 * (`byTodo`: items of one kind that say the same thing to do share one). Nothing while there are
 * none and no read failed; a failed first read says so inside the group.
 */
export function FleetAlerts({ items, error, present }: { items: AttentionItem[]; error: Error | null; present: boolean }) {
  if (!present) return null;
  return <Alerts items={items} error={error} />;
}

function Alerts({ items, error }: { items: AttentionItem[]; error: Error | null }) {
  const id = useId();
  const acting = useActing();
  const lines = items.filter((item) => oneLine.has(item.kind));
  const cards = byTodo(items.filter((item) => !oneLine.has(item.kind)));
  return (
    <section aria-labelledby={id} className="flex flex-col gap-2">
      <SectionHead id={id} level="h3" title="Fleet alerts" count={items.length > 0 ? items.length : undefined} />
      {error && items.length === 0 ? (
        <p className="px-1 text-sm text-neutral-400">
          {couldNot("check what needs attention", error)} It tries again every {RETRY_EVERY / 1000} seconds.
        </p>
      ) : (
        <ul className="divide-y divide-neutral-800 overflow-hidden rounded-lg border border-neutral-800 bg-neutral-900 text-sm">
          {lines.map((item) => (
            <Line key={item.id} item={item} machine={item.machine_name} todo={item.todo} where={<Where item={item} />} acting={acting} className="px-3 py-2" />
          ))}
          {cards.map((group) => (group.items.length === 1 ? <Single key={group.key} item={group.items[0]} acting={acting} /> : <Group key={group.key} group={group} acting={acting} />))}
        </ul>
      )}
    </section>
  );
}

/** The one mutation behind every item's button. A button's result shows under its own item (`Outcome`), and the list is read again after it. */
function useActing(): Acting {
  const client = useQueryClient();
  const settling = useMutation({
    mutationFn: settle,
    onSettled: () => client.invalidateQueries({ queryKey: key, exact: true }),
  });
  return { settling };
}

type Settling = UseMutationResult<void, Error, AttentionItem>;

/** The group's one mutation, for every item's button. */
interface Acting {
  settling: Settling;
}

/** The only item of its kind and todo: what happened, what to do and its machine, in full. */
function Single({ item, acting }: { item: AttentionItem; acting: Acting }) {
  return (
    <li className="space-y-1 px-3 py-2">
      <p className="flex items-baseline gap-2">
        <span className="font-medium text-neutral-100">{heading(item.kind, 1)}</span>
        <span className="truncate text-xs text-neutral-500">{item.machine_name}</span>
      </p>
      <p className="whitespace-pre-line text-neutral-200">
        <Ticks text={item.what} />
      </p>
      <p className="text-neutral-400">
        <Ticks text={item.todo} />
      </p>
      {acts(item) && (
        <p className="flex gap-3 pt-1">
          <Actions item={item} acting={acting} />
        </p>
      )}
      <Outcome item={item} acting={acting} />
    </li>
  );
}

/** Several items of one kind and todo: counted once, their todo and shared machine said once, one line each. */
function Group({ group, acting }: { group: AttentionGroup; acting: Acting }) {
  const id = useId();
  return (
    <li aria-labelledby={id} className="space-y-1 px-3 py-2">
      <p className="flex items-baseline gap-2">
        <span id={id} className="font-medium text-neutral-100">
          {heading(group.kind, group.items.length)}
        </span>
        {group.machine_name !== null && <span className="truncate text-xs text-neutral-500">{group.machine_name}</span>}
      </p>
      {group.todo !== null && (
        <p className="text-neutral-400">
          <Ticks text={group.todo} />
        </p>
      )}
      <ul className="space-y-0.5 pt-1">
        {group.items.map((item) => (
          <Line key={item.id} item={item} machine={group.machine_name === null ? item.machine_name : null} todo={group.todo === null ? item.todo : null} acting={acting} />
        ))}
      </ul>
    </li>
  );
}

/**
 * One item on one line: what happened (`collapsed`; the whole, then `todo`, in its title), its `machine` and `where` to go
 * when given, then its links and buttons. By click or keyboard it opens to all of what happened and `todo`, so a command
 * such as `foundryd secret set …` is there on a phone too. A group's line leaves out what the group says once (its machine,
 * its todo); a one-line alert (`oneLine`) gives both, and its link.
 */
function Line({ item, machine, todo, where, acting, className }: { item: AttentionItem; machine: string | null; todo: string | null; where?: ReactNode; acting: Acting; className?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <li className={className}>
      <div className="flex items-baseline gap-2">
        {/* w-0: a line is one unwrapped line, and without it the longest one sets the card's width (900 px on a 390 px phone); flex-1 gives it what is left. */}
        <button
          type="button"
          aria-expanded={open}
          title={todo === null ? item.what : `${item.what}\n\n${todo}`}
          onClick={() => setOpen(!open)}
          className="flex w-0 min-w-0 flex-1 items-baseline gap-1.5 text-left text-neutral-200 hover:text-neutral-50"
        >
          <span aria-hidden="true" className="text-neutral-500">
            {open ? "▾" : "▸"}
          </span>
          {/* Open, it wraps, so a phone shows the whole line. */}
          <span className={open ? "" : "truncate"}>
            <Ticks text={collapsed(item.what)} />
          </span>
        </button>
        {machine !== null && <span className="shrink-0 text-xs text-neutral-500">{machine}</span>}
        {(where || acts(item)) && (
          <span className="flex shrink-0 gap-3">
            {where}
            <Actions item={item} acting={acting} />
          </span>
        )}
      </div>
      {open && (
        <div className="space-y-1 py-1 pl-4">
          {/* The whole of what happened, when the line above is not all of it already. */}
          {item.what !== collapsed(item.what) && (
            <p className="whitespace-pre-line text-neutral-300">
              <Ticks text={item.what} />
            </p>
          )}
          {todo !== null && (
            <p className="text-neutral-400">
              <Ticks text={todo} />
            </p>
          )}
        </div>
      )}
      <Outcome item={item} acting={acting} />
    </li>
  );
}

/** Whether the item has a link or terminal to open or a button of its own. */
const acts = (item: AttentionItem) =>
  item.issue_url !== null || item.pr_url !== null || item.terminal !== null || dismissable(item) || closable(item);

function Actions({ item, acting }: { item: AttentionItem; acting: Acting }) {
  const { settling } = acting;
  return (
    <>
      {item.issue_url && (
        <a href={item.issue_url} target="_blank" rel="noreferrer" className="text-sky-400 hover:text-sky-300">
          Issue
        </a>
      )}
      {item.pr_url && (
        <a href={item.pr_url} target="_blank" rel="noreferrer" className="text-sky-400 hover:text-sky-300">
          Pull request
        </a>
      )}
      {item.terminal && (
        <Link to="/terminals/$terminalId" params={{ terminalId: item.terminal }} className="text-sky-400 hover:text-sky-300">
          Open terminal
        </Link>
      )}
      {(dismissable(item) || closable(item)) && (
        <button
          type="button"
          disabled={settling.isPending && settling.variables?.id === item.id}
          onClick={() => settling.mutate(item)}
          className="text-sky-400 hover:text-sky-300 disabled:text-neutral-500"
        >
          {closable(item) ? "Close terminal" : "Dismiss"}
        </button>
      )}
    </>
  );
}

/** Under the item: why its last button press failed. */
function Outcome({ item, acting: { settling } }: { item: AttentionItem; acting: Acting }) {
  return settling.isError && settling.variables?.id === item.id ? (
    <p role="alert" className="text-red-400">
      {settling.error.message}
    </p>
  ) : null;
}
