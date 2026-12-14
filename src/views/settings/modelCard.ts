/** Карточка локальной модели: описание, состояние, скачивание с прогрессом. */

import { formatBytes, formatPercent } from "../../lib/format";
import { h } from "../../lib/dom";
import { icon, type IconName } from "../../lib/icons";
import type { Download } from "../../lib/store";

export interface ModelCardOptions {
  title: string;
  description: string;
  bytes: number;
  languages?: string[];
  /** Переключатель «Использовать» у установленной модели. */
  radioName?: string;
  selected?: boolean;
  installed: boolean;
  loaded: boolean;
  /** Скачивание с прогрессом; без него — одна кнопка `customAction`. */
  install?: { label: string; onInstall: () => void; onCancel: () => void };
  customAction?: { label: string; iconName: IconName; onClick: () => void };
  onRemove: () => void;
  onSelect: () => void;
}

export interface ModelCard {
  element: HTMLElement;
  update(state: { installed: boolean; loaded: boolean; selected: boolean }): void;
  updateProgress(download: Download | null): void;
}

export function createModelCard(options: ModelCardOptions): ModelCard {
  const badges = h("span", { class: "model-card__badges" });
  const badgeLoaded = h("span", { class: "badge" }, icon("cpu"), "В памяти");
  const badgeSize = h("span", { class: "badge badge--muted" }, formatBytes(options.bytes));

  const installButton = h("button", {
    class: "btn btn--secondary model-card__install",
    attrs: { type: "button" },
    on: {
      click: () => (options.install ? options.install.onInstall() : options.customAction?.onClick()),
    },
  });
  const installLabel = h("span", { class: "btn-label", text: options.install?.label ?? options.customAction?.label ?? "" });
  installButton.append(icon(options.install ? "download" : (options.customAction?.iconName ?? "download")), installLabel);

  const cancelButton = h("button", {
    class: "btn btn--quiet btn--sm",
    attrs: { type: "button" },
    on: {
      click: () => options.install?.onCancel(),
    },
  }, h("span", { class: "btn-label", text: "Отменить" }));

  const removeButton = h("button", {
    class: "btn btn--danger-quiet btn--sm",
    attrs: { type: "button" },
    on: {
      click: () => options.onRemove(),
    },
  }, h("span", { class: "btn-label", text: "Удалить…" }));

  const radioId = `model-${Math.random().toString(36).slice(2, 8)}`;
  const radio = h("input", {
    class: "model-card__radio",
    attrs: { type: "radio", id: radioId, name: options.radioName ?? "", checked: options.selected ? "" : undefined },
    on: {
      change: () => {
        if (radio.checked) {
          options.onSelect();
        }
      },
    },
  });
  const useLabel = h("label", { class: "model-card__use", attrs: { for: radioId } }, radio, h("span", { text: "Использовать" }));

  const progress = h("div", { class: "progress", attrs: { role: "progressbar", "aria-label": `Загрузка ${options.title}`, "aria-valuemin": "0", "aria-valuemax": "100" } }, h("div", { class: "progress__bar" }));
  const progressText = h("span", { class: "model-card__progress-text" });

  const element = h(
    "li",
    { class: "model-card" },
    h(
      "div",
      { class: "model-card__text" },
      h(
        "div",
        { class: "model-card__head" },
        h("h4", { class: "model-card__title", text: options.title }),
        badges,
      ),
      h("p", { class: "model-card__description", text: options.description }),
      options.languages?.length ? h("p", { class: "model-card__languages", text: options.languages.join(" · ") }) : null,
    ),
    h(
      "div",
      { class: "model-card__actions" },
      h("div", { class: "model-card__row" }, useLabel, installButton, cancelButton, removeButton),
      progress,
      progressText,
    ),
  );

  const update = ({ installed, loaded, selected }: { installed: boolean; loaded: boolean; selected: boolean }) => {
    element.dataset.installed = String(installed);
    element.dataset.loaded = String(loaded);
    radio.checked = selected;
    badges.replaceChildren(...(loaded ? [badgeLoaded] : []), ...(installed ? [] : [badgeSize]));
    installButton.hidden = installed;
    useLabel.hidden = !installed || !options.radioName;
    removeButton.hidden = !installed;
    installLabel.textContent = options.install?.label ?? options.customAction?.label ?? "";
  };

  const updateProgress = (download: Download | null) => {
    const running = download !== null && !download.finished;
    element.dataset.downloading = String(running);
    cancelButton.hidden = !running;
    progress.hidden = !running;
    progressText.hidden = !running;
    if (!running || !download) {
      return;
    }
    const percent = download.total ? Math.min(100, (download.received / download.total) * 100) : 0;
    const bar = progress.firstElementChild as HTMLElement | null;
    if (bar) {
      // Шкала в base.css рисуется через scaleX(--value).
      bar.style.setProperty("--value", (percent / 100).toFixed(4));
    }
    progress.classList.toggle("progress--indeterminate", !download.total);
    progress.setAttribute("aria-valuenow", download.total ? String(Math.round(percent)) : "");
    progressText.textContent = download.total
      ? `${formatBytes(download.received)} из ${formatBytes(download.total)} · ${formatPercent(download.received, download.total)}`
      : `Получено ${formatBytes(download.received)}`;
  };

  update({ installed: options.installed, loaded: options.loaded, selected: options.selected ?? false });
  updateProgress(null);
  return { element, update, updateProgress };
}
