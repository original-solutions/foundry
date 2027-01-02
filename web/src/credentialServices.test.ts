import { expect, test } from "vitest";
import { SERVICE_ACCOUNT_PATTERN, SERVICE_HOST_PATTERN } from "./generated/limits";
import names from "./service_name_cases.json";

test.each([
  ["an account", SERVICE_ACCOUNT_PATTERN, names.account],
  ["a hostname", SERVICE_HOST_PATTERN, names.host],
])("the pattern for %s answers as the daemon's rule does", (_, source, { taken, refused }) => {
  const pattern = new RegExp(source);
  expect(taken.filter((name) => !pattern.test(name))).toEqual([]);
  expect(refused.filter((name) => pattern.test(name))).toEqual([]);
});
