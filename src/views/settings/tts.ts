/** Озвучивание: Fish Audio — ключ, модель, голос и манера речи. */

import { h } from "../../lib/dom";
import { plural } from "../../lib/format";
import { icon } from "../../lib/icons";
import { call } from "../../lib/ipc";
import { settings } from "../../lib/settingsDraft";
import { store } from "../../lib/store";
import type { ModelCatalog, SecretStatus } from "../../lib/types";
import { busy, button, comboField, heading, numberField, row, secretField, selectField, textField, toggleRow } from "../../ui/controls";
import { toast, toastError } from "../../ui/toast";
import { openVoiceLibrary, openCloneDialog } from "./voices";
import type { Section } from "./section";

const NO_KEY: SecretStatus = { present: false, persisted: false };

const FORMATS = [
  { value: "wav", label: "WAV — без потерь" },
  { value: "mp3", label: "MP3 — компактный" },
  { value: "opus", label: "Opus — компактный" },
];

const LATENCY = [
  { value: "balanced", label: "Сбалансированная — быстрее" },
  { value: "normal", label: "Обычная — ровнее" },
];

export function buildTts(section: Section): Node {
  const page = h("div", { class: "settings-page" });
  page.append(
    heading("Озвучивание", "Озвучивает ответы голосом из Fish Audio. Текст ответа уходит на сервер Fish Audio — остальное приложение работает локально."),
    speechCard(section),
    voiceCard(section),
    mannerCard(section),
  );
  return page;
}

/* ---- Включение и ключ ---- */

function speechCard(section: Section): HTMLElement {
  const start = section.current.tts;

  const enabled = toggleRow({
    title: "Озвучивать ответы голосом",
    note: "Общий выключатель синтеза. Кнопка динамика в шапке чата показывает, прозвучит ли следующий ответ.",
    checked: start.enabled,
    onChange: (checked) =>
      section.change((draft) => {
        draft.tts.enabled = checked;
      }),
  });
  section.bind((saved) => enabled.set(saved.tts.enabled));

  let typed = "";
  let remember = true;
  const keyHint = (): { text: string; kind: "hint" | "error" | "ok" } => {
    const status = store.get().secrets.fish ?? NO_KEY;
    if (status.present) {
      return status.persisted
        ? { text: "Ключ сохранён в хранилище учётных данных Windows.", kind: "ok" }
        : { text: "Ключ действует до закрытия приложения. Сохраните его, чтобы не вводить заново.", kind: "hint" };
    }
    return { text: "Ключ API с fish.audio — раздел API Keys в личном кабинете.", kind: "hint" };
  };

  const key = secretField({
    label: "API-ключ Fish Audio",
    placeholder: "Ключ с fish.audio",
    hint: keyHint().text,
    onInput: (value) => {
      typed = value;
      saveKey.disabled = !value.trim();
    },
  });
  key.input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      saveKey.click();
    }
  });
  const showHint = () => {
    const hint = keyHint();
    key.setHint(hint.text, hint.kind);
    removeKey.hidden = !(store.get().secrets.fish ?? NO_KEY).present;
  };

  const saveKey = button("Сохранить ключ", {
    iconName: "key-round",
    disabled: true,
    onClick: () => {
      const value = typed.trim();
      if (!value) {
        return;
      }
      busy(saveKey, true, "Сохраняю…");
      call<SecretStatus>("set_fish_key", { apiKey: value, remember })
        .then((status) => {
          typed = "";
          key.set("");
          store.patch((state) => ({ secrets: { ...state.secrets, fish: status } }));
          showHint();
          toast(status.persisted ? "Ключ сохранён." : "Ключ принят — до закрытия приложения.", "success");
        })
        .catch(toastError)
        .finally(() => {
          busy(saveKey, false, "Сохранить ключ");
          saveKey.disabled = true;
        });
    },
  });

  const removeKey = button("Удалить ключ", {
    variant: "danger-quiet",
    onClick: () => {
      call<SecretStatus>("forget_fish_key")
        .then((status) => {
          store.patch((state) => ({ secrets: { ...state.secrets, fish: status } }));
          showHint();
          toast("Ключ удалён.", "info");
        })
        .catch(toastError);
    },
  });

  const rememberToggle = toggleRow({
    title: "Запомнить ключ",
    note: "В хранилище учётных данных Windows. Без этого ключ живёт до закрытия приложения.",
    checked: remember,
    onChange: (checked) => {
      remember = checked;
    },
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Синтез речи" }),
    h("div", { class: "card__body stack" }, enabled.root, key.root, h("div", { class: "button-row" }, saveKey, removeKey), rememberToggle.root),
  );
}

/* ---- Голос ---- */

