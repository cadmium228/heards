/** Черновик настроек: правки сразу видны в интерфейсе, сохраняются с задержкой
 * и не теряются, пока идёт сохранение более ранней правки. */

import { call } from "./ipc";
import { store } from "./store";
import { toast } from "../ui/toast";
import type { Settings } from "./types";

interface Saved {
  settings: Settings;
  warning: string | null;
}

const DEBOUNCE_MS = 450;

/** Получает приведённые сохранённые значения, чтобы поле показало то, что осталось на диске. */
export interface SettingsBinding {
  sync: (settings: Settings) => void;
}

class SettingsDraft {
  private value: Settings | null = null;
  private timer = 0;
  private revision = 0;
  private queue: Promise<void> = Promise.resolve();
  private bindings = new Set<SettingsBinding>();

  /** Берёт настройки за основу — при старте и после перечитывания состояния. */
  reset(settings: Settings): void {
    window.clearTimeout(this.timer);
    this.value = structuredClone(settings);
  }

  get(): Settings {
    if (!this.value) {
      throw new Error("Настройки ещё не загружены");
    }
    return this.value;
  }

  /** Активный чат интерфейс меняет сам, без сохранения всего черновика. */
  setActiveChat(chatId: string | null): void {
    if (this.value) {
      this.value.activeChatId = chatId;
    }
  }

  /** Меняет черновик. Интерфейс узнаёт сразу, диск — через `DEBOUNCE_MS`. */
  change(mutate: (draft: Settings) => void): void {
    const next = structuredClone(this.get());
    mutate(next);
    this.value = next;
    this.revision += 1;
    store.patch({ settings: structuredClone(next) });
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => {
      void this.flush();
    }, DEBOUNCE_MS);
  }

  /** Сохраняет черновик немедленно. Ошибка — уведомлением, черновик остаётся. */
  flush(): Promise<void> {
    window.clearTimeout(this.timer);
    if (!this.value) {
      return Promise.resolve();
    }
    const run = async () => {
      const revision = this.revision;
      const payload: Settings = { ...structuredClone(this.get()), activeChatId: store.get().chat?.id ?? null };
      try {
        const saved = await call<Saved>("save_settings", { settings: payload });
        if (saved.warning) {
          toast(saved.warning, "info", 7000);
        }
        // Пока шли на диск более ранние правки, пользователь уже поменял что-то ещё:
        // тогда диск догонит следующее сохранение, а поля не дёргаем.
        if (revision === this.revision) {
          this.value = saved.settings;
          store.patch((state) => ({ settings: saved.settings, settingsSync: state.settingsSync + 1 }));
          for (const binding of this.bindings) {
            binding.sync(saved.settings);
          }
        }
      } catch (error) {
        toast(`Не удалось сохранить настройки. ${error instanceof Error ? error.message : String(error)}`, "error", 8000);
      }
    };
    // Сохранения идут строго по очереди: более раннее не может догнать более позднее.
    this.queue = this.queue.then(run, run);
    return this.queue;
  }

  /** Поле узнаёт приведённые значения после сохранения. Возвращает отказ от подписки. */
  bind(binding: SettingsBinding): () => void {
    this.bindings.add(binding);
    return () => {
      this.bindings.delete(binding);
    };
  }
}

export const settings = new SettingsDraft();
