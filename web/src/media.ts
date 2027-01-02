import { useLayoutEffect, useState, type RefObject } from "react";

export const MD = "(min-width: 768px)";
export const SETTINGS_MENU = "(min-width: 720px)";
export const XL = "(min-width: 80rem)";

export function matches(query: string, fallback: boolean): boolean {
  return typeof matchMedia === "function" ? matchMedia(query).matches : fallback;
}

export function useMediaQuery(query: string, fallback: boolean): boolean {
  const [now, setNow] = useState(() => matches(query, fallback));
  useLayoutEffect(() => {
    if (typeof matchMedia !== "function") return;
    const media = matchMedia(query);
    const change = () => setNow(media.matches);
    change();
    media.addEventListener?.("change", change);
    return () => media.removeEventListener?.("change", change);
  }, [query]);
  return now;
}

export function useMeasuredWidth(ref: RefObject<HTMLElement | null>): number | undefined {
  const [width, setWidth] = useState<number>();
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const measure = () => setWidth(element.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}

export const useWidth = (ref: RefObject<HTMLElement | null>): number | undefined => useMeasuredWidth(ref) || undefined;
