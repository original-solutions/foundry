import { useMutation, useQuery, useQueryClient, type UseMutationResult } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useState } from "react";
import { couldNot } from "../labels";
import { pollEvery, RETRY_EVERY } from "../poll";
import { Ticks } from "../Ticks";
import { attentionItems, byTodo, closable, collapsed, dismissable, heading, retryable, settle, type AttentionGroup, type AttentionItem } from "./attention";

/** How often the list is read, so an item shows within 5 seconds of what raised it. */
export const ATTENTION_EVERY = 2000;

const key = ["attention"];

/**
 * What needs a person across the fleet that is not a session's question, stall or failure (those
 * lead from the strip beside it, `NextUp`): a card at the head of the page while anything does,
 * nothing otherwise. Each item says what happened, what to do and on which machine, with its terminal one
 * click away. Items of one kind that say the same thing to do share a card that says that todo once and lists each item on a line of its own. A "setting overwritten" item is dismissed here, and a "setup failed" item clears by closing its
 * exited terminal here; a "run stuck" item the daemon marks retryable is retried here, which moves its issue back to ready so the factory claims it again; every other clears on its own.
 * `folded` starts it folded to its count, each time the card shows.
 */
export function AttentionList({ folded = false }: { folded?: boolean }) {
  const { data, error } = useQuery({
    queryKey: key,
    queryFn: attentionItems,
    refetchInterval: pollEvery(ATTENTION_EVERY, true),
    retry: false,
  });
  // A list never read is not an empty one: say so, so a failed read is not taken for "nothing needs you".
  if (!data && error)
    return (
      <section aria-label="Needs attention" className="pointer-events-auto flex-[1_1_auto] rounded-lg border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm text-neutral-400 shadow-lg shadow-black/50">
        {couldNot("check what needs attention", error)} It tries again every {RETRY_EVERY / 1000} seconds.
      </section>
    );
  const items = data ?? [];
  return items.length > 0 ? <Items items={items} folded={folded} /> : null;
}

/** What a retry that answered 204 says under its item. */
export const BACK_ON_READY = "Back on factory:ready. The factory claims it on its next pass.";

/**
 * Mounted while anything needs attention, so the fold starts over when the card shows again, as the waiting list's does.
 * A retried item stays listed until the factory's next pass claims its issue, so the card keeps which items it retried
 * and says so under each in place of its Retry, until that item leaves the list.
 */
function Items({ items, folded }: { items: AttentionItem[]; folded: boolean }) {
  const client = useQueryClient();
  const [open, setOpen] = useState(!folded);
  const [retried, setRetried] = useState<ReadonlySet<string>>(new Set());
  const settling = useMutation({
    mutationFn: settle,
    onSuccess: (_, item) => {
      if (retryable(item)) setRetried((ids) => new Set(ids).add(item.id));
    },
    onSettled: () => client.invalidateQueries({ queryKey: key, exact: true }),
  });
  // Forget a retried item once a read leaves it out, so it offers Retry again if it comes back.
  const [read, setRead] = useState(items);
  if (read !== items) {
    setRead(items);
    const listed = new Set(items.map((item) => item.id));
    if ([...retried].some((id) => !listed.has(id))) setRetried(new Set([...retried].filter((id) => listed.has(id))));
  }
  const acting: Acting = { settling, retried };

  return (
    <section
      aria-label="Needs attention"
      // Folded, it sits beside the strip to the next that needs you; open, it takes a row of its own.
      className={`${open ? "basis-full" : "flex-[1_1_auto]"} pointer-events-auto rounded-lg border border-amber-700/60 bg-neutral-900 text-sm shadow-lg shadow-black/50`}
    >
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex w-full items-center gap-2 px-3 py-2 text-left font-medium text-amber-300 hover:bg-neutral-800/60"
      >
        <span aria-hidden="true">!</span>
        <span className="flex-1">
          {items.length} {items.length === 1 ? "needs" : "need"} attention
        </span>
        <span aria-hidden="true" className="text-neutral-500">
          {open ? "▾" : "▴"}
        </span>
      </button>
      {open && (
        <ul className="max-h-[50vh] divide-y divide-neutral-800 overflow-y-auto border-t border-neutral-800">
          {byTodo(items).map((group) =>
            group.items.length === 1 ? (
              <Single key={group.key} item={group.items[0]} acting={acting} />
            ) : (
              <Group key={group.key} group={group} acting={acting} />
            ),
          )}
        </ul>
      )}
    </section>
  );
}

