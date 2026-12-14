/** Раздел настроек: доступ к черновику и подписки, которые снимаются при уходе из раздела. */

import { settings } from "../../lib/settingsDraft";
import { store, type AppState } from "../../lib/store";
import type { Settings } from "../../lib/types";

type Selector<T> = (state: AppState) => T;

export class Section {
  private readonly disposers: Array<() => void> = [];

  /** Текущий черновик настроек. */
  get current(): Settings {
    return settings.get();
  }

  change(mutate: (draft: Settings) => void): void {
    settings.change(mutate);
  }

  /** Приводит поле к значениям, которые реально сохранились (их могли ограничить). */
  bind(sync: (saved: Settings) => void): void {
    this.disposers.push(settings.bind({ sync }));
  }

  /** Подписка на состояние приложения; живёт, пока открыт раздел. */
  watch<T>(select: Selector<T>, listener: (value: T) => void): void {
    this.disposers.push(store.watch(select, listener));
  }

  /** Регистрирует очистку: таймеры, наблюдатели, отмены запросов. */
  defer(dispose: () => void): void {
    this.disposers.push(dispose);
  }

  dispose(): void {
    for (const dispose of this.disposers.reverse()) {
      dispose();
    }
    this.disposers.length = 0;
  }
}
