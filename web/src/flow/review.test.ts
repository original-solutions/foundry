import { describe, expect, it } from "vitest";
import type { AnyRecord, SessionState } from "../api";
import { fleet } from "../fleet";
import type { ReviewSession } from "../generated/wire";
import { ME, session, settings, terminal, workspace } from "../test-fixtures";
import { reviewsIn, type FlowReview } from "./review";

const PANEL = [
  { id: "bugs", name: "Bug analyst" },
  { id: "security", name: "Security" },
];

interface Seat {
  persona: string;
  state?: SessionState;
  open?: boolean;
  version?: number;
  id?: string;
  place?: string;
  review?: Partial<ReviewSession>;
}

function seat({ persona, state = "working", open = true, version = 1, place = "w1", id = `${persona}-${version}`, review = {} }: Seat): AnyRecord[] {
  const made = session(ME, id, place, `t-${id}`, state, { version });
  if (made.kind !== "session") throw new Error("not a session");
  return [
    terminal(ME, `t-${id}`, place, open ? "running" : "exited", { deleted: !open }),
    { ...made, body: { ...made.body, conversation: `c-${id}`, review: { pull_request: 41, round: 7, pr_round: 3, persona, head: "abc", panel: PANEL, ...review } } },
  ];
}

const reviews = (...records: AnyRecord[]): FlowReview[] => {
  const all = [workspace(ME, "w1", "gate"), ...records];
  return reviewsIn(all, fleet(all, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }), {}, [ME]));
};
const only = (...records: AnyRecord[]) => {
  const found = reviews(...records);
  expect(found).toHaveLength(1);
  return found[0];
};
const texts = (review: FlowReview) => review.rows.map((row) => [row.name, row.state, row.text]);
const ended = (extra: Partial<ReviewSession> = {}): Partial<ReviewSession> => ({ outcome: "finished", end: { score: 4, open: 2 }, ...extra });

