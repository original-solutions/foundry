import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FirstRepo } from "./FirstRepo";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("FirstRepo: the repo field's example", () => {
  it("shows an HTTPS repo address, the shape the factory can use", async () => {
    await renderApp(<FirstRepo onAdded={() => {}} />);
    expect((screen.getByLabelText("Repo URL") as HTMLInputElement).placeholder).toBe("https://github.com/you/repo");
  });
});

describe("FirstRepo: an address copied from a page inside the repo", () => {
  it("names the project from the repo and saves the repo's own address", async () => {
    const calls = mockFetch(json(201, { id: "p1" }));
    await renderApp(<FirstRepo onAdded={() => {}} />);
    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "https://github.com/acme/shop/tree/main" } });
    expect((screen.getByLabelText("Project name") as HTMLInputElement).placeholder).toBe("shop");
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({ name: "shop", repo: "https://github.com/acme/shop", check: true });
  });
});

describe("FirstRepo: a repo the daemon cannot read", () => {
  const unread = () => json(422, { error: "Foundry could not read that repo from this machine.", field: "repo" });
  const type = (value: string) => fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value } });

  it("says so and adds it only on Add anyway, under the same id", async () => {
    const calls = mockFetch(unread(), json(201, { id: "p1" }));
    await renderApp(<FirstRepo onAdded={() => {}} />);
    type("acme/private");
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Foundry could not read that repo from this machine.");
    fireEvent.click(screen.getByRole("button", { name: "Add anyway" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    const [first, second] = calls.map((c) => c.body as { id: string; check?: boolean });
    expect(first.check).toBe(true);
    expect(second).not.toHaveProperty("check");
    expect(second.id).toBe(first.id);
  });

  it("checks again once the address changes", async () => {
    const calls = mockFetch(unread(), json(201, { id: "p1" }));
    await renderApp(<FirstRepo onAdded={() => {}} />);
    type("acme/shopp");
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await screen.findByRole("alert");
    type("acme/shop");
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toMatchObject({ repo: "https://github.com/acme/shop", check: true });
  });
});
