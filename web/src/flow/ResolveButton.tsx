import { resolveConflictsRun } from "../api";
import { type Ask, AskButton, AskRefusal } from "./AskButton";
import { LucideGitPullRequestArrow } from "./icons";

const RESOLVE: Ask = {
  key: "flow-resolve-conflicts",
  send: resolveConflictsRun,
  Icon: LucideGitPullRequestArrow,
  words: { idle: "Resolve conflicts", sending: "Resolving…", sent: "Session asked" },
};

export const ResolveButton = ({ run }: { run: string }) => <AskButton ask={RESOLVE} run={run} />;

export const ResolveRefusal = ({ run }: { run: string }) => <AskRefusal ask={RESOLVE} run={run} />;
