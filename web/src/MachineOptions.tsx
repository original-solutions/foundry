import type { MachineChoice } from "./api";
import { offlineNamed } from "./fleet";

export function MachineOptions({ machines }: { machines: Pick<MachineChoice, "id" | "name" | "online">[] }) {
  return machines.map((m) => (
    <option key={m.id} value={m.id} disabled={!m.online}>
      {offlineNamed(m.name, !m.online)}
    </option>
  ));
}
