import { derived, get, writable } from "svelte/store";
import yaml from "js-yaml";

const _locale = writable("en");
const _messages = writable<Record<string, any>>({});

function translate(locale: string, key: string, vars: Record<string, string> = {}) {
  // Let's throw some errors if we're trying to use keys/locales that don't exist.
  // We could improve this by using Typescript and/or fallback values.
  if (!key) throw new Error("no key provided to $t()");
  if (!locale) throw new Error(`no translation for key "${key}"`);

  // Grab the translation from the translations object.
  // Support nested keys like "profile.log_out"
  const keys = key.split(".");
  let text = get(_messages)[locale];
  for (const k of keys) {
    text = text?.[k];
  }

  if (!text) {
    console.error(`no translation found for ${locale}.${key}`);
    // Try fallback to English
    let fallback = get(_messages)["en"];
    for (const k of keys) {
      fallback = fallback?.[k];
    }
    text = fallback || key;
  }

  if (typeof text !== "string") {
    console.error(`translation for ${locale}.${key} is not a string`);
    text = key;
  }

  // Replace any passed in variables in the translation string.
  Object.entries(vars).map(([k, v]) => {
    text = text.replaceAll(`{{${k}}}`, v);
  });

  return text;
}

/// Reactive translator.
///
/// It MUST depend on the messages store, not only on the locale: the default
/// locale is fetched asynchronously at module load, so the first paint happens
/// with an empty dictionary. A derived that only watched `_locale` never
/// re-ran when that fetch completed, and every string rendered before it kept
/// returning its raw key forever — the Agentic Apps Enhancer showed
/// `installation_title`, `browse`, `verify_install`… while sections that
/// re-rendered later (after an async probe) were translated. Depending on
/// `_messages` makes the whole tree switch to the loaded dictionary.
export const t = derived(
  [_locale, _messages],
  ([locale]) => (key: string, vars?: Record<string, string>) => translate(locale, key, vars),
);

async function loadLocale(locale: string) {
  // If the locale is already loaded, don't load it again
  if (get(_messages)[locale]) {
    return;
  }

  let parsed: unknown;
  try {
    const res = await fetch(`./translations/${locale}.yml`);
    if (!res.ok) {
      // Non-2xx (e.g. 404 for an unsupported locale or a stale dist): fail
      // cleanly and let `translate()` fall back to English per key. A later
      // `locale.set()` retries the load instead of being stuck on the 404 body.
      console.error(`no translations available for '${locale}' (HTTP ${res.status})`);
      return;
    }
    parsed = yaml.load(await res.text());
  } catch (error) {
    // Never reject: `loadLocale` is awaited from `$effect` blocks without
    // error handling, and a failure must not leave the app unhandled-rejected.
    console.error(`failed to load translations for '${locale}':`, error);
    return;
  }

  // A non-mapping payload (e.g. a 404 body parsed as a scalar string) must not
  // be stored as the locale's messages — that would break every `$t()` lookup
  // and the `if (get(_messages)[locale])` guard would skip all reloads.
  if (typeof parsed !== "object" || parsed === null) {
    console.error(`translations for '${locale}' are not a mapping`);
    return;
  }
  _messages.update((m) => ({ ...m, [locale]: parsed }));
}

// Load the default locale in the background
loadLocale("en");

export const localeStore = _locale;

export const locale = {
  get value() {
    return get(_locale);
  },

  async set(newLocale: string) {
    await loadLocale(newLocale);
    _locale.set(newLocale);
  },
};

export function setMessages(newMessages: Record<string, any>) {
  _messages.set(newMessages);
}
