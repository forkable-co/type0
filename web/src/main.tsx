import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./skin.css"; // @0/tokens + type0 teal skin (defines the variables)
import "@0/ui/ui.css"; // @0/ui component styles
import "./app.css"; // type0 app layout

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
