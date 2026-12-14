/** Экран чата: шапка, сообщения (поток правится на лету), приветствие для пустого чата. */

import { createChat, openSettings, regenerate, renameChat } from "../lib/actions";
import { copyText } from "../lib/clipboard";
import { frameThrottle, h } from "../lib/dom";
import { call } from "../lib/ipc";
import { icon, setIcon, type IconName } from "../lib/icons";
import { renderInto } from "../lib/markdown";
import { settings } from "../lib/settingsDraft";
import { store } from "../lib/store";
import type { Message } from "../lib/types";
import { openMenu } from "../ui/menu";
import { toast, toastError } from "../ui/toast";
import type { Composer } from "./composer";

interface Reasoning {
  details: HTMLDetailsElement;
  body: HTMLElement;
}

interface Entry {
  message: Message;
  root: HTMLElement;
  body: HTMLElement | null;
  reasoning: Reasoning | null;
  /** Список действий агента, если модель что-то вызывала. */
  tools: HTMLElement | null;
  toolsKey: string;
  /** Пользователь раскрывал или сворачивал размышления сам — дальше не трогаем. */
  touched: boolean;
  note: HTMLElement | null;
  foot: HTMLElement | null;
  footKey: string;
}

interface Paint {
  lastAssistantId: string | null;
  speakingId: string | null;
}

/** Отправная точка нового сообщения: всё его содержимое ещё не показано. */
const BLANK: Message = { id: "", role: "assistant", content: "", reasoning: "", status: "pending", error: null, usage: null, source: "text", spoken: false, tools: [], createdAt: 0 };

const SUGGESTIONS = [
  "Объясни, как работает распознавание речи, простыми словами",
  "Придумай три идеи, чем заняться в выходные дома",
  "Помоги написать вежливое письмо: переношу встречу на час позже",
];

function announce(text: string): void {
  const region = document.getElementById("announcer");
  if (region) {
    region.textContent = text;
  }
}

