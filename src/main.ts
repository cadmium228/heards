/** Точка входа: состояние, подписка на события, каркас окна, горячие клавиши. */

import "@fontsource-variable/geist-mono";
import "@fontsource-variable/onest";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/app.css";
import "./styles/chat.css";
import "./styles/settings.css";
import "./styles/voice.css";

import { closeSettings, createChat, openChat, openSettings, pressVoice } from "./lib/actions";
import { startAsciiBackdrop } from "./lib/asciiBackdrop";
import { h } from "./lib/dom";
import { handleEvent } from "./lib/events";
import { installGlass } from "./lib/glass";
import { call, errorText, subscribe } from "./lib/ipc";
import { settings } from "./lib/settingsDraft";
import { store } from "./lib/store";
import { applyTheme, watchSystemTheme } from "./lib/theme";
import type { Snapshot } from "./lib/types";
import { toastError } from "./ui/toast";
import { createChatView } from "./views/chat";
import { createComposer } from "./views/composer";
import { createSettingsView } from "./views/settings";
import { createSidebar } from "./views/sidebar";

function root(): HTMLElement {
  const element = document.getElementById("app");
  if (!element) {
    throw new Error("В окне нет контейнера приложения.");
  }
  return element;
}

/** Экран, когда приложение не смогло даже прочитать состояние. */
function failure(error: unknown): HTMLElement {
  return h(
    "div",
    { class: "fatal", attrs: { role: "alert" } },
    h("h1", { text: "Не удалось запустить приложение" }),
    h("p", { class: "fatal__text", text: errorText(error) }),
    h("p", { class: "fatal__hint", text: "Закройте окно и запустите приложение снова. Если не поможет — откройте папку приложения и загляните в журнал." }),
  );
}

function watchModality(): void {
  // Кольца фокуса — только для тех, кто ходит по интерфейсу клавишей Tab.
  // Любая другая клавиша после щелчка мышью не должна включать обводку поля.
  window.addEventListener(
    "pointerdown",
    () => {
      document.documentElement.dataset.input = "pointer";
    },
    true,
  );
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Tab") {
        document.documentElement.dataset.input = "keyboard";
      }
    },
    true,
  );
}

function watchLinks(): void {
  // Ссылки из ответов модели открываются в браузере, а не в окне приложения.
  window.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) {
      return;
    }
    const anchor = event.target.closest("a[href]");
    const href = anchor?.getAttribute("href") ?? "";
    if (!anchor || !/^https?:\/\//i.test(href)) {
      return;
    }
    event.preventDefault();
    call("open_external", { url: href }).catch(toastError);
  });
}

function watchShortcuts(): void {
  window.addEventListener("keydown", (event) => {
    if (!(event instanceof KeyboardEvent) || event.isComposing) {
      return;
    }
    const command = event.ctrlKey || event.metaKey;
    const view = store.get().view;
    if (command && event.key === ",") {
      event.preventDefault();
      if (view.name === "settings") {
        void closeSettings();
      } else {
        openSettings();
      }
    } else if (command && !event.shiftKey && event.key.toLowerCase() === "n") {
      event.preventDefault();
      if (view.name === "settings") {
        void closeSettings().then(() => createChat());
      } else {
        void createChat();
      }
    } else if (command && !event.altKey && event.code === "Space") {
      event.preventDefault();
      pressVoice();
    } else if (event.key === "Escape" && view.name === "settings" && !document.querySelector("dialog[open]")) {
      event.preventDefault();
      void closeSettings();
    }
  });
}

function watchErrors(): void {
  window.addEventListener("unhandledrejection", (event) => {
    toastError(event.reason);
  });
  window.addEventListener("error", (event) => {
    toastError(event.error ?? event.message);
  });
}

async function boot(): Promise<void> {
  const app = root();
  // Подписка раньше первого запроса: событие не проскочит между чтением состояния и стартом.
  subscribe((event, data) => {
    try {
      handleEvent({ event, data });
    } catch (error) {
      console.error("событие не обработано", event, error);
    }
  });
  const snapshot = await call<Snapshot>("get_state");
  settings.reset(snapshot.settings);
  store.patch({
    ready: true,
    settings: snapshot.settings,
    secrets: snapshot.secrets,
    chats: snapshot.chats,
    sttModels: snapshot.sttModels,
    wakeModels: snapshot.wakeModels,
    devices: snapshot.devices,
    outputAvailable: snapshot.outputAvailable,
    sttDefaultThreads: snapshot.sttDefaultThreads,
    replyVoice: snapshot.settings.tts.enabled,
  });
  applyTheme(snapshot.settings.theme);
  store.watch(
    (state) => state.settings?.theme ?? "system",
    (theme) => applyTheme(theme),
  );
  watchSystemTheme();
  watchModality();
  watchLinks();
  watchShortcuts();
  watchErrors();

  const composer = createComposer();
  app.replaceChildren(
    createSidebar(),
    h("main", { class: "main" }, createChatView(composer), createSettingsView()),
  );
  startAsciiBackdrop();
  installGlass();

  const active = snapshot.settings.activeChatId;
  const known = active !== null && snapshot.chats.some((chat) => chat.id === active);
  await openChat(known ? active : null);
  composer.focus();
}

void boot().catch((error: unknown) => {
  root().replaceChildren(failure(error));
});
