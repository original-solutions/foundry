import { expect, it } from "vitest";
import { projectTone } from "./projectTone";

const projects = ["a", "b", "c", "d", "e", "f"].map((id) => ({ id }));

it("gives each project a tone by its place in the list, round again after the fifth", () => {
  expect(projects.map((p) => projectTone(p.id, projects))).toEqual([1, 2, 3, 4, 5, 1].map((n) => `var(--set-project-${n})`));
});

it("dims a project that is not listed", () => {
  expect(projectTone("gone", projects)).toBe("var(--set-dim)");
});
