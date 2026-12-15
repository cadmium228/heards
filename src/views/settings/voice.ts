/** Голосовой ввод: wake word, порог срабатывания, поведение и устройства. */

import { cancelInstall, ensureModelSelection, installModel, refreshDevices, refreshModels, removeModel } from "../../lib/actions";
import { h } from "../../lib/dom";
import { formatBytes } from "../../lib/format";
import { icon } from "../../lib/icons";
import { call } from "../../lib/ipc";
import { settings } from "../../lib/settingsDraft";
import { store } from "../../lib/store";
import type { DeviceInfo, HotkeyMode } from "../../lib/types";
import { busy, button, heading, rangeField, row, segmented, selectField, textField, toggleRow } from "../../ui/controls";
import { toast, toastError } from "../../ui/toast";
import { createModelCard, type ModelCard } from "./modelCard";
import type { Section } from "./section";

const CUSTOM = "custom";

/** Бэкенд хранит `Control`, человеку привычнее `Ctrl`. */
const showShortcut = (shortcut: string): string =>
  shortcut
    .replace(/\bControl\b/g, "Ctrl")
    .replace(/\bSuper\b/g, "Win")
    .replace(/\bBackslash\b/g, "\\")
    .replace(/\bBackquote\b/g, "`");

const shortcutKey = (event: KeyboardEvent): string | null => {
  const code = event.code;
  if (/^Key[A-Z]$/.test(code)) {
    return code.slice(3);
  }
  if (/^Digit[0-9]$/.test(code)) {
    return code.slice(5);
  }
  if (/^F(?:[1-9]|1[0-2])$/.test(code)) {
    return code;
  }
  const special: Record<string, string> = {
    Space: "Space",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Tab: "Tab",
    Escape: "Escape",
    Backspace: "Backspace",
    Delete: "Delete",
    Insert: "Insert",
    Home: "Home",
    End: "End",
    PageUp: "PageUp",
    PageDown: "PageDown",
    ArrowUp: "ArrowUp",
    ArrowDown: "ArrowDown",
    ArrowLeft: "ArrowLeft",
    ArrowRight: "ArrowRight",
    Minus: "Minus",
    Equal: "Equal",
    BracketLeft: "BracketLeft",
    BracketRight: "BracketRight",
    Backslash: "Backslash",
    Semicolon: "Semicolon",
    Quote: "Quote",
    Comma: "Comma",
    Period: "Period",
    Slash: "Slash",
    Backquote: "Backquote",
  };
  return special[code] ?? null;
};

const deviceOptions = (devices: DeviceInfo[], what: string) => [
  { value: "", label: `По умолчанию — системный ${what}` },
  ...devices.map((device) => ({ value: device.id, label: device.name + (device.default ? " · системный" : "") })),
];

const seconds = (ms: number) => `${(ms / 1000).toLocaleString("ru-RU", { maximumFractionDigits: 1 })} с`;

export function buildVoice(section: Section): Node {
  const page = h("div", { class: "settings-page" });
  page.append(
    heading("Голосовой ввод", "Ассистент слушает микрофон и откликается на фразу-активации. Распознавание идёт на этом компьютере."),
    wakeCard(section),
    behaviourCard(section),
    micCard(section),
    devicesCard(section),
  );
  return page;
}

/* ---- Wake word ---- */

