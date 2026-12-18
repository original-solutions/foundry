import { useQueryClient } from "@tanstack/react-query";
import type { ErrorComponentProps } from "@tanstack/react-router";
import { button } from "./Modal";

export function PageError({ error, reset, whole = false }: ErrorComponentProps & { whole?: boolean }) {
  const client = useQueryClient();
  const again = () => {
    void client.resetQueries({ predicate: (query) => !query.isActive() });
    reset();
  };
  return (
    <div role="alert" className="flex h-full w-full flex-col items-start gap-2 bg-neutral-950 p-6 text-sm text-neutral-300">
      <p>{whole ? "The page could not be drawn." : "This part of the page could not be drawn."}</p>
      <p className="font-mono text-xs break-words text-neutral-400">{error instanceof Error ? error.message : String(error)}</p>
      <button type="button" onClick={again} className={button}>
        Try again
      </button>
    </div>
  );
}

export function WindowError(props: ErrorComponentProps) {
  return <PageError {...props} whole />;
}
