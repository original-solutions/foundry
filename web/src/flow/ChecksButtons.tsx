import { fixChecksRun, rerunChecksRun } from "../api";
import { type Ask, AskButton, AskRefusal } from "./AskButton";

const ASKS: Ask[] = [
  { key: "flow-rerun-checks", send: rerunChecksRun, words: { idle: "Re-run checks", sending: "Re-running…", sent: "Re-run asked" } },
  { key: "flow-fix-checks", send: fixChecksRun, words: { idle: "Fix checks", sending: "Resolving…", sent: "Session asked" } },
];

export const ChecksButtons = ({ run }: { run: string }) => ASKS.map((ask) => <AskButton key={ask.key} ask={ask} run={run} />);

export const ChecksRefusals = ({ run }: { run: string }) => ASKS.map((ask) => <AskRefusal key={ask.key} ask={ask} run={run} />);
