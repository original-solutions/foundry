import { type ReactNode, useEffect, useEffectEvent, useLayoutEffect, useRef } from "react";
import { matches, useWidth } from "../media";
import { aimAt, aimedAt, inView, keepPlace, lookAtColumn, placeIn, settleColumn, useColumnInView } from "./columnInView";
import type { Column } from "./place";
import { useFirstPrReads } from "./useFlowBoard";

const SETTLE_BY = 2000;

const pageOf = (root: ParentNode | null | undefined, column: Column) => root?.querySelector<HTMLElement>(`[data-column="${column}"]`) ?? undefined;

export const pageInView = (root: ParentNode | null | undefined) => root?.querySelector<HTMLElement>("[data-column][data-in-view]") ?? undefined;

function putBack(pager: HTMLElement) {
  for (const page of pager.querySelectorAll<HTMLElement>("[data-column]")) page.scrollTop = placeIn(page.dataset.column as Column);
}

const glide = (): ScrollBehavior => (matches("(prefers-reduced-motion: reduce)", false) ? "auto" : "smooth");

export function goToColumn(column: Column, root: ParentNode = document) {
  lookAtColumn(column);
  const page = pageOf(root, column);
  if (!page) return;
  aimAt(column);
  page.scrollIntoView?.({ behavior: glide(), block: "nearest", inline: "center" });
}

export function bringCard(root: ParentNode | null, column: Column, key: string, slide: boolean): boolean {
  lookAtColumn(column);
  const page = pageOf(root, column);
  const card = [...(page?.querySelectorAll<HTMLElement>("article[data-card]") ?? [])].find((a) => a.dataset.card === key);
  if (page) aimAt(column);
  (card ?? page)?.scrollIntoView?.({ behavior: slide ? glide() : "auto", block: "nearest", inline: "center" });
  return card !== undefined;
}

export function PhoneColumns({ shown, whole, remembering, full, room, page }: { shown: Column[]; whole: boolean; remembering: boolean; full: boolean; room: boolean; page: (id: Column) => ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const width = useWidth(box);
  const { current, settled } = useColumnInView(shown);
  const guessing = !settled && !whole && !remembering && current !== "merge";
  const line = shown.join(" ");
  const reading = useFirstPrReads() > 0;
  const lefts = useRef<Partial<Record<Column, number>>>({});
  const at = useRef(0);
  const settle = useEffectEvent(() => {
    if (current !== undefined) settleColumn(current);
  });
  useEffect(() => {
    if (!settled && whole && !reading) settle();
  }, [settled, whole, reading]);
  useEffect(() => {
    if (settled || remembering) return;
    const timer = setTimeout(() => settle(), SETTLE_BY);
    return () => clearTimeout(timer);
  }, [settled, remembering]);
  const stay = useEffectEvent(() => {
    const now = inView(shown);
    if (now !== undefined) lookAtColumn(now);
  });
  useEffect(() => {
    if (settled && whole) stay();
  }, [settled, whole, line]);
  const measure = () => {
    const element = box.current;
    if (!element) return {};
    const pages = [...element.querySelectorAll<HTMLElement>("[data-column]")];
    return Object.fromEntries(pages.map((one) => [one.dataset.column, one.offsetLeft + (one.offsetWidth - element.clientWidth) / 2])) as Partial<Record<Column, number>>;
  };
  const placed = useRef<Column>(undefined);
  const put = useEffectEvent(() => {
    const element = box.current;
    if (!element || current === undefined) return;
    const was = lefts.current[current];
    const off = placed.current === current && aimedAt() === undefined && was !== undefined ? at.current - was : 0;
    lefts.current = measure();
    aimAt(undefined);
    placed.current = current;
    at.current = Math.max(0, (lefts.current[current] ?? 0) + off);
    element.scrollLeft = at.current;
  });
  useLayoutEffect(() => put(), [line, width]);
  const enter = useEffectEvent(() => {
    const element = box.current;
    if (!element) return;
    putBack(element);
    const board = element.closest("[data-board-scroll]");
    if (board && !full) board.scrollTop = board.scrollHeight;
  });
  useLayoutEffect(() => enter(), []);
  const follow = (ended: boolean) => {
    const element = box.current;
    if (!element) return;
    at.current = element.scrollLeft;
    const near = [...shown].sort((a, b) => Math.abs((lefts.current[a] ?? 0) - at.current) - Math.abs((lefts.current[b] ?? 0) - at.current))[0];
    const aim = aimedAt();
    if (aim !== undefined && !ended) {
      if (Math.abs((lefts.current[aim] ?? 0) - at.current) < 2) aimAt(undefined);
      return;
    }
    aimAt(undefined);
    if (near === undefined || near === inView(shown)) return;
    placed.current = near;
    lookAtColumn(near);
  };
  const touch = () => {
    aimAt(undefined);
    if (current !== undefined) settleColumn(current);
  };
  return (
    <div
      ref={box}
      data-columns
      onScroll={(event) => event.target === box.current && follow(false)}
      onScrollEnd={(event) => event.target === box.current && follow(true)}
      onPointerDown={touch}
      onWheel={touch}
      onKeyDown={touch}
      className={`relative flex grow basis-0 snap-x snap-mandatory gap-2.5 overflow-x-auto overflow-y-hidden overscroll-x-contain px-[22px] [scrollbar-width:none] ${guessing ? "invisible" : ""} ${full ? "min-h-[calc(100cqh-63px)]" : "min-h-[min(16rem,calc(100cqh-63px))]"}`}
    >
      {shown.map((id) => (
        <div
          key={id}
          data-column={id}
          data-in-view={id === current || undefined}
          onScroll={(event) => event.target === event.currentTarget && keepPlace(id, event.currentTarget.scrollTop)}
          className={`w-full shrink-0 snap-center snap-always overflow-x-hidden overflow-y-auto pt-4 [scrollbar-width:none] ${room ? "pb-21" : "pb-7"}`}
        >
          {page(id)}
        </div>
      ))}
    </div>
  );
}