function wakeCard(section: Section): HTMLElement {
  const start = section.current.voice;

  const enabled = toggleRow({
    title: "Ждать фразу-активации",
    note: "Ассистент прикидывается спящим, пока не услышит фразу. Кнопка микрофона в чате работает и без этого.",
    checked: start.wakeWordEnabled,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.wakeWordEnabled = checked;
      }),
  });
  section.bind((saved) => enabled.set(saved.voice.wakeWordEnabled));

  const missing = h("div", { class: "status-line status-line--info" }, icon("info"), h("span", { class: "status-line__text", text: "Ни одна модель wake word не скачана — слушать пока нечего. Скачайте любую ниже." }));
  const syncMissing = () => {
    const state = store.get();
    missing.hidden = !(state.settings?.voice.wakeWordEnabled) || state.wakeModels.some((model) => model.installed);
  };

  const list = h("ul", { class: "model-list" });
  const cards = new Map<string, ModelCard>();
  for (const model of store.get().wakeModels) {
    const custom = model.id === CUSTOM;
    const card = createModelCard({
      title: model.name,
      description: custom
        ? "Классификатор .onnx, обученный в openWakeWord под свою фразу."
        : `Фраза «${model.phrase}». Модель обучена на английском.`,
      bytes: model.bytes,
      radioName: "wake-model",
      installed: model.installed,
      loaded: model.loaded,
      selected: section.current.voice.wakeWordModel === model.id,
      ...(!custom
        ? {
            install: {
              label: `Скачать · ${formatBytes(model.bytes)}`,
              onInstall: () => void installModel("wake", model.id),
              onCancel: () => cancelInstall("wake"),
            },
          }
        : {
            customAction: { label: "Подключить .onnx…", iconName: "upload", onClick: () => void importCustom(section) },
          }),
      onRemove: () => void removeModel("wake", model.id),
      onSelect: () =>
        section.change((draft) => {
          draft.voice.wakeWordModel = model.id;
        }),
    });
    cards.set(model.id, card);
    list.append(card.element);
  }

  const sync = () => {
    const state = store.get();
    const selected = state.settings?.voice.wakeWordModel ?? "";
    for (const model of state.wakeModels) {
      cards.get(model.id)?.update({ installed: model.installed, loaded: model.loaded, selected: model.id === selected });
    }
    syncMissing();
  };
  section.watch((state) => state.wakeModels, sync);
  section.watch((state) => state.settings?.voice.wakeWordModel ?? "", sync);
  section.watch((state) => state.settings?.voice.wakeWordEnabled ?? false, sync);
  for (const [id, card] of cards) {
    section.watch(
      (state) => state.downloads[id] ?? null,
      (download) => card.updateProgress(download),
    );
  }

  const threshold = rangeField({
    label: "Порог срабатывания",
    min: 0.1,
    max: 0.99,
    step: 0.01,
    value: start.wakeWordThreshold,
    format: (value) => value.toLocaleString("ru-RU", { minimumFractionDigits: 2, maximumFractionDigits: 2 }),
    hint: "Ниже — откликается легче, но чаще ошибочно. Aria-wake сравнивает вероятность фразы с этим порогом; одного срабатывания достаточно, чтобы начать запись.",
    onChange: (value) =>
      section.change((draft) => {
        draft.voice.wakeWordThreshold = value;
      }),
  });
  section.bind((saved) => threshold.set(saved.voice.wakeWordThreshold));

  /* --- Подбор порога на живом звуке --- */

  const meterFill = h("div", { class: "probe__fill" });
  const meterMark = h("div", { class: "probe__mark" });
  const meter = h("div", { class: "probe__meter", attrs: { role: "meter", "aria-label": "Сила срабатывания", "aria-valuemin": "0", "aria-valuemax": "100" } }, meterFill, meterMark);
  const probeText = h("p", { class: "field-hint", text: "Скажите фразу 3–4 раза обычным голосом, затем помолчите и поговорите о другом." });
  let best = 0;
  let seen = 0;

  const probe = button("Подобрать на живом звуке", {
    iconName: "mic",
    onClick: () => void runProbe(),
  });
  const runProbe = async () => {
    if (!store.get().wakeModels.some((model) => model.installed)) {
      toast("Сначала скачайте модель wake word — ниже в списке.", "info", 6500);
      return;
    }
    await call("wakeword_probe", { seconds: 10 }).catch(toastError);
  };

  const syncProbe = () => {
    const voice = store.get().voice;
    const level = store.get().settings?.voice.wakeWordThreshold ?? 0.5;
    meterMark.style.left = `${level * 100}%`;
    probeText.hidden = !voice.probing;
    meter.hidden = !voice.probing && best === 0;
    if (voice.probing) {
      meter.dataset.active = "true";
      probeText.textContent = "Слушаю 10 секунд: скажите фразу 3–4 раза обычным голосом…";
    } else {
      delete meter.dataset.active;
    }
  };
  section.watch((state) => state.voice.probing, syncProbe);
  section.watch((state) => state.settings?.voice.wakeWordThreshold ?? 0, syncProbe);
  section.watch(
    (state) => (state.voice.probing ? state.voice.score : 0),
    (score) => {
      if (!store.get().voice.probing) {
        return;
      }
      seen += 1;
      best = Math.max(best, score);
      meterFill.style.width = `${Math.min(100, score * 100)}%`;
      meter.setAttribute("aria-valuenow", String(Math.round(score * 100)));
      meter.setAttribute("aria-valuetext", score > 0.05 ? "фраза слышна" : "");
    },
  );
  section.watch(
    (state) => state.voice.probing,
    (active) => {
      if (active) {
        best = 0;
        seen = 0;
        meterFill.style.width = "0%";
      } else if (seen > 0) {
        const level = section.current.voice.wakeWordThreshold;
        probeText.textContent =
          best >= level
            ? `Фраза слышна хорошо: лучшая сработка ${best.toLocaleString("ru-RU", { maximumFractionDigits: 2 })}. Текущий порог ${level.toLocaleString("ru-RU", { maximumFractionDigits: 2 })} подходит.`
            : `За 10 секунд фраза не набрала порог ${level.toLocaleString("ru-RU", { maximumFractionDigits: 2 })}. Скажите фразу чуть громче и чётче или опустите порог.`;
        probeText.hidden = false;
      }
    },
  );
  syncProbe();

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Wake word" }),
    h("div", { class: "card__body stack" }, enabled.root, missing, list, threshold.root, meter, probeText, h("div", { class: "button-row" }, probe)),
  );
}

