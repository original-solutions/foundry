import { describe, expect, it } from "vitest";
import { repoAddress } from "./repoAddress";

describe("repoAddress: the address a project is saved with", () => {
  it.each([
    "https://github.com/acme/shop",
    " https://github.com/acme/shop ",
    "https://github.com/acme/shop/",
    "http://github.com/acme/shop",
    "https://www.github.com/acme/shop",
    "https://GitHub.com/acme/shop",
    "github.com/acme/shop",
    "acme/shop",
    "https://github.com/acme/shop/tree/main/src",
    "https://github.com/acme/shop/pull/12#discussion_r1",
    "https://github.com/acme/shop?tab=readme-ov-file",
    "https://github.com/acme/shop#readme",
  ])("%j is the GitHub repo acme/shop", (typed) => {
    expect(repoAddress(typed)).toBe("https://github.com/acme/shop");
  });

  it("keeps the .git of a clone address and the dots of a repo's name", () => {
    expect(repoAddress("https://github.com/acme/shop.git")).toBe("https://github.com/acme/shop.git");
    expect(repoAddress("acme/acme.github.io")).toBe("https://github.com/acme/acme.github.io");
  });

  it.each([
    "git@github.com:acme/shop.git",
    "ssh://git@github.com/acme/shop.git",
    "https://gitlab.com/acme/group/shop",
    "https://token@github.com/acme/shop",
    "https://github.com/acme",
    "/srv/shop.git",
    "./acme/shop",
    "~/shop",
    "shop",
    "",
  ])("leaves %j as typed", (typed) => {
    expect(repoAddress(typed)).toBe(typed);
  });
});
