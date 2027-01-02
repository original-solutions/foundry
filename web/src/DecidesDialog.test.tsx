// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { councilDecides } from "./councilSave";
import { DecidesDialog } from "./DecidesDialog";
import type { CouncilDecides } from "./generated/rest";

vi.mock("./councilSave", () => ({ councilDecides: vi.fn() }));

afterEach(cleanup);

const one = { projects: [{ id: "p1", name: "site" }] };

function asks(second: CouncilDecides) {
  vi.mocked(councilDecides).mockImplementation((id) => Promise.resolve(id === "p1" ? one : second));
  render(
    <QueryClientProvider client={new QueryClient()}>
      <DecidesDialog projects={[]} of={["p1", "p2"]} back="Projects" onConfirm={() => Promise.resolve()} onClose={() => {}} />
    </QueryClientProvider>,
  );
}

const agree = () => screen.getByRole<HTMLButtonElement>("button", { name: "Let Council decide" });

describe("the council decides for two projects chosen together", () => {
  it("can be confirmed when it can be chosen for both", async () => {
    asks({ projects: [{ id: "p2", name: "foundry" }] });
    await screen.findByText("Review Gate stops running on site and foundry, except on the pull requests that stay with it.");
    expect(agree().disabled).toBe(false);
  });

  it("cannot be confirmed when it cannot be chosen for one of them", async () => {
    asks({ projects: [], left: [{ id: "p2", name: "foundry", why: "foundry has no review." }] });
    await screen.findByText("foundry has no review.");
    expect(agree().disabled).toBe(true);
  });

  it("cannot be confirmed when the council stops being ready between the two answers", async () => {
    asks({ projects: [], refused: "The council cannot answer." });
    await screen.findByText("The council cannot answer.");
    expect(agree().disabled).toBe(true);
  });
});
