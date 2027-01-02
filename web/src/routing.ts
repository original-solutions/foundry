import { rootRouteId, useRouterState } from "@tanstack/react-router";

export const paths = ["/", "/terminals/$terminalId", "/machines", "/machines/$machine/storage", "/director", "/settings", "/settings/$category", "/settings/accounts/access", "/settings/machines/$machine", "/settings/integrations/$integration", "/settings/projects/$project/workflow"] as const;

export function rootSearch(raw: Record<string, unknown>): { share?: string; card?: string; edit?: string; blocked?: 1 } {
  return {
    share: raw.share === undefined ? undefined : String(raw.share),
    card: raw.card === undefined ? undefined : String(raw.card),
    edit: raw.edit === undefined ? undefined : String(raw.edit),
    blocked: raw.blocked === 1 || raw.blocked === "1" ? 1 : undefined,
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
