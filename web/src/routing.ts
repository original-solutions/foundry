import { rootRouteId, useRouterState } from "@tanstack/react-router";

export const paths = ["/", "/terminals/$terminalId", "/machines", "/settings", "/settings/$category", "/settings/machines/$machine", "/settings/integrations/$integration"] as const;

export function rootSearch(raw: Record<string, unknown>): { share?: string } {
  return {
    share: raw.share === undefined ? undefined : String(raw.share),
  };
}

export function useOnFlow(): boolean {
  return useRouterState({
    select: (s) => {
      const leaf = s.matches[s.matches.length - 1]?.routeId;
      return leaf === undefined || leaf === "/" || leaf === rootRouteId;
    },
  });
}