async function importCustom(section: Section): Promise<void> {
  try {
    const imported = await call<{ name: string; bytes: number } | null>("wakeword_import");
    if (!imported) {
      return;
    }
    await refreshModels();
    ensureModelSelection("wake");
    section.change((draft) => {
      draft.voice.wakeWordModel = CUSTOM;
    });
    toast(`Модель «${imported.name}» подключена.`, "success");
  } catch (error) {
    toastError(error);
    void refreshModels();
  }
}

/* ---- Поведение ---- */

function behaviourCard(section: Section): HTMLElement {
  const start = section.current.voice;

  const autoSend = toggleRow({
    title: "Отправлять сказанное сразу",
    note: "Фраза после wake word уходит модели без правки. Выключите, чтобы текст попадал в поле ввода.",
    checked: start.autoSend,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.autoSend = checked;
      }),
  });
  const silence = rangeField({
    label: "Пауза в конце фразы",
    min: 300,
    max: 2000,
    step: 50,
    value: start.silenceMs,
    format: seconds,
    hint: "Тишина дольше этой паузы означает, что фраза закончилась. На запись по удержанию горячей клавиши не действует.",
    onChange: (value) =>
      section.change((draft) => {
        draft.voice.silenceMs = Math.round(value);
      }),
  });
  const bargeIn = toggleRow({
    title: "Прерывать ответ голосом",
    note: "Новая фраза с wake word или в режиме «Нажать» останавливает ответ модели и озвучивание.",
    checked: start.bargeIn,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.bargeIn = checked;
      }),
  });
  const sounds = toggleRow({
    title: "Звуковые сигналы",
    note: "Короткий сигнал: ассистент услышал фразу и начал слушать.",
    checked: start.sounds,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.sounds = checked;
      }),
  });

  const hint =
    "Нажмите поле и введите сочетание. Можно назначить одну клавишу — она сработает в любом приложении, даже когда вы печатаете.";
  const hotkey = textField({
    label: "Горячая клавиша",
    value: showShortcut(start.pushToTalk || "Control+Alt+Space"),
    placeholder: "Ctrl+Alt+Space",
    hint,
    autocomplete: "off",
    attrs: { readonly: "" },
  });
  const clearHotkey = button("Выключить", {
    variant: "quiet",
    onClick: () => {
      hotkey.set("");
      hotkey.setHint("Горячая клавиша выключена.", "hint");
      section.change((draft) => {
        draft.voice.pushToTalk = "";
      });
    },
  });
  hotkey.input.addEventListener("focus", () => {
    hotkey.setHint("Нажмите новое сочетание или одну клавишу…", "hint");
  });
  hotkey.input.addEventListener("blur", () => {
    hotkey.setHint(hint, "hint");
    hotkey.set(showShortcut(section.current.voice.pushToTalk || ""));
  });
  hotkey.input.addEventListener("keydown", (event) => {
    if (event.repeat) {
      event.preventDefault();
      return;
    }
    // Tab без модификаторов выпускает из поля, Escape отменяет выбор.
    if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      hotkey.input.blur();
      return;
    }
    if (["Control", "Shift", "Alt", "Meta"].includes(event.key)) {
      event.preventDefault();
      return;
    }
    const key = shortcutKey(event);
    if (!key) {
      event.preventDefault();
      hotkey.setHint("Эту клавишу нельзя назначить.", "error");
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    const modifiers = [
      event.ctrlKey ? "Control" : "",
      event.altKey ? "Alt" : "",
      event.shiftKey ? "Shift" : "",
      event.metaKey ? "Super" : "",
    ].filter(Boolean);
    const combo = [...modifiers, key].join("+");
    hotkey.set(showShortcut(combo));
    hotkey.setHint(
      modifiers.length === 0
        ? "Одна клавиша срабатывает глобально — она будет мешать, когда вы печатаете."
        : "Сочетание сохранено. Работает в любом приложении.",
      "ok",
    );
    section.change((draft) => {
      draft.voice.pushToTalk = combo;
    });
  });

  const modeHint = (mode: HotkeyMode): string =>
    mode === "toggle"
      ? "Одно нажатие включает постоянное прослушивание: ассистент отвечает и продолжает слушать, можно перебивать. Ещё нажатие — выключить. Шумовые обрывки распознавания отбрасываются, новый чат по таймауту не создаётся."
      : "Пока клавиша зажата, запись не останавливается на паузах. Отпустите — фраза сразу уйдёт в чат.";
  const mode = segmented({
    label: "Режим горячей клавиши",
    value: start.hotkeyMode,
    options: [
      { value: "hold", label: "Удерживать" },
      { value: "toggle", label: "Нажать" },
    ],
    onChange: (value) => {
      const next = value as HotkeyMode;
      mode.setHint(modeHint(next), "hint");
      section.change((draft) => {
        draft.voice.hotkeyMode = next;
      });
    },
  });
  mode.setHint(modeHint(start.hotkeyMode), "hint");

  section.bind((saved) => {
    autoSend.set(saved.voice.autoSend);
    silence.set(saved.voice.silenceMs);
    bargeIn.set(saved.voice.bargeIn);
    sounds.set(saved.voice.sounds);
    hotkey.set(showShortcut(saved.voice.pushToTalk || ""));
    mode.set(saved.voice.hotkeyMode);
    mode.setHint(modeHint(saved.voice.hotkeyMode), "hint");
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Как слушать" }),
    h(
      "div",
      { class: "card__body stack" },
      autoSend.root,
      silence.root,
      bargeIn.root,
      sounds.root,
      hotkey.root,
      mode.root,
      h("div", { class: "button-row" }, clearHotkey),
    ),
  );
}

