import type { AttentionItem } from "./attention/attention";
import type { HeldUp, IssueKey, SessionState } from "./api";
import type { AttentionKind } from "./generated/rest";

export type CardKind = AttentionKind | `session_${SessionState}` | "no_status" | "lease_elsewhere" | "owner_ignored" | "credential_login" | "credential_missing" | `pool_${string}` | "workspaces_to_remove" | "workspace_idle";

export const cardKey = (kind: CardKind, about: string, since?: number | null): string => (since == null ? `${kind}:${about}` : `${kind}:${about}@${since}`);

export const itemCard = (item: Pick<AttentionItem, "id" | "card">): string => item.card ?? item.id;

export const waitCard = (session: { id: string; state: SessionState; since?: number | null }): string =>
  cardKey(session.state === "waiting_for_you" ? "session_waiting" : `session_${session.state}`, session.id, session.since);

export const heldCard = (held: Pick<HeldUp, "run" | "kind" | "held_since">): string => cardKey(`run_${held.kind}`, held.run, held.held_since);

export const claimCard = (project: string, issue: IssueKey): string => cardKey("foreign_claim", `${project}__${issue}`);

export const comesBack = (card: string): boolean => /@\d+$/.test(card);
