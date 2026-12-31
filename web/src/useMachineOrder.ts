import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { moved } from "./accounts";
import { rankedMachines, type MachineView } from "./fleet";
import { movePriority } from "./machineApi";

export interface Reorder {
  dragging: boolean;
  over: string | undefined;
  pending: boolean;
  start: (machine: string) => void;
  hover: (machine: string) => void;
  end: () => void;
  drop: (machine: string) => boolean;
  step: (machine: string, by: -1 | 1) => void;
}

export function useMachineOrder(machines: MachineView[]) {
  const ranked = rankedMachines(machines);
  const order = ranked.map((m) => m.id);
  const shown = order.join(",");
  const [posted, setPosted] = useState<{ from: string }>();
  const [dragging, setDragging] = useState<string>();
  const [over, setOver] = useState<string>();
  if (posted !== undefined && posted.from !== shown) setPosted(undefined);
  const move = useMutation({
    mutationFn: async (next: string[]) => {
      await movePriority(next);
      setPosted({ from: shown });
    },
  });
  const pending = move.isPending || posted?.from === shown;
  const end = () => {
    setDragging(undefined);
    setOver(undefined);
  };
  const place = (from: string, to: string) => {
    if (pending) return;
    const next = moved(order, from, to);
    if (next) move.mutate(next);
  };
  const reorder: Reorder = {
    dragging: dragging !== undefined,
    over: dragging !== undefined && over !== dragging ? over : undefined,
    pending,
    start: setDragging,
    hover: setOver,
    end,
    drop: (to) => {
      if (dragging === undefined) return false;
      end();
      place(dragging, to);
      return true;
    },
    step: (machine, by) => {
      const to = order[order.indexOf(machine) + by];
      if (to !== undefined) place(machine, to);
    },
  };
  return { listed: [...ranked, ...machines.filter((m) => m.rank === undefined)], count: ranked.length, reorder, error: move.error };
}
