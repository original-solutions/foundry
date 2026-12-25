import type { OpenDecision } from "../generated/rest";
import shared from "../recorded_decision_cases.json?raw";

export interface RecordedDecision {
  issue: number;
  run: string;
  title: string;
  told: OpenDecision;
}

export const RECORDED: RecordedDecision[] = (JSON.parse(shared) as { cases: RecordedDecision[] }).cases;
