import { sessionTrail } from "./api";

export const STEPS_EVERY = 2000;

export const trailQuery = (session: string) => ({ queryKey: ["trail", session], queryFn: () => sessionTrail(session) });
