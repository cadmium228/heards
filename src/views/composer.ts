/** Поле ввода сообщения: авторост, Enter — отправить, микрофон с индикатором уровня
 * и строка голосового режима (распознанное на лету, подсветка произносимого). */

import { openSettings, pressVoice, sendMessage, stopGeneration } from "../lib/actions";
import { h } from "../lib/dom";
import { call } from "../lib/ipc";
import { icon, setIcon } from "../lib/icons";
import { store, type SpokenSegment } from "../lib/store";
import type { VoiceState } from "../lib/types";
import { toastError } from "../ui/toast";

export interface Composer {
  element: HTMLElement;
  /** Заменяет текст в поле и переносит туда фокус. */
  replaceDraft(text: string): void;
  focus(): void;
}

const MIC_LABEL: Record<VoiceState, string> = {
  idle: "Записать сообщение голосом",
  listening: "Закончить запись и показать текст",
  thinking: "Отменить",
  speaking: "Остановить озвучивание",
};

const MAX_HEIGHT = 200;

export function createComposer(): Composer {
  const hudIcon = h("span", { class: "voice-hud__icon" }, icon("mic"));
  const hudText = h("div", { class: "voice-hud__text", attrs: { "aria-live": "polite" } });
  const hudAction = h("button", { class: "btn btn--sm btn--secondary voice-hud__action", attrs: { type: "button" } });
  let hudRun: (() => void) | null = null;
  hudAction.addEventListener("click", () => hudRun?.());
  const hud = h("div", { class: "voice-hud", attrs: { "data-state": "idle" } }, hudIcon, hudText, hudAction);

  const input = h("textarea", {
    class: "composer__input",
    attrs: { rows: "1", placeholder: "Напишите сообщение", "aria-label": "Сообщение", autocomplete: "off" },
  });
  const stop = h("button", {
    class: "icon-btn composer__stop",
    attrs: { type: "button", "aria-label": "Остановить ответ", "data-tip": "Остановить ответ", hidden: "" },
    on: {
      click: () => {
        const id = store.get().chat?.id;
        if (id) {
          stopGeneration(id);
        }
      },
    },
  }, icon("square"));
  const send = h("button", {
    class: "send-btn",
    attrs: { type: "button", "aria-label": "Отправить", disabled: "" },
    on: {
      click: () => void submit(),
    },
  }, icon("arrow-up"));
  const mic = h("button", { class: "mic-orb", attrs: { type: "button", "aria-label": MIC_LABEL.idle } }, icon("mic"));
  const hint = h("p", { class: "composer__hint" });
  const element = h(
    "div",
    { class: "composer-wrap" },
    hud,
    h("div", { class: "composer" }, input, h("div", { class: "composer__bar" }, mic, h("div", { class: "composer__right" }, stop, send))),
    hint,
  );

  /* ---- Черновик: у каждого чата свой, переживает переключение ---- */

  const drafts = new Map<string | null, { text: string }>();
  let chatId = store.get().chat?.id ?? null;
  let submitting = false;

  const resize = () => {
    input.style.height = "auto";
    const line = Number.parseFloat(getComputedStyle(input).lineHeight) || 24;
    // До загрузки шрифта scrollHeight может быть меньше строки; не даём полю схлопнуться.
    const natural = Math.max(input.scrollHeight, Math.ceil(line) + 8);
    input.style.height = `${Math.min(natural, MAX_HEIGHT)}px`;
  };

  requestAnimationFrame(resize);
  window.addEventListener("resize", resize);
  document.fonts?.ready.then(resize).catch(() => undefined);

  const sync = () => {
    send.toggleAttribute("disabled", submitting || !input.value.trim());
  };

  const saveDraft = () => {
    drafts.set(chatId, { text: input.value });
    resize();
    sync();
  };

  const submit = async () => {
    const draft = drafts.get(chatId);
    if (submitting || !draft?.text.trim()) {
      return;
    }
    let target = chatId;
    submitting = true;
    sync();
    try {
      const sent = await sendMessage(draft.text, store.get().replyVoice, (id) => {
        // До переключения переносим и правки, сделанные за время создания чата.
        drafts.set(id, drafts.get(target) ?? draft);
        drafts.delete(target);
        target = id;
      });
      if (sent && drafts.get(target) === draft) {
        drafts.delete(target);
        if (chatId === target) {
          input.value = "";
          resize();
        }
      }
    } finally {
      submitting = false;
      sync();
      if (chatId === target && store.get().view.name === "chat") {
        input.focus();
      }
    }
  };

  input.addEventListener("input", saveDraft);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      void submit();
    }
  });

  const syncStreaming = () => {
    const state = store.get();
    stop.hidden = chatId === null || !state.streaming.has(chatId);
  };

  store.watch(
    (state) => state.chat?.id ?? null,
    (id) => {
      chatId = id;
      input.value = drafts.get(id)?.text ?? "";
      resize();
      sync();
      syncStreaming();
    },
  );

  store.watch(
    (state) => state.compose,
    (request) => {
      if (!request) {
        return;
      }
      const current = input.value.trimEnd();
      input.value = current ? `${current}\n${request.text}` : request.text;
      saveDraft();
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    },
  );

  store.watch((state) => state.streaming, syncStreaming);

  /* ---- Микрофон ---- */

  mic.addEventListener("click", pressVoice);

  store.watch(
    (state) => state.voice.level,
    (level) => mic.style.setProperty("--level", Math.max(0, Math.min(1, level)).toFixed(3)),
  );

  /* ---- Голосовая строка ---- */

  const renderKaraoke = (segment: SpokenSegment | null) => {
    const words = segment?.words ?? [];
    const karaoke = store.get().settings?.voice.karaoke ?? true;
    if (!karaoke || !segment || words.length === 0) {
      karaokeKey = "";
      hudText.textContent = segment?.text.trim() || "Говорю…";
      return;
    }
    // Пересобираем слова только для новой фразы; смена слова — это лишь атрибут.
    const key = `${segment.index}|${words.length}|${words.map((word) => word.text).join("\u0000")}`;
    if (key !== karaokeKey) {
      karaokeKey = key;
      karaokeSpans.length = 0;
      hudText.replaceChildren();
      for (const word of words) {
        const span = h("span", { class: "karaoke__word", text: word.text });
        karaokeSpans.push(span);
        hudText.append(span);
        if (!word.text.endsWith(" ")) {
          hudText.append(" ");
        }
      }
    }
    karaokeSpans.forEach((span, index) => {
      span.dataset.state = index < segment.current ? "done" : index === segment.current ? "now" : "todo";
    });
  };
  let karaokeKey = "";
  const karaokeSpans: HTMLElement[] = [];

  const renderHud = () => {
    const voice = store.get().voice;
    const state = voice.state;
    mic.dataset.state = state;
    mic.setAttribute(
      "aria-label",
      state === "listening" && voice.toggle ? "Выключить постоянное прослушивание" : MIC_LABEL[state],
    );
    hud.dataset.state = state;
    hud.hidden = state === "idle";
    switch (state) {
      case "idle":
        hudRun = null;
        break;
      case "listening":
        setIcon(hudIcon, "mic");
        hudText.textContent = voice.partial.trim() || (voice.toggle ? "Слушаю постоянно…" : "Слушаю…");
        hudAction.textContent = voice.toggle ? "Выключить" : "Отмена";
        hudRun = () => call("voice_cancel").catch(toastError);
        break;
      case "thinking":
        hudIcon.replaceChildren(icon("loader-circle", "icon icon--spin"));
        hudText.textContent = "Думаю…";
        hudAction.textContent = "Отменить";
        hudRun = () => call("voice_cancel").catch(toastError);
        break;
      case "speaking":
        setIcon(hudIcon, "volume-2");
        renderKaraoke(voice.segment);
        hudAction.textContent = "Остановить";
        hudRun = () => call("tts_stop").catch(toastError);
        break;
    }
  };

  store.watch((state) => state.voice.state, renderHud);
  store.watch((state) => state.voice.toggle, renderHud);
  store.watch(
    (state) => (state.voice.state === "listening" ? state.voice.partial : ""),
    (partial) => {
      if (partial) {
        hudText.textContent = partial;
      }
    },
  );
  store.watch(
    (state) => (state.voice.state === "speaking" ? state.voice.segment : null),
    (segment) => {
      if (segment) {
        renderKaraoke(segment);
      }
    },
  );

  /* ---- Подсказка под полем ---- */

  const renderHint = () => {
    const state = store.get();
    const settings = state.settings;
    hint.replaceChildren();
    if (settings?.voice.wakeWordEnabled) {
      const model = state.wakeModels.find((item) => item.id === settings.voice.wakeWordModel && item.installed);
      if (model) {
        hint.append(h("span", { class: "composer__wake" }, icon("audio-lines"), `Скажите «${model.phrase}» — я услышу`));
      }
    }
    if (settings && (!settings.llm.model || settings.llm.providers.length === 0)) {
      const link = h("button", {
        class: "text-link",
        attrs: { type: "button" },
        on: {
          click: () => openSettings("model"),
        },
      }, "Выберите модель, чтобы отправлять сообщения");
      hint.append(link);
    } else {
      hint.append("Enter — отправить · Shift+Enter — новая строка");
    }
  };
  store.watch((state) => state.voice.manual, renderHud);
  store.watch((state) => state.settings?.voice.karaoke ?? true, () => {
    if (store.get().voice.state === "speaking") {
      renderHud();
    }
  });
  store.watch((state) => state.settings?.voice.wakeWordEnabled ?? false, renderHint);
  store.watch((state) => state.settings?.voice.wakeWordModel ?? "", renderHint);
  store.watch((state) => state.wakeModels, renderHint);
  store.watch((state) => state.settings?.llm.model ?? "", renderHint);
  store.watch((state) => state.settings?.llm.providers.length ?? 0, renderHint);
  renderHud();
  renderHint();
  syncStreaming();

  return {
    element,
    focus() {
      input.focus();
    },
    replaceDraft(text) {
      input.value = text;
      saveDraft();
      input.focus();
      input.setSelectionRange(text.length, text.length);
    },
  };
}
