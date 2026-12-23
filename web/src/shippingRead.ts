import { workspaceShipping, type Shipping } from "./api";

export const shippingQuery = (workspace: string) => ({ queryKey: ["pr", workspace], queryFn: () => workspaceShipping(workspace) });

export const CHECKS_EVERY = 60_000;

export const checksPending = (s: Pick<Shipping, "pr"> | undefined) => s?.pr?.state === "open" && s.pr.checks === "pending";

export const SHIPPING_STALE = 30_000;
