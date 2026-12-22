import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DirectorProposals, type SummaryEntry } from "./DirectorProposals";
import { directorLearningsKey } from "./directorApi";
import { fakeDaemon, json, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const by = "0b7e4c1e-5d0f-4a53-9a30-2f4d1c8f6a11";
const contract = `{
  "kind": "summary",
  "stamp": { "seq": 42, "by": "${by}" },
  "text": "The summary's text",
  "learnings": [
    {
      "project": "6c1c2a52-8a0b-4c0e-9f43-7d5f0a1b2c3d",
      "project_name": "foundry",
      "text": "The proposed learning",
      "events": ["The short text of an event it rests on"],
      "saved": false
    }
  ]
}`;

const summary = (...learnings: Partial<SummaryEntry["learnings"][number]>[]): SummaryEntry => {
  const entry = JSON.parse(contract) as SummaryEntry;
  return { ...entry, learnings: learnings.map((learning) => ({ ...entry.learnings[0], ...learning })) };
};
const saveOf = (index: number) => `/api/director/summaries/42/${by}/learnings/${index}/save`;
const item = (text: string) => screen.getByText(text).closest("li") as HTMLElement;
const save = (proposal: HTMLElement) => within(proposal).queryByRole("button", { name: /^Save/ });

function swapping(first: SummaryEntry) {
  let set: (summary: SummaryEntry) => void = () => {};
  function Swap() {
    const [summary, setSummary] = useState(first);
    set = setSummary;
    return <DirectorProposals summary={summary} />;
  }
  return { Swap, show: (summary: SummaryEntry) => act(() => set(summary)) };
}

describe("hand off", () => {
  it("shows each proposed learning with its project, the events it rests on and Save", async () => {
    fakeDaemon({});
    await renderApp(<DirectorProposals summary={JSON.parse(contract) as SummaryEntry} />);

    const proposal = item("The proposed learning");
    expect(within(proposal).getByText("foundry")).toBeTruthy();
    expect(within(proposal).getByText("The short text of an event it rests on")).toBeTruthy();
    expect(save(proposal)?.textContent).toBe("Save");
    expect(within(proposal).queryByText("Saved")).toBeNull();
  });

  it("keeps two proposals with the same words apart, each with its own project", async () => {
    fakeDaemon({});
    await renderApp(<DirectorProposals summary={summary({ project_name: "foundry" }, { project: "p2", project_name: "softfac", events: ["One", "Two"] })} />);

    const items = screen.getAllByText("The proposed learning").map((text) => text.closest("li") as HTMLElement);
    expect(items.length).toBe(2);
    expect(within(items[0]).getByText("foundry")).toBeTruthy();
    expect(within(items[1]).getByText("softfac")).toBeTruthy();
    expect(within(items[1]).getByText("One")).toBeTruthy();
    expect(within(items[1]).getByText("Two")).toBeTruthy();
  });

  it("says Saved in place of Save for a proposal the entry says is saved", async () => {
    fakeDaemon({});
    await renderApp(<DirectorProposals summary={summary({ text: "First", saved: true }, { text: "Second" })} />);

    expect(within(item("First")).getByText("Saved")).toBeTruthy();
    expect(save(item("First"))?.textContent === "Save").toBe(false);
    expect(save(item("Second"))?.textContent).toBe("Save");
  });

  it("sends a Save by the summary's stamp and the proposal's place in the list, then says Saved", async () => {
    let answer: (response: Response) => void = () => {};
    const { reads } = fakeDaemon({ [`POST ${saveOf(1)}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    const { client } = await renderApp(<DirectorProposals summary={summary({ text: "First" }, { text: "Second" })} />);
    client.setQueryData([...directorLearningsKey, "p1", 1], []);

    fireEvent.click(save(item("Second"))!);
    await waitFor(() => expect((save(item("Second")) as HTMLButtonElement).disabled).toBe(true));
    fireEvent.click(save(item("Second"))!);
    answer(json(200, { saved: true }));

    expect(await within(item("Second")).findByText("Saved")).toBeTruthy();
    expect(save(item("Second"))?.textContent === "Save").toBe(false);
    expect(reads).toEqual([{ url: saveOf(1), method: "POST", body: undefined }]);
    expect(save(item("First"))?.textContent).toBe("Save");
    expect(client.getQueryState([...directorLearningsKey, "p1", 1])?.isInvalidated).toBe(true);
  });

  it("moves focus from the pressed Save to the Saved that takes its place", async () => {
    fakeDaemon({ [`POST ${saveOf(0)}`]: () => json(200, { saved: true }) });
    await renderApp(<DirectorProposals summary={summary({})} />);
    const pressed = save(item("The proposed learning"))!;
    pressed.focus();
    fireEvent.click(pressed);
    const saved = await screen.findByText("Saved");
    await waitFor(() => expect(document.activeElement).toBe(saved));
  });

  it("leaves focus where the person moved it when a Save is answered", async () => {
    let answer: (response: Response) => void = () => {};
    fakeDaemon({ [`POST ${saveOf(0)}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    await renderApp(<DirectorProposals summary={summary({ text: "First" }, { text: "Second" })} />);
    fireEvent.click(save(item("First"))!);
    await waitFor(() => expect((save(item("First")) as HTMLButtonElement).disabled).toBe(true));
    const second = save(item("Second"))!;
    second.focus();
    answer(json(200, { saved: true }));
    await within(item("First")).findByText("Saved");
    expect(document.activeElement).toBe(second);
  });

  it("returns focus to Save after each refusal that finds it lost, and not when the person moved it", async () => {
    let answer: ((response: Response) => void) | undefined;
    fakeDaemon({ [`POST ${saveOf(0)}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    await renderApp(<DirectorProposals summary={summary({ text: "First" }, { text: "Second" })} />);
    const refused = async (whilePending: () => void) => {
      const pressed = save(item("First")) as HTMLButtonElement;
      pressed.focus();
      fireEvent.click(pressed);
      await waitFor(() => expect(pressed.disabled && answer).toBeTruthy());
      whilePending();
      answer!(json(503, { error: "not now" }));
      answer = undefined;
      await waitFor(() => expect(pressed.disabled).toBe(false));
      return pressed;
    };
    const blur = () => (document.activeElement as HTMLElement).blur();
    for (let press = 0; press < 2; press++) {
      const pressed = await refused(blur);
      await waitFor(() => expect(document.activeElement).toBe(pressed));
    }
    const second = save(item("Second"))!;
    await refused(() => second.focus());
    expect(document.activeElement).toBe(second);
  });

  it("leaves focus alone when a proposal is Saved from the start", async () => {
    fakeDaemon({});
    await renderApp(<DirectorProposals summary={summary({ saved: true })} />);
    expect(document.activeElement === screen.getByText("Saved")).toBe(false);
  });

  it("shows why a Save was refused and leaves Save to press again", async () => {
    fakeDaemon({ [`POST ${saveOf(0)}`]: () => json(503, { error: "this machine no longer acts as coordinator" }) });
    await renderApp(<DirectorProposals summary={summary({})} />);

    fireEvent.click(save(item("The proposed learning"))!);

    expect((await screen.findByRole("alert")).textContent).toBe("this machine no longer acts as coordinator");
    expect((save(item("The proposed learning")) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByText("Saved")).toBeNull();
  });

  it("does not carry a Saved over to the next summary's proposal in the same place", async () => {
    fakeDaemon({ [`POST ${saveOf(0)}`]: () => json(200, { saved: true }) });
    const first = summary({ text: "First" });
    const next = { ...summary({ text: "Next" }), stamp: { seq: 43, by } };
    const { Swap, show } = swapping(first);
    await renderApp(<Swap />);
    fireEvent.click(save(item("First"))!);
    await within(item("First")).findByText("Saved");

    show(next);

    expect(save(item("Next"))?.textContent).toBe("Save");
    expect(screen.queryByText("Saved")).toBeNull();
  });

  it("shows nothing for a summary with no proposal", async () => {
    fakeDaemon({});
    const { container } = await renderApp(<DirectorProposals summary={summary()} />);
    expect(container.textContent).toBe("");
    expect(screen.queryByRole("region")).toBeNull();
  });
});