function voiceCard(section: Section): HTMLElement {
  const start = section.current.tts;

  const fill = () => {
    const tts = section.current.tts;
    model.setOptions([tts.model.trim(), ...tts.models].filter(Boolean));
  };

  const model = comboField({
    label: "Модель синтеза",
    value: start.model,
    placeholder: start.defaultModel || "s3-pro",
    hint: "Название модели Fish Audio. Список подсказывает, но не ограничивает.",
    options: [],
    listLabel: "Показать модели синтеза",
    onInput: (value) =>
      section.change((draft) => {
        draft.tts.model = value;
      }),
  });
  section.bind((saved) => {
    model.set(saved.tts.model);
    fill();
  });
  section.watch(
    (state) => (state.settings?.tts.models ?? []).join("\n"),
    fill,
  );
  fill();

  const refresh = button("Обновить список моделей", {
    onClick: () => void loadModels(),
  });
  const loadModels = async () => {
    await settings.flush();
    busy(refresh, true, "Запрашиваю…");
    try {
      const catalog = await call<ModelCatalog>("tts_models");
      section.change((draft) => {
        draft.tts.models = catalog.models.map((item) => item.id);
        if (catalog.defaultModel) {
          draft.tts.defaultModel = catalog.defaultModel;
        }
        if (!draft.tts.model.trim()) {
          draft.tts.model = catalog.defaultModel;
        }
      });
      toast(`Fish Audio предлагает ${plural(catalog.models.length, ["модель", "модели", "моделей"])}.`, "success");
    } catch (error) {
      toastError(error);
    } finally {
      busy(refresh, false, "Обновить список моделей");
    }
  };

  const cover = h("span", { class: "voice-card__cover", attrs: { "aria-hidden": "true" } });
  const title = h("span", { class: "voice-card__title" });
  const syncVoice = () => {
    const tts = section.current.tts;
    title.textContent = tts.voiceTitle.trim() || (tts.voiceId ? `Голос ${tts.voiceId}` : "Голос не выбран");
    cover.replaceChildren();
    cover.classList.toggle("voice-card__cover--empty", !tts.voiceCoverImage);
    if (tts.voiceCoverImage) {
      const image = h("img", { attrs: { src: tts.voiceCoverImage, alt: "" } });
      cover.append(image);
    } else {
      cover.append(icon("audio-lines", "icon"));
    }
    listen.hidden = !tts.voiceId;
  };

  const listen = button("Послушать", {
    iconName: "play",
    onClick: () => void preview(section, listen),
  });
  const choose = button("Выбрать голос", {
    variant: "primary",
    onClick: () => openVoiceLibrary(section),
  });
  const clone = button("Клонировать свой голос…", {
    onClick: () => void openCloneDialog(section),
  });
  section.watch(
    (state) => `${state.settings?.tts.voiceId}|${state.settings?.tts.voiceTitle}|${state.settings?.tts.voiceCoverImage}`,
    syncVoice,
  );
  syncVoice();

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Голос" }),
    h(
      "div",
      { class: "card__body stack" },
      h("div", { class: "voice-card" }, cover, h("div", { class: "voice-card__text" }, title), h("div", { class: "button-row" }, listen, choose, clone)),
      model.root,
      h("div", { class: "button-row" }, refresh),
    ),
  );
}

async function preview(section: Section, buttonElement: HTMLButtonElement): Promise<void> {
  const voiceId = section.current.tts.voiceId;
  if (!voiceId) {
    return;
  }
  busy(buttonElement, true, "Синтезирую…");
  try {
    await call("tts_preview", { voiceId });
  } catch (error) {
    toastError(error);
  } finally {
    busy(buttonElement, false, "Послушать");
  }
}

/* ---- Манера речи ---- */

function mannerCard(section: Section): HTMLElement {
  const start = section.current.tts;

  const karaoke = toggleRow({
    title: "Караоке-подсветка",
    note: "Подсвечивает произносимое слово в строке над полем ввода. Выключите, чтобы видеть фразу целиком.",
    checked: section.current.voice.karaoke,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.karaoke = checked;
      }),
  });

  const latency = selectField({
    label: "Задержка",
    value: LATENCY.some((item) => item.value === start.latency) ? start.latency : "balanced",
    options: LATENCY,
    hint: "Сбалансированная синтезирует быстрее, обычная — ровнее по интонации.",
    onChange: (value) =>
      section.change((draft) => {
        draft.tts.latency = value;
      }),
  });
  const instructions = textField({
    label: "Инструкция для голоса",
    value: start.instructions,
    multiline: true,
    rows: 3,
    placeholder: "Например: говори спокойным, дружелюбным тоном",
    hint: "Fish Audio вставит её перед текстом ответа. Подходит для тона и акцента.",
    onInput: (value) =>
      section.change((draft) => {
        draft.tts.instructions = value;
      }),
  });
  const temperature = numberField({
    label: "Температура",
    value: start.temperature,
    min: 0,
    max: 2,
    step: 0.05,
    onChange: (value) =>
      section.change((draft) => {
        draft.tts.temperature = value ?? 0.7;
      }),
  });
  const topP = numberField({
    label: "Top-p",
    value: start.topP,
    min: 0,
    max: 1,
    step: 0.05,
    onChange: (value) =>
      section.change((draft) => {
        draft.tts.topP = value ?? 0.7;
      }),
  });
  const format = selectField({
    label: "Формат файла при сохранении",
    value: FORMATS.some((item) => item.value === start.format) ? start.format : "wav",
    options: FORMATS,
    hint: "Для воспроизведения всегда используется WAV без потерь.",
    onChange: (value) =>
      section.change((draft) => {
        draft.tts.format = value;
      }),
  });
  const baseUrl = textField({
    label: "Base URL",
    value: start.baseUrl,
    hint: "Адрес API Fish Audio. Меняйте, только если пользуетесь совместимым сервером.",
    autocomplete: "off",
    spellcheck: false,
    onInput: (value) =>
      section.change((draft) => {
        draft.tts.baseUrl = value;
      }),
  });

  section.bind((saved) => {
    karaoke.set(saved.voice.karaoke);
    latency.set(saved.tts.latency);
    instructions.set(saved.tts.instructions);
    temperature.set(String(saved.tts.temperature));
    topP.set(String(saved.tts.topP));
    format.set(saved.tts.format);
    baseUrl.set(saved.tts.baseUrl);
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Манера речи" }),
    h(
      "div",
      { class: "card__body stack" },
      karaoke.root,
      latency.root,
      instructions.root,
      row(temperature, topP),
      h("details", { class: "disclosure" }, h("summary", {}, icon("sliders-horizontal", "icon"), h("span", { text: "Дополнительно" })), h("div", { class: "disclosure__body stack" }, format.root, baseUrl.root)),
    ),
  );
}
