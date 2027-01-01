import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { FirstRepo } from "./FirstRepo";
import { renderApp } from "./test-utils";

describe("FirstRepo: the repo field's example", () => {
  it("shows an HTTPS repo address, the shape the factory can use", async () => {
    await renderApp(<FirstRepo onAdded={() => {}} />);
    expect((screen.getByLabelText("Repo URL") as HTMLInputElement).placeholder).toBe("https://github.com/you/repo");
  });
});

describe("FirstRepo: an address copied from a page inside the repo", () => {
  it("names the project from the repo and saves the repo's own address", async () => {
    const fetched = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ id: "p1" }), { status: 201, headers: { "content-type": "application/json" } }));
    try {
      await renderApp(<FirstRepo onAdded={() => {}} />);
      fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "https://github.com/acme/shop/tree/main" } });
      expect((screen.getByLabelText("Project name") as HTMLInputElement).placeholder).toBe("shop");
      fireEvent.click(screen.getByRole("button", { name: "Add" }));
      await waitFor(() => expect(fetched.mock.calls.some(([url]) => String(url).endsWith("/api/projects"))).toBe(true));
      const [, init] = fetched.mock.calls.find(([url]) => String(url).endsWith("/api/projects"))!;
      expect(JSON.parse(String(init?.body))).toMatchObject({ name: "shop", repo: "https://github.com/acme/shop" });
    } finally {
      fetched.mockRestore();
    }
  });
});
