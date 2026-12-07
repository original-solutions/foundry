import { workspaceChanges } from "./api";

export const CHANGES_EVERY = 3000;

export const GLANCE_EVERY = 15_000;

export const changesQuery = (workspace: string) => ({ queryKey: ["changes", workspace], queryFn: () => workspaceChanges(workspace) });
