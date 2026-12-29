import type { Session } from "./generated/wire";

const CLAUDE_ID = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/;

export function modelName({ model, ran_model, provider }: Pick<Session, "model" | "ran_model" | "provider">): string {
  if (!ran_model) return model || (provider ?? "claude");
  const id = CLAUDE_ID.exec(ran_model);
  if (!id) return ran_model;
  const [, family, major, minor] = id;
  return `${family} ${major}${minor === undefined ? "" : `.${minor}`}`;
}
