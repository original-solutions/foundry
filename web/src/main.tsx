import { QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { router } from "./App";
import "./index.css";
import "./flow/flow.css";
import { preloadPages } from "./pages";
import { makeQueryClient } from "./queryClient";
import { applyTheme, storedTheme } from "./theme";

const PRELOAD_AFTER = 2_000;

applyTheme(storedTheme());

const queryClient = makeQueryClient();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  </StrictMode>,
);

setTimeout(() => void preloadPages(), PRELOAD_AFTER);
