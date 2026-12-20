import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { FirstRepo } from "./FirstRepo";
import { renderApp } from "./test-utils";

describe("FirstRepo: the repo field's example", () => {
  it("shows an HTTPS repo address, the shape the factory can use", async () => {
    await renderApp(<FirstRepo onAdded={() => {}} />);
    expect((screen.getByLabelText("Repo URL") as HTMLInputElement).placeholder).toBe("https://github.com/you/repo");
  });
});
