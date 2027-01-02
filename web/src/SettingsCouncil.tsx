import type { FC } from "react";
import { CouncilMembers } from "./CouncilMembers";
import { actingCoordinator, settingAccess } from "./settingAccess";
import type { PageProps } from "./SettingsRow";
import { useCouncil } from "./useCouncil";

export const SettingsCouncil: FC<PageProps> = ({ state, machines, here }) => {
  const council = useCouncil({ state, machines });
  return <CouncilMembers {...council} access={settingAccess("council_members", actingCoordinator(machines, here), state.protocols, state.protocol)} />;
};
