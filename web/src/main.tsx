import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { consumeSsoHash } from "./api";
import { LocaleProvider } from "./i18n";
import "./skin.css"; // @forkable-co/tokens + type0 teal skin (defines the variables)
import "@forkable-co/ui/ui.css"; // @forkable-co/ui component styles
import "./app.css"; // type0 app layout

// Suite SSO: if the gateway launched us via /enter (…#t=<session>), store that token
// as our bearer before the app boots, so we come up already signed in.
consumeSsoHash();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <LocaleProvider>
      <App />
    </LocaleProvider>
  </StrictMode>,
);
