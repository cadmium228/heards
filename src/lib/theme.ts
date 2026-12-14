/** Тема оформления: системная, светлая или тёмная; выбор переживает перезапуск. */

import type { Theme } from "./types";

const KEY = "golos.theme";
const LIGHT = "#ffffff";
const DARK = "#000000";

function dark(): boolean {
  const chosen = document.documentElement.getAttribute("data-theme");
  if (chosen) {
    return chosen === "dark";
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

/** Красит строку заголовка окна в цвет фона, чтобы не было светлой полосы в тёмной теме. */
function syncTitleBar(): void {
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", dark() ? DARK : LIGHT);
}

export function applyTheme(theme: Theme): void {
  if (theme === "system") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", theme);
  }
  try {
    if (theme === "system") {
      window.localStorage.removeItem(KEY);
    } else {
      window.localStorage.setItem(KEY, theme);
    }
  } catch {
    // Хранилище недоступно: тема действует до закрытия окна.
  }
  syncTitleBar();
}

export function watchSystemTheme(): void {
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", syncTitleBar);
}
