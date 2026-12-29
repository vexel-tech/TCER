import React from "react";
import { createRoot } from "react-dom/client";
import "@tcer/ui/styles.css";
import { ErrorBoundary } from "@tcer/ui";
import { App } from "./App";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </React.StrictMode>,
  );
}
