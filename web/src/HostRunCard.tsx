import { useMutation } from "@tanstack/react-query";
import { createContext, useEffect } from "react";
import { handBack, takeOver, type FactoryStatus, type HostSession } from "./api";
import { couldNot, sessionEnded } from "./labels";
import { button } from "./Modal";

export const Keyboards = createContext<{ sessions?: HostSession[]; factory?: Record<string, FactoryStatus> }>({});

export function keyboardOffer(session: HostSession | undefined, building: boolean): "take" | "hand" | undefined {
  if (!session || session.task.kind !== "factory" || sessionEnded(session.state)) return undefined;
  if (session.keyboard.holder === "person") return "hand";
  return session.keyboard.holder === "factory" && building ? "take" : undefined;
}

export function KeyboardButton({ session, building }: { session: HostSession; building: boolean }) {
  const offer = keyboardOffer(session, building);
  const take = useMutation({ mutationFn: () => takeOver(session.session) });
  const hand = useMutation({ mutationFn: () => handBack(session.session) });
  const resetTake = take.reset;
  const resetHand = hand.reset;
  useEffect(() => {
    resetTake();
    resetHand();
  }, [offer, resetTake, resetHand]);
  if (!offer) return null;
  const mutation = offer === "take" ? take : hand;
  return (
    <span className="flex shrink-0 flex-col items-start gap-1">
      <button type="button" disabled={mutation.isPending} onClick={() => mutation.mutate()} className={`shrink-0 ${button}`}>
        {offer === "take" ? "Take over" : "Hand back"}
      </button>
      {mutation.isError && (
        <span role="alert" className="text-xs text-red-400">
          {couldNot(offer === "take" ? "take over" : "hand back", mutation.error)}
        </span>
      )}
    </span>
  );
}
