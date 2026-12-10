import { useNavigate, useParams, useRouter } from "@tanstack/react-router";
import { useCallback, type AnchorHTMLAttributes, type MouseEvent } from "react";

const TERMINAL = "/terminals/$terminalId";

export function useOpenTerminal(): (terminalId: string) => void {
  const navigate = useNavigate();
  return useCallback((terminalId: string) => void navigate({ to: TERMINAL, params: { terminalId } }), [navigate]);
}

export function useShownTerminal(): string | undefined {
  return useParams({ strict: false, select: (params) => params.terminalId });
}

export const plainClick = (event: MouseEvent): boolean =>
  !event.defaultPrevented && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey;

type TerminalLinkProps = Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href" | "onClick"> & {
  terminal: string;
  onOpen?: (terminal: string) => void;
};

export function TerminalLink({ terminal, onOpen, ...rest }: TerminalLinkProps) {
  const router = useRouter();
  const href = router.buildLocation({ to: TERMINAL, params: { terminalId: terminal } }).href;
  const onClick = onOpen
    ? (event: MouseEvent) => {
        if (!plainClick(event)) return;
        event.preventDefault();
        onOpen(terminal);
      }
    : undefined;
  return <a {...rest} href={href} onClick={onClick} />;
}