export function createChatView(composer: Composer): HTMLElement {
  const titleButton = h("button", {
    class: "chat-header__name",
    attrs: { type: "button", "data-tip": "Переименовать" },
    on: {
      click: () => {
        const chatId = store.get().chat?.id;
        if (chatId) {
          void renameChat(chatId);
        }
      },
    },
  });
  const caption = h("span", { class: "chat-header__caption" });
  const voiceToggle = h("button", {
    class: "icon-btn",
    attrs: { type: "button", "aria-pressed": "false" },
    on: {
      click: () => {
        const state = store.get();
        const next = !state.replyVoice;
        if (next && (!state.settings?.tts.voiceId || !state.secrets.fish?.present)) {
          toast(
            state.settings?.tts.voiceId
              ? "Добавьте ключ Fish Audio в настройках синтеза речи."
              : "Сначала выберите голос Fish Audio в настройках.",
            "info",
            6000,
          );
          openSettings("tts");
          return;
        }
        settings.change((draft) => {
          draft.tts.enabled = next;
        });
      },
    },
  }, icon("volume-x"));
  const syncVoiceToggle = (on: boolean) => {
    voiceToggle.setAttribute("aria-pressed", String(on));
    voiceToggle.setAttribute("aria-label", on ? "Не озвучивать ответы" : "Озвучивать ответы голосом");
    voiceToggle.dataset.tip = on ? "Озвучивать ответы: включено" : "Озвучивать ответы голосом";
    setIcon(voiceToggle, on ? "volume-2" : "volume-x");
  };
  const agentToggle = h("button", {
    class: "icon-btn agent-toggle",
    attrs: { type: "button", "aria-pressed": "false" },
    on: {
      click: () => {
        const next = !(store.get().settings?.agent.enabled ?? false);
        settings.change((draft) => {
          draft.agent.enabled = next;
        });
        // Следующая фраза уже должна уйти в бэкенд с новым режимом.
        void settings.flush();
        toast(
          next
            ? "Агент включён: модель может выполнять действия на компьютере."
            : "Агент выключен: обычный чат.",
          "info",
          5000,
        );
      },
    },
  }, icon("sparkles"));
  const syncAgentToggle = (on: boolean) => {
    agentToggle.setAttribute("aria-pressed", String(on));
    agentToggle.setAttribute("aria-label", on ? "Выключить агентский режим" : "Включить агентский режим");
    agentToggle.dataset.tip = on ? "Агент: включён" : "Агент: выключен";
  };
  store.watch(
    (state) => state.settings?.agent.enabled ?? false,
    syncAgentToggle,
  );
  store.watch(
    (state) => state.replyVoice,
    (on) => syncVoiceToggle(on),
  );
  // Единственный переключатель — «Озвучивать ответы голосом» в настройках;
  // кнопка в шапке показывает, реально ли прозвучит следующий ответ.
  store.watch(
    (state) => `${state.settings?.tts.enabled}|${state.settings?.tts.voiceId}|${state.secrets.fish?.present ?? false}`,
    () => {
      const state = store.get();
      const on = Boolean(state.settings?.tts.enabled && state.settings.tts.voiceId && state.secrets.fish?.present);
      if (store.get().replyVoice !== on) {
        store.patch({ replyVoice: on });
      }
    },
  );

  const header = h(
    "header",
    { class: "chat-header" },
    h("div", { class: "chat-header__heading" }, titleButton, caption),
    h("div", { class: "chat-header__actions" }, agentToggle, voiceToggle),
  );

  /* ---- Пустые состояния ---- */

  const noChat = h(
    "div",
    { class: "welcome", hidden: true },
    h("h1", { class: "welcome__title", text: "Здесь будут ваши разговоры" }),
    h("p", { class: "welcome__lead", text: "Задайте вопрос письмом или голосом — модель ответит, а при желании и озвучит ответ." }),
    h(
      "button",
      {
        class: "btn btn--primary",
        attrs: { type: "button" },
        on: {
          click: () => {
            void createChat();
          },
        },
      },
      icon("plus"),
      h("span", { class: "btn-label", text: "Начать чат" }),
    ),
  );

  const checklist = h("ul", { class: "setup" });
  const ideas = h(
    "div",
    { class: "welcome__ideas" },
    ...SUGGESTIONS.map((text) =>
      h(
        "button",
        {
          class: "idea",
          attrs: { type: "button" },
          on: {
            click: () => composer.replaceDraft(text),
          },
        },
        h("span", { class: "idea__text", text: text }),
        icon("arrow-right", "icon idea__arrow"),
      ),
    ),
  );
  const welcome = h(
    "div",
    { class: "welcome", hidden: true },
    h("h1", { class: "welcome__title", text: "Чем помочь?" }),
    h("p", { class: "welcome__lead", text: "Напишите сообщение или нажмите на микрофон и скажите." }),
    checklist,
    ideas,
  );

  const column = h("div", { class: "chat-column" }, welcome, noChat);
  const scroller = h("div", { class: "chat-scroll" }, column);
  const element = h("section", { class: "chat-view", attrs: { "aria-label": "Чат" } }, header, scroller, h("div", { class: "chat-bottom" }, composer.element));

  /* ---- Сообщения ---- */

  const entries = new Map<string, Entry>();
  let speakingId: string | null = null;

  const actionButton = (label: string, iconName: IconName, run: () => void): HTMLButtonElement => {
    const button = h("button", {
      class: "icon-btn msg__action",
      attrs: { type: "button", "aria-label": label, "data-tip": label },
      on: {
        click: () => run(),
      },
    }, icon(iconName));
    return button;
  };

  const fileName = (path: string): string => path.split(/[\\/]/).pop() || path;

  const artifactMenu = (anchor: HTMLElement, path: string): void => {
    openMenu(anchor, [
      {
        label: "Открыть",
        iconName: "external-link",
        onSelect: () => call("open_path", { path }).catch(toastError),
      },
      {
        label: "Показать в проводнике",
        iconName: "folder-open",
        onSelect: () => call("reveal_path", { path }).catch(toastError),
      },
      {
        label: "Скопировать путь",
        iconName: "copy",
        onSelect: () => {
          void copyText(path).then((copied) => {
            if (copied) {
              toast("Путь скопирован.", "success", 2000);
            }
          });
        },
      },
    ]);
  };

  const artifactButton = (path: string): HTMLButtonElement =>
    h(
      "button",
      {
        class: "msg__tool-file",
        attrs: { type: "button", "data-tip": "Открыть · ПКМ — показать в проводнике" },
        on: {
          click: () => call("open_path", { path }).catch(toastError),
          contextmenu: (event) => {
            event.preventDefault();
            event.stopPropagation();
            artifactMenu(event.currentTarget as HTMLElement, path);
          },
        },
      },
      icon("file-text"),
      h("span", { text: fileName(path) }),
    );

  const copyMessage = (button: HTMLButtonElement, message: Message) => {
    void copyText(message.content).then((copied) => {
      if (!copied) {
        toast("Не удалось скопировать. Выделите текст и скопируйте вручную.", "error");
        return;
      }
      setIcon(button, "check");
      announce("Скопировано");
      window.setTimeout(() => setIcon(button, "copy"), 1600);
    });
  };

  const speak = (chatId: string, message: Message) => {
    speakingId = message.id;
    render();
    call("tts_speak_message", { chatId, messageId: message.id }).catch((error: unknown) => {
      speakingId = null;
      render();
      toastError(error);
    });
  };

  const paint = (entry: Entry, next: Message, paintOf: Paint) => {
    const prev = entry.message;
    entry.message = next;
    entry.root.dataset.status = next.status;

    if (next.role === "user") {
      if (!entry.body || prev.content !== next.content) {
        entry.body?.remove();
        entry.body = h("div", { class: "msg__bubble", text: next.content });
        entry.root.append(entry.body);
      }
      if (!entry.foot) {
        const copy = actionButton("Скопировать", "copy", () => copyMessage(copy, next));
        entry.foot = h("div", { class: "msg__foot msg__foot--user" }, next.source === "voice" ? h("span", { class: "msg__meta", attrs: { title: "Отправлено голосом" } }, icon("mic")) : null, copy);
        entry.root.append(entry.foot);
      }
      return;
    }

    const thinking = next.status === "pending" && !next.content;

    if (next.reasoning) {
      if (!entry.reasoning) {
        const body = h("div", { class: "msg__reasoning-body" });
        const details = h("details", { class: "disclosure msg__reasoning" }, h("summary", {}, icon("audio-lines", "icon"), h("span", { text: "Ход размышлений" })), body);
        details.querySelector("summary")?.addEventListener("click", () => {
          entry.touched = true;
        });
        entry.reasoning = { details, body };
        entry.root.prepend(details);
      }
      if (entry.reasoning.body.textContent !== next.reasoning) {
        entry.reasoning.body.textContent = next.reasoning;
      }
      // Пока модель только думает, размышления открыты; с первым словом ответа сворачиваются.
      if (!entry.touched) {
        entry.reasoning.details.open = thinking;
      }
    }

    if (next.content) {
      const created = !entry.body;
      const body = entry.body ?? h("div", { class: "prose msg__body" });
      if (created) {
        entry.body = body;
        if (entry.reasoning) {
          entry.reasoning.details.after(body);
        } else {
          entry.root.append(body);
        }
      }
      // Тело только что создано — рисуем обязательно, даже если текст не изменился.
      if (created || prev.content !== next.content) {
        renderInto(body, next.content);
      }
      body.classList.toggle("is-streaming", next.status === "pending");
    } else {
      entry.body?.remove();
      entry.body = null;
    }

    const failed = next.status === "error";
    const stopped = next.status === "cancelled";

    // Действия агента: что вызвали и чем закончилось. Живут прямо в сообщении.
    if (next.tools.length > 0) {
      const key = next.tools
        .map((tool) => `${tool.id}|${tool.status}|${tool.summary}`)
        .join("\n");
      if (!entry.tools) {
        const list = h("ul", { class: "msg__tools-list" });
        const details = h(
          "details",
          { class: "msg__tools", attrs: { open: "" } },
          h("summary", {}, icon("sparkles", "icon"), h("span", { text: "Действия агента" })),
          list,
        );
        entry.tools = details;
        entry.toolsKey = "";
      }
      if (entry.toolsKey !== key) {
        entry.toolsKey = key;
        const list = entry.tools.querySelector(".msg__tools-list") as HTMLElement;
        const icons: Record<string, [IconName, string]> = {
          running: ["loader-circle", "icon icon--spin"],
          ok: ["circle-check", "icon"],
          error: ["circle-alert", "icon"],
          blocked: ["lock", "icon"],
        };
        list.replaceChildren(
          ...next.tools.map((tool) => {
            const [name, iconClass] = icons[tool.status] ?? icons.ok;
            return h(
              "li",
              {
                class: "msg__tool",
                dataset: { state: tool.status },
                on: tool.path
                  ? {
                      contextmenu: (event) => {
                        event.preventDefault();
                        artifactMenu(event.currentTarget as HTMLElement, tool.path);
                      },
                    }
                  : undefined,
              },
              icon(name, iconClass),
              h(
                "div",
                { class: "msg__tool-text" },
                h("span", { class: "msg__tool-title", text: tool.title || tool.name }),
                tool.summary && tool.summary !== tool.title
                  ? h("span", { class: "msg__tool-summary", text: tool.summary })
                  : null,
                tool.path ? artifactButton(tool.path) : null,
              ),
            );
          }),
        );
      }
      const anchor = entry.body ?? entry.reasoning?.details ?? null;
      if (anchor) {
        anchor.after(entry.tools);
      } else if (entry.tools.parentElement !== entry.root) {
        entry.root.prepend(entry.tools);
      }
    } else if (entry.tools) {
      entry.tools.remove();
      entry.tools = null;
      entry.toolsKey = "";
    }

    const noteKind = failed ? "error" : stopped ? "info" : "";
    const latest = next.id === paintOf.lastAssistantId;
    const noteText = next.error ?? "";
    if (noteKind && (!entry.note || entry.note.dataset.kind !== noteKind || entry.note.dataset.text !== noteText || entry.note.dataset.latest !== String(latest))) {
      entry.note?.remove();
      const chatId = store.get().chat?.id;
      const retry = h(
        "button",
        {
          class: "btn btn--sm btn--secondary",
          attrs: { type: "button" },
          on: {
            click: () => {
              if (chatId) {
                void regenerate(chatId, next.id);
              }
            },
          },
        },
        h("span", { class: "btn-label", text: "Повторить" }),
      );
      entry.note = h(
        "div",
        { class: `status-line status-line--${noteKind}`, dataset: { kind: noteKind, text: noteText, latest: String(latest) } },
        icon(failed ? "circle-alert" : "info"),
        h("span", { class: "status-line__text", text: failed ? next.error || "Модель не ответила." : "Ответ остановлен." }),
        latest ? retry : null,
      );
      entry.root.append(entry.note);
    } else if (!noteKind && entry.note) {
      entry.note.remove();
      entry.note = null;
    }

    const footKey = `${next.status}|${latest}|${next.id === paintOf.speakingId}|${next.spoken}`;
    if (entry.footKey !== footKey) {
      entry.footKey = footKey;
      entry.foot?.remove();
      entry.foot = null;
      if (next.status === "pending" || failed || !next.content.trim()) {
        return;
      }
      const chatId = store.get().chat?.id;
      if (!chatId) {
        return;
      }
      const speaking = next.id === paintOf.speakingId;
      const copy = actionButton("Скопировать", "copy", () => copyMessage(copy, next));
      const voice = h("button", {
        class: "icon-btn msg__action",
        attrs: { type: "button", "aria-label": speaking ? "Остановить озвучивание" : "Озвучить", "data-tip": speaking ? "Остановить" : "Озвучить", "aria-pressed": String(speaking) },
        on: {
          click: () => {
            if (speakingId === next.id) {
              call("tts_stop").catch(toastError);
            } else {
              speak(chatId, next);
            }
          },
        },
      }, icon(speaking ? "square" : "volume-2"));
      const regenerateButton = actionButton("Ответить заново", "refresh-cw", () => {
        void regenerate(chatId, next.id);
      });
      const save = actionButton("Сохранить как аудио", "download", () => {
        call<string | null>("tts_save_audio", { chatId, messageId: next.id })
          .then((path) => {
            if (path) {
              toast("Аудиофайл сохранён.", "success");
            }
          })
          .catch(toastError);
      });
      const usage = next.usage && (next.usage.inputTokens || next.usage.outputTokens)
        ? h(
            "span",
            { class: "msg__meta" },
            String(next.usage.inputTokens),
            icon("arrow-right"),
            h("span", { text: `${next.usage.outputTokens} токенов` }),
          )
        : null;
      const meta = h(
        "div",
        { class: "msg__meta-group" },
        usage,
        usage && next.spoken ? h("span", { class: "msg__meta", text: "·" }) : null,
        next.spoken ? h("span", { class: "msg__meta", text: "озвучено" }) : null,
      );
      entry.foot = h(
        "div",
        { class: "msg__foot" },
        meta.childElementCount > 0 ? meta : null,
        h("div", { class: "msg__actions" }, copy, voice, latest && !stopped ? regenerateButton : null, save),
      );
      entry.root.append(entry.foot);
    }
  };

  let stick = true;
  const nearBottom = () => {
    const distance = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
    return distance < 96;
  };
  scroller.addEventListener("scroll", () => {
    stick = nearBottom();
  });

  let lastChatId: string | null = null;
  let painted: Paint = { lastAssistantId: null, speakingId: null };

  const render = () => {
    const state = store.get();
    const chat = state.chat;
    const settings = state.settings;
    caption.textContent = settings?.llm.model ? `Модель: ${settings.llm.model}` : "Модель не выбрана";

    const paintOf: Paint = {
      lastAssistantId: chat?.messages.at(-1)?.role === "assistant" ? chat.messages.at(-1)!.id : null,
      speakingId,
    };

    if (!chat) {
      for (const entry of entries.values()) {
        entry.root.remove();
      }
      entries.clear();
      welcome.hidden = true;
      noChat.hidden = false;
      titleButton.textContent = "heards";
      titleButton.disabled = true;
      scroller.classList.add("is-empty");
      return;
    }
    noChat.hidden = true;
    scroller.classList.remove("is-empty");
    titleButton.disabled = false;
    titleButton.textContent = chat.title;

    // Другой чат: прежние сообщения убираются целиком.
    if (chat.id !== lastChatId) {
      lastChatId = chat.id;
      for (const entry of entries.values()) {
        entry.root.remove();
      }
      entries.clear();
      stick = true;
    }

    const empty = chat.messages.length === 0;
    welcome.hidden = !empty;
    renderChecklist(checklist, empty);
    if (empty) {
      for (const entry of entries.values()) {
        entry.root.remove();
      }
      entries.clear();
      return;
    }

    const present = new Set(chat.messages.map((message) => message.id));
    for (const [id, entry] of entries) {
      if (!present.has(id)) {
        entry.root.remove();
        entries.delete(id);
      }
    }
    let changed = false;
    let previous: HTMLElement = noChat;
    for (const message of chat.messages) {
      let entry = entries.get(message.id);
      if (!entry || entry.message.role !== message.role) {
        entry?.root.remove();
        entry = {
          message: BLANK,
          root: h("article", { class: `msg msg--${message.role}`, dataset: { id: message.id } }),
          body: null,
          reasoning: null,
          tools: null,
          toolsKey: "",
          touched: false,
          note: null,
          foot: null,
          footKey: "",
        };
        entries.set(message.id, entry);
        changed = true;
      }
      const actionsChanged = (message.id === painted.lastAssistantId) !== (message.id === paintOf.lastAssistantId)
        || (message.id === painted.speakingId) !== (message.id === paintOf.speakingId);
      if (entry.message !== message || actionsChanged) {
        changed ||= entry.message !== message;
        paint(entry, message, paintOf);
      }
      // Перемещение существующего узла пересоздаёт его стеклянные панели.
      if (previous.nextElementSibling !== entry.root) {
        previous.after(entry.root);
      }
      previous = entry.root;
    }
    painted = paintOf;
    if (stick && changed) {
      scroller.scrollTop = scroller.scrollHeight;
    }
  };

  const schedule = frameThrottle();
  const scheduleRender = () => schedule(render);
  store.watch((state) => state.chat, scheduleRender);
  store.watch((state) => state.settings?.llm.model ?? "", scheduleRender);
  const updateChecklist = () => {
    if (store.get().chat?.messages.length === 0) {
      scheduleRender();
    }
  };
  store.watch((state) => state.sttModels, updateChecklist);
  store.watch((state) => state.settings?.llm.providers.length, updateChecklist);
  store.watch((state) => state.settings?.tts.enabled, updateChecklist);
  store.watch((state) => state.settings?.tts.voiceId, updateChecklist);
  store.watch((state) => state.secrets.fish?.present, updateChecklist);
  store.watch(
    (state) => state.voice.state,
    (voice) => {
      if (voice !== "speaking" && speakingId) {
        speakingId = null;
        scheduleRender();
      }
    },
  );
  render();

  return element;
}

