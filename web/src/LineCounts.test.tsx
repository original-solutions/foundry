import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { LineCounts } from "./LineCounts";

it("shows no removed lines in grey", () => {
  render(<LineCounts added={2} removed={0} />);
  expect(screen.getByText("−0").className).toBe("text-neutral-600");
});

it("shows removed lines in red", () => {
  render(<LineCounts added={2} removed={3} />);
  expect(screen.getByText("−3").className).toBe("text-red-400");
});