type Settling = UseMutationResult<void, Error, AttentionItem>;

/** The card's one mutation for every item's button, and the items whose retry it has already answered 204 for. */
interface Acting {
  settling: Settling;
  retried: ReadonlySet<string>;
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
      {acts(item, acting) && (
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
          <Line key={item.id} item={item} group={group} acting={acting} />
        ))}
      </ul>
    </li>
  );
}

/** One item of a group: what happened on one line (`collapsed`), opening to all of it and anything the group does not say for it. */
function Line({ item, group, acting }: { item: AttentionItem; group: AttentionGroup; acting: Acting }) {
  const [open, setOpen] = useState(false);
  return (
    <li>
      <div className="flex items-baseline gap-2">
        {/* w-0: a line is one unwrapped line, and without it the longest one sets the card's width (900 px on a 390 px phone); flex-1 gives it what is left. */}
        <button
          type="button"
          aria-expanded={open}
          title={item.what}
          onClick={() => setOpen(!open)}
          className="flex w-0 min-w-0 flex-1 items-baseline gap-1.5 text-left text-neutral-200 hover:text-neutral-50"
        >
          <span aria-hidden="true" className="text-neutral-500">
            {open ? "▾" : "▸"}
          </span>
          <span className="truncate">
            <Ticks text={collapsed(item.what)} />
          </span>
        </button>
        {group.machine_name === null && <span className="shrink-0 text-xs text-neutral-500">{item.machine_name}</span>}
        {acts(item, acting) && (
          <span className="flex shrink-0 gap-3">
            <Actions item={item} acting={acting} />
          </span>
        )}
      </div>
      {open && (
        <div className="space-y-1 py-1 pl-4">
          <p className="whitespace-pre-line text-neutral-300">
            <Ticks text={item.what} />
          </p>
          {group.todo === null && (
            <p className="text-neutral-400">
              <Ticks text={item.todo} />
            </p>
          )}
        </div>
      )}
      <Outcome item={item} acting={acting} />
    </li>
  );
}

/** Whether the item still offers a retry: it is retryable and the card has not had a 204 for its retry yet. */
const offersRetry = (item: AttentionItem, { retried }: Acting) => retryable(item) && !retried.has(item.id);

/** Whether the item has a link or terminal to open or a button of its own. */
const acts = (item: AttentionItem, acting: Acting) =>
  item.issue_url !== null || item.pr_url !== null || item.terminal !== null || dismissable(item) || closable(item) || offersRetry(item, acting);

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
      {offersRetry(item, acting) && (
        <button
          type="button"
          disabled={settling.isPending && settling.variables?.id === item.id}
          onClick={() => settling.mutate(item)}
          className="text-sky-400 hover:text-sky-300 disabled:text-neutral-500"
        >
          Retry
        </button>
      )}
    </>
  );
}

/** Under the item: why its last button press failed, or that its retry put it back on factory:ready. */
function Outcome({ item, acting: { settling, retried } }: { item: AttentionItem; acting: Acting }) {
  if (settling.isError && settling.variables?.id === item.id)
    return (
      <p role="alert" className="text-red-400">
        {settling.error.message}
      </p>
    );
  return retried.has(item.id) ? (
    <p role="status" className="text-emerald-400">
      {BACK_ON_READY}
    </p>
  ) : null;
}
