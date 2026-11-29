import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Ticks } from "./Ticks";

describe("Ticks", () => {
  it("draws a daemon message's `quoted` command as code, without the backticks", () => {
    const { container } = render(<Ticks text="Run `foundryd secret set gateway-management` on it" />);
    expect(container.textContent).toBe("Run foundryd secret set gateway-management on it");
    expect(container.querySelector("code")?.textContent).toBe("foundryd secret set gateway-management");
  });

  it("leaves text with no pair of backticks as it is", () => {
    const { container } = render(<Ticks text="a lone ` stays" />);
    expect(container.textContent).toBe("a lone ` stays");
    expect(container.querySelector("code")).toBeNull();
  });
});
