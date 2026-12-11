export const paths = [
  "/",
  "/shipping",
  "/timeline",
  "/terminals/$terminalId",
  "/machines",
  "/flow",
  "/factory",
  "/settings",
  "/settings/$category",
  "/settings/machines/$machine",
  "/settings/integrations/$integration",
] as const;

export function rootSearch(raw: Record<string, unknown>): { share?: string; machine?: string } {
  return {
    share: raw.share === undefined ? undefined : String(raw.share),
    machine: raw.machine === undefined ? undefined : String(raw.machine),
  };
}
