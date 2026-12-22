import { type CSSProperties, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";

export const GENERATION =
  "Generation: how many times this project's lease has been taken. The machine holding it renews it every minute without changing the number; it goes up by one each time a machine takes it over.";

const WIDTH = 288;
const GAP = 6;
const LINGER = 150;

function placeBy(trigger: HTMLElement): CSSProperties {
  const at = trigger.getBoundingClientRect();
  const left = Math.max(8, Math.min(at.left, window.innerWidth - WIDTH - 8));
  const room = window.innerHeight - at.bottom > 112;
  return { left, maxWidth: `min(${WIDTH}px, calc(100vw - 16px))`, ...(room ? { top: at.bottom + GAP } : { bottom: window.innerHeight - at.top + GAP }) };
}

export function Term({ word, definition, tabStop = true }: { word: string; definition: string; tabStop?: boolean }) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const tip = useRef<HTMLSpanElement>(null);
  const leaving = useRef<number | undefined>(undefined);
  const press = useRef<{ mouse: boolean; was: boolean } | null>(null);
  const [place, setPlace] = useState<CSSProperties | null>(null);
  const open = place !== null;
  const stay = () => window.clearTimeout(leaving.current);
  const show = () => {
    stay();
    if (trigger.current) setPlace(placeBy(trigger.current));
  };
  const hide = () => setPlace(null);
  const leave = () => {
    stay();
    leaving.current = window.setTimeout(hide, LINGER);
  };

  useEffect(() => () => window.clearTimeout(leaving.current), []);

  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => e.target instanceof Node && !trigger.current?.contains(e.target) && !tip.current?.contains(e.target) && hide();
    const escape = (e: KeyboardEvent) => e.key === "Escape" && hide();
    const moved = () => (trigger.current && document.activeElement === trigger.current ? setPlace(placeBy(trigger.current)) : hide());
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", escape);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", escape);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", hide);
    };
  }, [open]);

  return (
    <>
      <button
        ref={trigger}
        type="button"
        data-term
        tabIndex={tabStop ? 0 : -1}
        aria-describedby={id}
        onPointerEnter={(e) => e.pointerType === "mouse" && show()}
        onPointerLeave={(e) => e.pointerType === "mouse" && leave()}
        onPointerDown={(e) => (press.current = { mouse: e.pointerType === "mouse", was: open })}
        onFocus={show}
        onBlur={hide}
        onClick={(e) => {
          const pressed = press.current;
          press.current = null;
          if (pressed?.mouse) return;
          if (pressed && e.detail > 0 ? pressed.was : open) hide();
          else show();
        }}
        className="cursor-help rounded-sm underline decoration-(--set-dim) decoration-dotted underline-offset-[3px] hover:text-(--set-text) hover:decoration-(--set-muted) focus-visible:outline focus-visible:outline-1 focus-visible:outline-offset-1 focus-visible:outline-(--set-muted)"
      >
        {word}
      </button>
      {createPortal(
        <span
          ref={tip}
          id={id}
          role="tooltip"
          onPointerEnter={stay}
          onPointerLeave={(e) => e.pointerType === "mouse" && leave()}
          hidden={!open}
          style={place ?? undefined}
          className="fixed z-50 rounded-md border border-(--set-border) bg-(--set-raised) px-2.5 py-1.5 text-xs leading-snug font-normal text-(--set-text) normal-case shadow-lg shadow-(--set-shadow)"
        >
          {definition}
        </span>,
        document.body,
      )}
    </>
  );
}

export function Defined({ text, tabStop }: { text: string; tabStop?: boolean }) {
  const at = text.search(/\bgeneration\b/);
  if (at < 0) return text;
  const word = "generation";
  return (
    <>
      {text.slice(0, at)}
      <Term word={word} definition={GENERATION} tabStop={tabStop} />
      {text.slice(at + word.length)}
    </>
  );
}
