import { post, refused } from "./api";

export class Unconfirmed extends Error {
  constructor() {
    super("Save could not be confirmed.");
  }
}

async function send(path: string, body: unknown): Promise<Record<string, unknown>> {
  let answer;
  try {
    answer = await post(path, body);
  } catch {
    throw new Unconfirmed();
  }
  if (answer.status === 504) throw new Unconfirmed();
  if (answer.status < 200 || answer.status >= 300) throw refused(answer.status, answer.json);
  return answer.json;
}

export async function storeSecret(machine: string, name: string, value: string): Promise<{ healthCheckNext: boolean }> {
  const json = await send(`/api/machines/${encodeURIComponent(machine)}/secrets`, { name, value });
  return { healthCheckNext: json.health_check === "next" };
}

export async function setDefaultLogin(machine: string, login: string): Promise<void> {
  await send(`/api/machines/${encodeURIComponent(machine)}/github/default`, { login });
}

export async function clearSecret(machine: string, name: string): Promise<void> {
  await send(`/api/machines/${encodeURIComponent(machine)}/secrets/clear`, { name });
}
