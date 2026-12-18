import { rootRouteId, type SearchMiddleware, useRouterState } from "@tanstack/react-router";

export const paths = ["/", "/terminals/$terminalId", "/machines", "/settings", "/settings/$category", "/settings/machines/$machine", "/settings/integrations/$integration"] as const;

export function rootSearch(raw: Record<string, unknown>): { share?: string; card?: string; blocked?: "1" } {
  return {
    share: raw.share === undefined ? undefined : String(raw.share),
    card: raw.card === undefined ? undefined : String(raw.card),
    blocked: raw.blocked === 1 || raw.blocked === "1" ? "1" : undefined,
  };
}

type RootSearch = ReturnType<typeof rootSearch>;

export const rootSearchMiddlewares: SearchMiddleware<RootSearch>[] = [
  ({ search, next }) => {
    const out = next(search);
    return out.blocked === "1" ? { ...out, blocked: 1 as unknown as "1" } : out;
  },
];

export function useOnFlow(): boolean {
  return useRouterState({
    select: (s) => {
      const leaf = s.matches[s.matches.length - 1]?.routeId;
      return leaf === undefined || leaf === "/" || leaf === rootRouteId;
    },
  });
}
