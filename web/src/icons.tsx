// Line icons for the type0 desk. Presentational, inherit currentColor.
//
// Shared operations are drawn from the 0-suite kit's action registry so they
// match every other app (currently: search). type0's desk-specific glyphs
// (queue, overview, KB, channels, problems, audit, the theme toggle, send)
// have no cross-app equivalent and stay local, in the same line weight.
import { actionIcons } from "@forkable-co/ui/icons";

const base = {
  width: 18,
  height: 18,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.7,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
};

export const IconQueue = () => (
  <svg {...base}>
    <path d="M4 7h16M4 12h16M4 17h10" />
  </svg>
);
export const IconOverview = () => (
  <svg {...base}>
    <path d="M4 13h6V4H4zM14 20h6V4h-6zM4 20h6v-3H4z" />
  </svg>
);
export const IconKB = () => (
  <svg {...base}>
    <path d="M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3zM19 17H8" />
  </svg>
);
export const IconChannels = () => (
  <svg {...base}>
    <path d="M4 5h16v11H9l-4 3z" />
  </svg>
);
export const IconProblems = () => (
  <svg {...base}>
    <path d="M12 3l9 16H3zM12 10v4M12 17.5v.01" />
  </svg>
);
export const IconAudit = () => (
  <svg {...base}>
    <path d="M9 4h6l5 5v11H4V4zM14 4v5h5M8 14h8M8 17h5" />
  </svg>
);
// Shared operation — glyph owned by the kit registry (matches the whole suite).
const SearchGlyph = actionIcons.search;
export const IconSearch = () => (
  <SearchGlyph size={15} strokeWidth={1.7} aria-hidden="true" />
);
export const IconSun = () => (
  <svg {...base}>
    <circle cx="12" cy="12" r="4.2" />
    <path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M19.1 4.9l-1.4 1.4M6.3 17.7l-1.4 1.4" />
  </svg>
);
export const IconMoon = () => (
  <svg {...base}>
    <path d="M20 14.5A8 8 0 0 1 9.5 4a7 7 0 1 0 10.5 10.5z" />
  </svg>
);
export const IconSend = () => (
  <svg {...base} width={16} height={16}>
    <path d="M4 12l16-8-6 16-3-6z" />
  </svg>
);