/* ---- Микрофон ---- */

function micCard(section: Section): HTMLElement {
  const start = section.current.voice;

  const noise = toggleRow({
    title: "Шумоподавление RNNoise",
    note: "Убирает ровный фон до распознавания и wake word. Голос при этом остаётся.",
    checked: start.noiseSuppression,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.noiseSuppression = checked;
      }),
  });
  const gain = toggleRow({
    title: "Автоматическая громкость",
    note: "Подтягивает тихую речь и приглушает слишком громкую, чтобы распознавание не захлёбывалось.",
    checked: start.autoGain,
    onChange: (checked) =>
      section.change((draft) => {
        draft.voice.autoGain = checked;
      }),
  });
  const status = h("p", { class: "field-hint" });
  const runTest = async () => {
    await settings.flush();
    await call("audio_test_input").catch(toastError);
  };
  const test = button("Записать 3 секунды и прослушать", {
    iconName: "mic",
    onClick: () => void runTest(),
  });
  const syncTest = () => {
    const active = store.get().voice.micTesting;
    busy(test, active, active ? "Записываю…" : "Записать 3 секунды и прослушать");
    status.textContent = active
      ? "Записываю 3 секунды уже очищенного звука…"
      : "Запись звучит в 48 кГц — как микрофон слышит ассистент. Выключите обе обработки, чтобы сравнить с исходным звуком.";
  };
  section.watch((state) => state.voice.micTesting, syncTest);
  syncTest();
  section.bind((saved) => {
    noise.set(saved.voice.noiseSuppression);
    gain.set(saved.voice.autoGain);
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Микрофон и обработка" }),
    h("div", { class: "card__body stack" }, noise.root, gain.root, h("div", { class: "button-row" }, test), status),
  );
}

