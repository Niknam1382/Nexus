import type { Settings } from "./types";

const SETTINGS_KEY = "nexus.settings";

export const DEFAULT_SETTINGS: Settings = {
  kv: "q8_0",
  speculative: false,
  pinning: "balanced",
  threads: 0,
};

/** Settings survive a reload; a corrupt entry must never break startup. */
export function loadSettings(): Settings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (!raw) return DEFAULT_SETTINGS;
    const parsed = JSON.parse(raw) as Partial<Settings>;
    return { ...DEFAULT_SETTINGS, ...parsed };
  } catch {
    return DEFAULT_SETTINGS;
  }
}

export function saveSettings(settings: Settings): void {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
}
