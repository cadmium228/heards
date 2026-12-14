/** Распознавание речи: локальные модели GigaAM, язык, загрузка в память и проверка. */

import { cancelInstall, installModel, refreshModels, removeModel } from "../../lib/actions";
import { h } from "../../lib/dom";
import { formatBytes, formatDuration } from "../../lib/format";
import { call } from "../../lib/ipc";
import { settings } from "../../lib/settingsDraft";
import { store } from "../../lib/store";
import type { ModelStatus } from "../../lib/types";
import { button, busy, heading, numberField, row, selectField } from "../../ui/controls";
import { openDialog } from "../../ui/dialog";
import { toast, toastError } from "../../ui/toast";
import { createModelCard, type ModelCard } from "./modelCard";
import type { Section } from "./section";

const LANGUAGE_NAMES: Record<string, string> = {
  ru: "Русский",
  en: "English",
  kk: "Қазақша",
  ky: "Кыргызча",
  uz: "Oʻzbekcha",
  be: "Беларуская",
  fr: "Français",
  es: "Español",
  ba: "Башҡортса",
  ka: "ქართული",
  hy: "Հայերեն",
  ro: "Română",
  tk: "Türkmençe",
  az: "Azərbaycanca",
  tg: "Тоҷикӣ",
  de: "Deutsch",
  it: "Italiano",
  nl: "Nederlands",
  pl: "Polski",
  pt: "Português",
  tt: "Татарча",
};

interface Transcript {
  text: string;
  durationMs: number;
  elapsedMs: number;
}

export function buildSpeech(section: Section): Node {
  const page = h("div", { class: "settings-page" });
  page.append(
    heading("Распознавание", "Превращает речь в текст прямо на этом компьютере. Звук никуда не отправляется."),
    modelsCard(section),
    recognitionCard(section),
  );
  return page;
}

function modelsCard(section: Section): HTMLElement {
  const list = h("ul", { class: "model-list" });
  const cards = new Map<string, ModelCard>();

  for (const model of store.get().sttModels) {
    const card = createModelCard({
      title: model.name,
      description: model.description,
      bytes: model.bytes,
      languages: model.languages,
      radioName: "stt-engine",
      installed: model.installed,
      loaded: model.loaded,
      selected: section.current.stt.engine === model.id,
      install: {
        label: `Скачать · ${formatBytes(model.bytes)}`,
        onInstall: () => void installModel("stt", model.id),
        onCancel: () => cancelInstall("stt"),
      },
      onRemove: () => void removeModel("stt", model.id),
      onSelect: () =>
        section.change((draft) => {
          draft.stt.engine = model.id;
        }),
    });
    cards.set(model.id, card);
    list.append(card.element);
  }

  const sync = () => {
    const state = store.get();
    const engine = state.settings?.stt.engine ?? "";
    for (const model of state.sttModels) {
      cards.get(model.id)?.update({ installed: model.installed, loaded: model.loaded, selected: model.id === engine });
    }
  };
  section.watch((state) => state.sttModels, sync);
  section.watch((state) => state.settings?.stt.engine ?? "", sync);
  for (const [id, card] of cards) {
    section.watch(
      (state) => state.downloads[id] ?? null,
      (download) => card.updateProgress(download),
    );
  }

  return h("section", { class: "card" }, h("h3", { class: "card__title", text: "Модель распознавания" }), h("div", { class: "card__body" }, list));
}

function recognitionCard(section: Section): HTMLElement {
  const start = section.current.stt;
  const defaultThreads = store.get().sttDefaultThreads;

  const languageOptions = (model: ModelStatus | undefined): Array<{ value: string; label: string }> => [
    { value: "auto", label: "Определять автоматически" },
    ...(model?.languageCodes ?? []).map((code) => ({ value: code, label: LANGUAGE_NAMES[code] ?? code })),
  ];

  const language = selectField({
    label: "Язык речи",
    value: start.language,
    options: languageOptions(store.get().sttModels.find((model) => model.id === start.engine)),
    hint: "Автоматически — модель сама различает русский и английский. Для других языков выберите его.",
    onChange: (value) =>
      section.change((draft) => {
        draft.stt.language = value;
      }),
  });
  const syncLanguage = () => {
    const current = section.current.stt;
    const model = store.get().sttModels.find((item) => item.id === current.engine);
    const options = languageOptions(model);
    language.setOptions(options, options.some((item) => item.value === current.language) ? current.language : "auto");
  };
  section.watch((state) => state.settings?.stt.engine ?? "", syncLanguage);
  section.bind((saved) => language.set(saved.stt.language));

  const threads = numberField({
    label: "Потоки процессора",
    value: start.threads === 0 ? null : start.threads,
    min: 1,
    max: 64,
    step: 1,
    placeholder: `авто · ${defaultThreads}`,
    hint: `Пусто — ${defaultThreads} (половина ядер). Больше потоков не всегда быстрее.`,
    onChange: (value) =>
      section.change((draft) => {
        draft.stt.threads = value === null ? 0 : Math.round(value);
      }),
  });
  section.bind((saved) => threads.set(saved.stt.threads === 0 ? "" : String(saved.stt.threads)));

  const load = button("Загрузить в память", {
    iconName: "cpu",
    onClick: () => void loadModel(),
  });
  const loadModel = async () => {
    await settings.flush();
    busy(load, true, "Загружаю…");
    try {
      const report = await call<{ model: string; elapsedMs: number }>("stt_load");
      toast(`${report.model} в памяти — загрузка заняла ${formatDuration(report.elapsedMs)}.`, "success");
    } catch (error) {
      toastError(error);
    } finally {
      busy(load, false, "Загрузить в память");
      void refreshModels();
    }
  };

  const test = button("Проверить на файле…", {
    onClick: () => void testFile(),
  });
  const testFile = async () => {
    await settings.flush();
    let path: string | null = null;
    try {
      path = await call<string | null>("pick_audio_file");
    } catch (error) {
      toastError(error);
      return;
    }
    if (!path) {
      return;
    }
    busy(test, true, "Распознаю…");
    try {
      const report = await call<Transcript>("stt_transcribe_file", { path });
      openDialog({
        title: "Распознанный текст",
        lead: `Запись ${formatDuration(report.durationMs)}, распознано за ${formatDuration(report.elapsedMs)}.`,
        content: h("div", { class: "transcript", text: report.text.trim() || "Текст не распознан. Попробуйте запись погромче или другую модель." }),
        actions: [{ label: "Закрыть", variant: "primary" }],
      });
    } catch (error) {
      toastError(error);
    } finally {
      busy(test, false, "Проверить на файле…");
      void refreshModels();
    }
  };

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Распознавание" }),
    h("div", { class: "card__body stack" }, row(language, threads), h("div", { class: "button-row" }, load, test)),
  );
}
