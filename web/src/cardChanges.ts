import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLeaving } from "./Archive";
import { changesQuery } from "./ChangesPanel";
import type { PullRequest } from "./api";
import type { Card } from "./lanes";
import { BOARD_BUSY_EVERY, gone, pollEvery } from "./poll";
import { SHIPPING_STALE, shippingQuery } from "./Shipping";
import { useTerminalActions } from "./TerminalMenu";

/** Whether the element is on screen, or near it; always true where the browser cannot tell. */
export function useOnScreen<T extends Element>() {
  const ref = useRef<T>(null);
  const [onScreen, setOnScreen] = useState(() => typeof IntersectionObserver === "undefined");
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver((entries) => setOnScreen(entries[entries.length - 1].isIntersecting), { rootMargin: "200px" });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, onScreen] as const;
}

/**
 * What a board card's workspace changed since its base, read as the sheet reads it, but only while
 * the card is on screen: when it comes on screen, whenever one of its terminals changes state (so
 * the end of a turn shows what the turn wrote), and every `BOARD_BUSY_EVERY` while an agent in it
 * works. A state change off screen is read when the card comes back. A failed read is tried again
 * on the timer; a workspace whose read was answered 404 or 400 (see `gone`) is not asked again, on
 * a timer or when a terminal changes state. Once its workspace is being archived, nothing is read. A card of this
 * machine's workspace and a line of the list read the same way.
 */
export function useCardChanges(card: Card, onScreen: boolean) {
  const busy = card.rows.some((r) => r.glyph === "working");
  const workspace = card.workspace.id;
  const leaving = useLeaving(workspace);
  const { data, error } = useQuery({
    ...changesQuery(workspace),
    enabled: onScreen && !leaving,
    staleTime: BOARD_BUSY_EVERY,
    retry: false,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, busy),
  });
  useStaleOnChange(card, leaving, changesQuery);
  return { data, error, leaving };
}

/**
 * Marks `card`'s workspace's read `query` out of date whenever one of its terminals changes state, once per change and from no
 * other place: read now by a reader on screen, otherwise when one comes on screen. Not while the workspace is being
 * archived (`leaving`), nor once the read was answered 404 or 400: asking again would not change the
 * answer (`gone`).
 */
function useStaleOnChange(card: Card, leaving: boolean, query: (workspace: string) => { queryKey: readonly unknown[] }) {
  const workspace = card.workspace.id;
  const client = useQueryClient();
  const states = card.rows.map((r) => `${r.terminal}:${r.glyph}`).join(" ");
  const last = useRef(states);
  useEffect(() => {
    if (last.current === states) return;
    last.current = states;
    if (leaving) return;
    const { queryKey } = query(workspace);
    if (!gone(client.getQueryState(queryKey)?.error)) void client.invalidateQueries({ queryKey, exact: true });
  }, [states, client, workspace, leaving, query]);
}

/**
 * The open pull request, draft or not, of a board card's workspace, for the link in the card's head;
 * nothing for a merged or closed one, or none. Read through the machine that owns the workspace
 * (`POST /api/workspaces/{id}/pr`), under the `shippingQuery` entry the Shipping lens and the card's
 * `ShipLine` share, so a workspace on any machine of the fleet has one. Only while the card is on
 * screen: when it comes on screen, and when one of its terminals changes state (a turn that ends may
 * have pushed or opened a pull request; this hook is the one owner that marks the entry out of date
 * then, and a card of this machine's `ShipLine` reads it as it does any entry marked so). No timer, and this hook asks for no read when the window comes back into
 * focus or online, since each read is a GitHub read on the owner (a card of this machine keeps its
 * `ShipLine`'s own reads of the same entry). A workspace whose read was answered 404 or 400 (see `gone`) is
 * not asked again, even by a card mounted after the cache let go of the reads no card showed, since
 * that answer is kept; one being archived is not read. A factory run whose status names its pull
 * request (`prUrl`) takes its link from there, so its card makes no read for it. A board served by a
 * daemon waits to know its machine first: a card of that machine is read by its `ShipLine` as it
 * mounts, and a read started before would be one more for an entry that failed.
 */
export function useCardPr(card: Card, onScreen: boolean): PullRequest | undefined {
  const workspace = card.workspace.id;
  const told = card.workspace.factory?.prUrl !== undefined;
  const leaving = useLeaving(workspace);
  const actions = useTerminalActions();
  const known = !actions || actions.here !== undefined;
  const client = useQueryClient();
  const { queryKey } = shippingQuery(workspace);
  const { data } = useQuery({
    ...shippingQuery(workspace),
    enabled: (query) => onScreen && known && !leaving && !told && !gone(query.state.error),
    ...(gone(client.getQueryState(queryKey)?.error) && { gcTime: Infinity }),
    // The error renders again too, so the line above keeps a 404 or 400 as soon as it lands.
    notifyOnChangeProps: ["data", "error"],
    staleTime: SHIPPING_STALE,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  // Even where this hook reads nothing (a run that names its pull request): the card's `ShipLine` reads the entry it marks.
  useStaleOnChange(card, leaving, shippingQuery);
  return !told && data?.pr?.state === "open" ? data.pr : undefined;
}