describe("a pull request's review", () => {
  it("names the round of the pull request and the findings so far while it runs", () => {
    const review = only(...seat({ persona: "bugs", state: "finished", review: { findings: 2 } }), ...seat({ persona: "security" }));
    expect(review).toMatchObject({ project: "p1", pullRequest: 41, state: "running", line: "Review · round 3 · 2 findings", count: "1 of 3 done" });
    expect(texts(review)).toEqual([
      ["Bug analyst", "done", "2 findings"],
      ["Security", "working", "Working"],
      ["Checker", "waiting", "Waits for the others"],
    ]);
  });

  it("says no findings yet until one is found", () => {
    expect(only(...seat({ persona: "bugs" })).line).toBe("Review · round 3 · no findings yet");
  });

  it("shows a persona that has not started", () => {
    expect(texts(only(...seat({ persona: "bugs" })))[1]).toEqual(["Security", "waiting", "Waits to start"]);
  });

  it("gives the open findings, the score and what the checker kept after it", () => {
    const review = only(
      ...seat({ persona: "bugs", open: false, state: "finished", review: ended({ findings: 1 }) }),
      ...seat({ persona: "security", open: false, state: "finished", review: ended({ findings: 0 }) }),
      ...seat({ persona: "checker", open: false, state: "finished", review: ended({ checked: { kept: 2, joined: 1 } }) }),
    );
    expect(review).toMatchObject({ state: "finished", line: "Review · round 3 · 2 findings", count: "4/5", open: 2 });
    expect(texts(review)).toEqual([
      ["Bug analyst", "done", "1 finding"],
      ["Security", "done", "No findings"],
      ["Checker", "done", "2 kept · 1 joined"],
    ]);
    expect(review.rows.every((row) => row.session?.settled)).toBe(true);
  });

  it("says what the checker dropped", () => {
    const review = only(...seat({ persona: "checker", review: { checked: { kept: 1, joined: 0, dropped: 2 } } }));
    expect(review.rows[2].text).toBe("1 kept · 2 dropped");
  });

  it("says the checker did not run when nothing was found", () => {
    const review = only(...seat({ persona: "bugs", open: false, state: "finished", review: ended({ findings: 0, end: { score: 5, open: 0 } }) }));
    expect(review.line).toBe("Review · round 3 · no findings");
    expect(review.rows[2]).toMatchObject({ state: "unrun", text: "Did not run" });
  });

  it("shows an incomplete review with what failed and why", () => {
    const end = { outcome: "incomplete" as const, end: { why: "Security: it gave no answer" } };
    const review = only(...seat({ persona: "bugs", open: false, state: "finished", review: { ...end, findings: 2 } }), ...seat({ persona: "security", open: false, state: "failed", review: end }));
    expect(review).toMatchObject({ state: "incomplete", line: "Review · round 3 · incomplete", why: "Security: it gave no answer" });
    expect(texts(review)).toEqual([
      ["Bug analyst", "done", "2 findings"],
      ["Security", "failed", "Failed"],
      ["Checker", "unrun", "Did not run"],
    ]);
  });

  it("shows a persona that was still at work when another failed as stopped", () => {
    const end = { outcome: "incomplete" as const, end: { why: "Security: it gave no answer" } };
    const review = only(...seat({ persona: "bugs", open: false, state: "finished", review: end }), ...seat({ persona: "security", open: false, state: "failed", review: end }));
    expect(review.rows[0]).toMatchObject({ state: "unrun", text: "Stopped" });
  });

  it("shows the newest review by its round, whatever record changed last", () => {
    const review = only(
      ...seat({ persona: "bugs", id: "old", version: 90, review: ended({ round: 6, pr_round: 2, findings: 5 }) }),
      ...seat({ persona: "bugs", id: "new", version: 2, review: { round: 7, pr_round: 3 } }),
    );
    expect(review.line).toBe("Review · round 3 · no findings yet");
    expect(review.rows[0].session?.session).toBe("new");
  });

  it("gives a persona that was started again the session that answered", () => {
    const review = only(...seat({ persona: "bugs", id: "first", version: 9, open: false, state: "failed" }), ...seat({ persona: "bugs", id: "second", version: 2, review: { findings: 1 } }));
    expect(review.rows[0]).toMatchObject({ text: "1 finding", session: { session: "second" } });
  });

  it("gives a persona that was started again the one at work before one that closed", () => {
    const review = only(...seat({ persona: "bugs", id: "first", version: 9, open: false, state: "failed" }), ...seat({ persona: "bugs", id: "second", version: 2 }));
    expect(review.rows[0].session?.session).toBe("second");
  });

  it("says when a persona waits for a person", () => {
    expect(only(...seat({ persona: "bugs", state: "waiting_for_you" })).rows[0]).toMatchObject({ state: "working", text: "Needs you", warn: true });
  });

  it("keeps the findings of a session a person resumed", () => {
    const review = only(...seat({ persona: "bugs", state: "working", review: ended({ findings: 1 }) }));
    expect(review.state).toBe("finished");
    expect(review.rows[0]).toMatchObject({ state: "done", text: "1 finding" });
    expect(review.rows[0].session?.settled).toBeUndefined();
  });

  it("reads a record written before the panel was on it", () => {
    const review = only(...seat({ persona: "bugs", review: { panel: undefined, pr_round: undefined } }));
    expect(review.line).toBe("Review · round 7 · no findings yet");
    expect(review.rows.map((row) => row.persona)).toEqual(["bugs", "checker"]);
  });

  it("finds no review in a try of a persona, a deleted session or an ordinary one", () => {
    const [shell, gone] = seat({ persona: "bugs" });
    expect(reviews(...seat({ persona: "bugs", review: { pull_request: undefined } }), shell, { ...gone, deleted: true }, session(ME, "s", "w1", "t", "working"))).toEqual([]);
  });

  it("tells pull requests apart", () => {
    expect(reviews(...seat({ persona: "bugs" }), ...seat({ persona: "bugs", id: "x", review: { pull_request: 42 } })).map((r) => r.pullRequest)).toEqual([41, 42]);
  });
});