/** Что ещё стоит настроить, чтобы всё работало; пусто — всё готово. */
function renderChecklist(list: HTMLElement, visible: boolean): void {
  if (!visible) {
    return;
  }
  const state = store.get();
  const settings = state.settings;
  if (!settings) {
    return;
  }
  const steps: Array<{ text: string; section: "model" | "speech" | "tts" }> = [];
  if (!settings.llm.model || settings.llm.providers.length === 0) {
    steps.push({ text: "Выбрать модель и подключить провайдера", section: "model" });
  }
  if (!state.sttModels.some((model) => model.installed)) {
    steps.push({ text: "Скачать распознавание речи для голосового ввода", section: "speech" });
  }
  if (settings.tts.enabled && !state.secrets.fish?.present) {
    steps.push({ text: "Добавить ключ Fish Audio, чтобы озвучивать ответы", section: "tts" });
  }
  if (settings.tts.enabled && !settings.tts.voiceId) {
    steps.push({ text: "Выбрать голос", section: "tts" });
  }
  list.replaceChildren(
    ...steps.map((step) =>
      h(
        "li",
        { class: "setup__item" },
        h(
          "button",
          {
            class: "setup__link",
            attrs: { type: "button" },
            on: {
              click: () => openSettings(step.section),
            },
          },
          icon("arrow-right"),
          h("span", { text: step.text }),
        ),
      ),
    ),
  );
  list.hidden = steps.length === 0;
}
