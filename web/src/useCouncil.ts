import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { factoryOverview } from "./api";
import { factoryKey } from "./factory";
import type { CouncilSettings } from "./generated/wire";
import type { Fleet } from "./memberParts";
import type { PageProps } from "./SettingsRow";

const NONE: CouncilSettings = {};

export function useCouncil({ state, machines }: Pick<PageProps, "state" | "machines">): { fleet: Fleet; saved: CouncilSettings; onSaved: (settings: CouncilSettings) => void } {
  const seq = state.settings.seq;
  const [answered, setAnswered] = useState<{ seq: number; settings: CouncilSettings }>();
  const { data: overview } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  return {
    fleet: { state, machines, factoryModel: overview?.settings.model || undefined, factoryEffort: overview?.settings.effort || undefined },
    saved: answered && answered.seq === seq ? answered.settings : (state.settings.council ?? NONE),
    onSaved: (settings) => setAnswered({ seq, settings }),
  };
}
