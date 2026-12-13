export const paths = ["/", "/terminals/$terminalId", "/machines", "/settings", "/settings/$category", "/settings/machines/$machine", "/settings/integrations/$integration"] as const;

export function rootSearch(raw: Record<string, unknown>): { share?: string } {
  return {
    share: raw.share === undefined ? undefined : String(raw.share),
  };
}
