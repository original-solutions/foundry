import type { ReactNode } from "react";
import { choiceOf, voterOf } from "./councilVote";
import type { CouncilAsked } from "./generated/wire";

interface Props {
  question: string;
  choices: string[];
  leaning: number;
  why: string;
  asked: CouncilAsked | undefined;
  strong: string;
  rule: string;
  children?: ReactNode;
}

export function CouncilQuestion({ question, choices, leaning, why, asked, strong, rule, children }: Props) {
  const votes = asked?.votes ?? [];
  return (
    <>
      <p className={`whitespace-pre-wrap ${strong}`}>{question}</p>
      <ul aria-label="Choices">
        {choices.map((_, at) => (
          <li key={at}>{choiceOf(choices, at + 1)}</li>
        ))}
      </ul>
      <p className="whitespace-pre-wrap">{`The Director leans to: ${choices[leaning - 1] ?? choiceOf(choices, leaning)}. ${why}`}</p>
      {children}
      {votes.length > 0 && (
        <ul aria-label="Votes" className={`flex flex-col gap-1 border-l-2 ${rule}`}>
          {votes.map((vote) => (
            <li key={vote.member}>
              <p className="flex flex-wrap gap-x-2">
                <span>{vote.member}</span>
                <span className="min-w-0 break-words">{voterOf(vote)}</span>
                <span className={`min-w-0 break-words ${strong}`}>{choiceOf(choices, vote.choice)}</span>
              </p>
              <p className="whitespace-pre-wrap">{vote.why}</p>
            </li>
          ))}
        </ul>
      )}
      {asked?.decided !== undefined && <p className={strong}>{`The council decided: ${choiceOf(choices, asked.decided)}`}</p>}
    </>
  );
}
