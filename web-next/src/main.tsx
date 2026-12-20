import { createRoot } from "react-dom/client";
import { StrictMode } from "react";
import { App } from "./App";
import "./styles.css";
import "./assets/assets.css";

const container = document.getElementById("root");
if (!container) throw new Error("#root missing");

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>
);
