import { useEffect, useState, type ComponentType } from "react";
import { within } from "./api";
import { reloadIfStale } from "./fresh";

const ANSWER_WITHIN = 5_000;

export type LazyPart<P extends object> = ComponentType<P> & { preload: () => Promise<void> };

export function lazyPart<P extends object>(load: () => Promise<ComponentType<P>>): LazyPart<P> {
  let ready: ComponentType<P> | undefined;
  let loading: Promise<ComponentType<P>> | undefined;

  const loadOnce = () => {
    loading ??= load().then(
      (part) => (ready = part),
      (error: unknown) => {
        loading = undefined;
        throw error;
      },
    );
    return loading;
  };

  function Lazy(props: P) {
    const [Part, setPart] = useState(() => ready);
    const [failure, setFailure] = useState<{ error: unknown }>();

    useEffect(() => {
      if (Part) return;
      let left = false;
      loadOnce().then(
        (part) => {
          if (!left) setPart(() => part);
        },
        async (error: unknown) => {
          if (left) return;
          const reloading = await within(ANSWER_WITHIN, undefined, (signal) => reloadIfStale(undefined, signal));
          if (left || reloading) return;
          if (ready) setPart(() => ready);
          else setFailure({ error });
        },
      );
      return () => {
        left = true;
      };
    }, [Part]);

    if (failure) throw failure.error;
    return Part ? <Part {...props} /> : null;
  }

  return Object.assign(Lazy, {
    preload: async () => {
      await loadOnce();
    },
  });
}
