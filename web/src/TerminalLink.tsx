import type { AnchorHTMLAttributes, MouseEvent } from "react";

export const terminalPath = (terminal: string): string => `/terminals/${encodeURIComponent(terminal)}`;

export const plainClick = (event: MouseEvent): boolean =>
  !event.defaultPrevented && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey;

type TerminalLinkProps = Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href" | "onClick"> & {
  terminal: string;
  onOpen?: (terminal: string) => void;
};

export function TerminalLink({ terminal, onOpen, ...rest }: TerminalLinkProps) {
  const onClick = onOpen
    ? (event: MouseEvent) => {
        if (!plainClick(event)) return;
        event.preventDefault();
        onOpen(terminal);
      }
    : undefined;
  return <a {...rest} href={terminalPath(terminal)} onClick={onClick} />;
}