/* ---- Устройства ---- */

function devicesCard(section: Section): HTMLElement {
  const start = section.current.voice;
  const initial = store.get().devices;

  const input = selectField({
    label: "Микрофон",
    value: start.inputDevice,
    options: deviceOptions(initial.inputs, "микрофон"),
    onChange: (value) =>
      section.change((draft) => {
        draft.voice.inputDevice = value;
      }),
  });
  const output = selectField({
    label: "Динамик",
    value: start.outputDevice,
    options: deviceOptions(initial.outputs, "динамик"),
    onChange: (value) =>
      section.change((draft) => {
        draft.voice.outputDevice = value;
      }),
  });
  section.bind((saved) => {
    input.set(saved.voice.inputDevice);
    output.set(saved.voice.outputDevice);
  });
  section.watch(
    (state) => state.devices,
    (devices) => {
      input.setOptions(deviceOptions(devices.inputs, "микрофон"), section.current.voice.inputDevice);
      output.setOptions(deviceOptions(devices.outputs, "динамик"), section.current.voice.outputDevice);
    },
  );

  const volume = rangeField({
    label: "Громкость ответов",
    min: 0,
    max: 1,
    step: 0.05,
    value: start.volume,
    format: (value) => `${Math.round(value * 100)} %`,
    onChange: (value) =>
      section.change((draft) => {
        draft.voice.volume = value;
      }),
  });
  section.bind((saved) => volume.set(saved.voice.volume));

  const unavailable = h("div", { class: "status-line status-line--error" }, icon("circle-alert"), h("span", { class: "status-line__text", text: "Не удалось открыть устройство вывода — ответы не будут слышны. Выберите другой динамик или проверьте, не занят ли он." }));
  section.watch((state) => state.outputAvailable, (available) => (unavailable.hidden = available));

  const test = button("Проверить звук", {
    iconName: "volume-2",
    onClick: () => call("audio_test_output").catch(toastError),
  });
  const refresh = button("Обновить список", {
    onClick: () => void refreshDevices().catch(toastError),
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Устройства" }),
    h("div", { class: "card__body stack" }, row(input, output), unavailable, volume.root, h("div", { class: "button-row" }, test, refresh)),
  );
}
