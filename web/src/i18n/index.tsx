// React wiring for the i18n runtime: a provider that picks the initial locale
// (saved → browser → English), lazy-loads its catalog chunk, and remounts the
// tree on change so every `t()` call re-evaluates. Components import `t`/`tc`/
// `tn` directly from here; `useLocale()` drives the language picker.

import {
  createContext,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from "react";
import { Select } from "@forkable-co/ui";
import { LOCALES, activeLocale, loadLocale, t, type LocaleInfo } from "./runtime";

export { t, tc, tn, LOCALES, activeLocale } from "./runtime";
export type { LocaleInfo } from "./runtime";

const STORAGE_KEY = "type0.locale";

type Ctx = {
  locale: string;
  setLocale: (l: string) => void;
  locales: LocaleInfo[];
};
const LocaleCtx = createContext<Ctx>({
  locale: "en",
  setLocale: () => {},
  locales: [],
});

export function useLocale(): Ctx {
  return useContext(LocaleCtx);
}

function pickInitial(): string {
  const saved = localStorage.getItem(STORAGE_KEY);
  if (saved && (saved === "en" || LOCALES.some((l) => l.locale === saved)))
    return saved;
  const nav = navigator.language?.toLowerCase() ?? "en";
  const exact = LOCALES.find((l) => l.locale === nav);
  if (exact) return exact.locale;
  const base = LOCALES.find((l) => nav.startsWith(l.locale + "-") || nav === l.locale);
  return base?.locale ?? "en";
}

/** Language picker. Renders nothing when no non-English catalog is available. */
export function LocalePicker({ className }: { className?: string }) {
  const { locale, setLocale, locales } = useLocale();
  if (locales.length === 0) return null;
  return (
    <Select
      variant="ghost"
      className={className}
      value={locale}
      onChange={setLocale}
      ariaLabel={t("Language")}
      options={[
        { value: "en", label: "English" },
        ...locales.map((l) => ({ value: l.locale, label: l.name })),
      ]}
    />
  );
}

export function LocaleProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState(activeLocale());
  const [ready, setReady] = useState(false);

  function apply(next: string, persist: boolean) {
    void loadLocale(next).then(() => {
      if (persist) localStorage.setItem(STORAGE_KEY, next);
      setLocaleState(activeLocale());
      setReady(true);
    });
  }

  useEffect(() => {
    apply(pickInitial(), false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!ready) return null; // brief: avoids a flash of English before the chunk loads

  return (
    <LocaleCtx.Provider
      value={{ locale, setLocale: (l) => apply(l, true), locales: LOCALES }}
    >
      {/* key remounts the tree on language change so all t() calls re-run */}
      <div key={locale} style={{ display: "contents" }}>
        {children}
      </div>
    </LocaleCtx.Provider>
  );
}
