import { workspaceShipping } from "./api";

export const shippingQuery = (workspace: string) => ({ queryKey: ["pr", workspace], queryFn: () => workspaceShipping(workspace) });

export const CHECKS_EVERY = 60_000;

export const SHIPPING_STALE = 30_000;
