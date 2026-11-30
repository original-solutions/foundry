import { post, refused } from "./api";

/** The daemon may have taken the change, but the answer did not come: a `504`, or no answer at all. */
export class Unconfirmed extends Error {
  constructor() {
    super("Save could not be confirmed.");
  }
}

/** Sends one call and never retries it. A refusal is an `ApiError` with the daemon's text; no answer or a `504` is `Unconfirmed`. */
async function send(path: string, body: unknown): Promise<Record<string, unknown>> {
  let answer;
  try {
    answer = await post(path, body);
  } catch {
    // Dropped on purpose: the error must not carry anything of the request.
    throw new Unconfirmed();
  }
  if (answer.status === 504) throw new Unconfirmed();
  if (answer.status < 200 || answer.status >= 300) throw refused(answer.status, answer.json);
  return answer.json;
}

/**
 * Stores `value` under `name` (`gateway`, `gateway-management`, a host's token such as `vims`, or `github:<login>`) in machine
 * `machine`'s secret store. `healthCheckNext` is true when the machine says its next health check
 * uses the new key. The value is kept nowhere.
 */
export async function storeSecret(machine: string, name: string, value: string): Promise<{ healthCheckNext: boolean }> {
  const json = await send(`/api/machines/${encodeURIComponent(machine)}/secrets`, { name, value });
  return { healthCheckNext: json.health_check === "next" };
}

/** Makes `login` the default GitHub login of machine `machine`. */
export async function setDefaultLogin(machine: string, login: string): Promise<void> {
  await send(`/api/machines/${encodeURIComponent(machine)}/github/default`, { login });
}
