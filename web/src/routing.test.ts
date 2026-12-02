import { expect, it } from "vitest";
import { router } from "./App";
import { paths } from "./routing";

it("lists every full path the app's router routes, and no other", () => {
  const routed = Object.values(router.routesByPath).map((route) => route.fullPath);
  expect(new Set(routed)).toEqual(new Set(paths));
  expect(routed).toHaveLength(paths.length);
});
