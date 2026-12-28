import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { LocaleProvider } from "./i18n";
import "./skin.css"; // @forkable-co/tokens + type0 teal skin (defines the variables)
import "@forkable-co/ui/ui.css"; // @forkable-co/ui component styles
import "./app.css"; // type0 app layout

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <LocaleProvider>
      <App />
    </LocaleProvider>
  </StrictMode>,
);
