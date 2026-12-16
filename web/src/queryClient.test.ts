import { describe, expect, it } from "vitest";
import { machineQuery } from "./api";
import { makeQueryClient } from "./queryClient";

describe("makeQueryClient", () => {
  it("does not retry a failed read unless the read asks to", () => {
    expect(makeQueryClient().getDefaultOptions().queries?.retry).toBe(false);
  });

  it("keeps the machine read's three retries", () => {
    expect(machineQuery.retry).toBe(3);
  });
});
