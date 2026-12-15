/** Действия пользователя: навигация, чаты, модели. Состояние меняют только
 * через хранилище; ошибки показывают уведомлением и не ломают интерфейс. */

import { confirmDialog, promptText } from "../ui/dialog";
import { toast, toastError } from "../ui/toast";
import { call, errorText } from "./ipc";
import { settings } from "./settingsDraft";
import { applyRename, applySent, mergeParked, park, resetChats, store, type SettingsSection } from "./store";
import type { Chat, ChatSummary, DeviceInfo, Message, ModelStatus, WakeStatus } from "./types";

interface SentTurn {
  user: Message;
  assistant: Message;
}

export type ModelKind = "stt" | "wake";

const CANCELLED = "отменена";

/* ---- Навигация ---- */

let navigation = 0;

/** Открывает чат. При нескольких быстрых щелчках побеждает последний. */
export async function openChat(chatId: string | null): Promise<void> {
  const ticket = ++navigation;
  if (store.get().chat?.id === chatId) {
    store.patch({ view: { name: "chat" } });
    return;
  }
  let chat: Chat | null = null;
  if (chatId) {
    try {
      chat = await call<Chat>("chat_get", { chatId });
    } catch (error) {
      if (ticket === navigation) {
        toastError(error);
      }
      return;
    }
  }
  if (ticket !== navigation) {
    return;
  }
  // Ответ, который модель пишет в прежнем чате, продолжаем собирать в стороне.
  park(store.get().chat);
  store.patch({ chat: chat && mergeParked(chat), view: { name: "chat" } });
  settings.setActiveChat(chat?.id ?? null);
  try {
    await call("chat_set_active", { chatId: chat?.id ?? null });
  } catch (error) {
    toastError(error);
  }
}

export function openSettings(section: SettingsSection = "model"): void {
  store.patch({ view: { name: "settings", section } });
}

/** Уходит из настроек, сохранив то, что пользователь успел поменять. */
export async function closeSettings(): Promise<void> {
  await settings.flush();
  store.patch({ view: { name: "chat" } });
}

/* ---- Чаты ---- */

let chatsRefreshQueued = false;

/** Обновляет список чатов: заголовки, превью, порядок. */
export async function refreshChats(): Promise<void> {
  if (chatsRefreshQueued) {
    return;
  }
  chatsRefreshQueued = true;
  try {
    store.patch({ chats: await call<ChatSummary[]>("chats_list") });
  } catch {
    // Список обновится при следующем событии.
  } finally {
    chatsRefreshQueued = false;
  }
}

/** Новый чат. Если текущий ещё пустой, лишний не создаётся. */
export async function createChat(onCreated?: (id: string) => void): Promise<string | null> {
  const ticket = ++navigation;
  const current = store.get().chat;
  if (current && current.messages.length === 0) {
    store.patch({ view: { name: "chat" } });
    document.querySelector<HTMLTextAreaElement>(".composer textarea")?.focus();
    return current.id;
  }
  try {
    const chat = await call<Chat>("chat_create");
    if (ticket !== navigation || current?.id !== store.get().chat?.id) {
      return null;
    }
    park(store.get().chat);
    onCreated?.(chat.id);
    store.patch({ chat, view: { name: "chat" } });
    settings.setActiveChat(chat.id);
    // Голосовой конвейер должен сразу знать, куда отправлять следующую фразу.
    void call("chat_set_active", { chatId: chat.id }).catch(toastError);
    void refreshChats();
    return chat.id;
  } catch (error) {
    toastError(error);
    return null;
  }
}

export async function renameChat(chatId: string): Promise<void> {
  const state = store.get();
  const current = state.chats.find((summary) => summary.id === chatId)?.title ?? state.chat?.title ?? "";
  const title = await promptText({ title: "Переименовать чат", label: "Название", value: current, confirmLabel: "Сохранить", maxLength: 80 });
  if (title === null || title === current) {
    return;
  }
  try {
    const summary = await call<ChatSummary>("chat_rename", { chatId, title });
    applyRename(chatId, summary.title);
  } catch (error) {
    toastError(error);
  }
}

export async function deleteChat(chatId: string): Promise<void> {
  const state = store.get();
  const title = state.chats.find((summary) => summary.id === chatId)?.title ?? state.chat?.title ?? "этот чат";
  const confirmed = await confirmDialog({
    title: "Удалить чат?",
    message: `«${title}» будет удалён вместе со всей перепиской. Это нельзя отменить.`,
    confirmLabel: "Удалить чат",
  });
  if (!confirmed) {
    return;
  }
  try {
    const chats = await call<ChatSummary[]>("chat_delete", { chatId });
    store.patch({ chats });
    if (store.get().chat?.id === chatId) {
      await openChat(chats[0]?.id ?? null);
    }
  } catch (error) {
    toastError(error);
  }
}

/** Удаляет все разговоры с диска — навсегда. */
export async function clearAllChats(): Promise<void> {
  const confirmed = await confirmDialog({
    title: "Удалить все чаты?",
    message: "Вся переписка во всех чатах будет удалена с диска. Это нельзя отменить.",
    confirmLabel: "Удалить все",
  });
  if (!confirmed) {
    return;
  }
  try {
    await call<ChatSummary[]>("chats_clear");
    resetChats();
    settings.setActiveChat(null);
    await call("chat_set_active", { chatId: null });
    toast("Все чаты удалены.", "info");
  } catch (error) {
    toastError(error);
  }
}

/** Отправляет сообщение. `false` — не ушло, текст нужно оставить в поле. */
export async function sendMessage(content: string, speak: boolean, onCreated?: (id: string) => void): Promise<boolean> {
  const text = content.trim();
  if (!text) {
    return false;
  }
  // После долгой паузы следующий вопрос начинает новый разговор.
  // Пока включён Toggle, разговор не прерывается и новый чат не создаётся.
  const idleSeconds = store.get().settings?.chats?.newChatAfterSeconds ?? 0;
  const current = store.get().chat;
  const toggleOn = store.get().voice.toggle;
  const active = current?.messages.some((message) => message.role === "assistant" && message.status === "pending") ?? false;
  const lastAt = Math.max(current?.updatedAt || 0, current?.messages.at(-1)?.createdAt || 0);
  const idle = current && idleSeconds > 0 && current.messages.length > 0 && !active && !toggleOn && Date.now() - lastAt >= idleSeconds * 1_000;
  const chatId = !current || idle ? await createChat(onCreated) : current.id;
  if (!chatId || store.get().chat?.id !== chatId) {
    return false;
  }
  try {
    const sent = await call<SentTurn>("chat_send", { chatId, content: text, speak });
    applySent(chatId, sent.user, sent.assistant);
    // Состояние «модель пишет» ставит только событие chat/status. Раньше здесь
    // оно ставилось ещё раз, и если ответ успевал закончиться до возврата
    // команды, кнопка «Остановить» навсегда залипала на уже мёртвом ответе.
    void refreshChats();
    return true;
  } catch (error) {
    toastError(error);
    return false;
  }
}

/** Заново отвечает на последний вопрос, заменяя прежний ответ. */
export async function regenerate(chatId: string, messageId: string): Promise<void> {
  try {
    const assistant = await call<Message>("chat_regenerate", { chatId, messageId });
    store.patch((state) => {
      if (state.chat?.id !== chatId) {
        return {};
      }
      const messages = [...state.chat.messages];
      const index = messages.findIndex((message) => message.id === messageId);
      if (index === -1) {
        return {};
      }
      // Первые фрагменты нового ответа могут прийти раньше результата команды.
      if (messages[index + 1]?.id === assistant.id) {
        messages.splice(index, 1);
      } else if (index === messages.length - 1) {
        messages[index] = assistant;
      } else {
        return {};
      }
      return { chat: { ...state.chat, messages } };
    });
  } catch (error) {
    toastError(error);
  }
}

export function stopGeneration(chatId: string): void {
  // Сразу убираем кнопку и помечаем ответ остановленным локально: команда
  // может опоздать, а зависший «Остановить» выглядит как поломка.
  store.patch((state) => {
    const stopped = new Set(state.streaming);
    stopped.delete(chatId);
    const chat = state.chat?.id === chatId
      ? {
          ...state.chat,
          messages: state.chat.messages.map((message) =>
            message.role === "assistant" && message.status === "pending"
              ? { ...message, status: "cancelled" as const }
              : message,
          ),
        }
      : state.chat;
    return { streaming: stopped, chat };
  });
  call("chat_stop", { chatId }).catch(toastError);
}

/* ---- Голос ---- */

/** Одно нажатие микрофона: начать запись, закончить, отменить или остановить озвучивание. */
export function pressVoice(): void {
  const state = store.get();
  if (state.voice.state === "listening") {
    call("voice_stop").catch(toastError);
    return;
  }
  if (state.voice.state === "thinking") {
    call("voice_cancel").catch(toastError);
    return;
  }
  if (state.voice.state === "speaking") {
    call("tts_stop").catch(toastError);
    return;
  }
  const engine = state.settings?.stt.engine;
  if (!state.sttModels.some((model) => model.id === engine && model.installed)) {
    toast("Сначала скачайте модель распознавания речи — она работает прямо на этом компьютере.", "info", 7000);
    openSettings("speech");
    return;
  }
  // Кнопкой записывают для правки: текст попадает в поле, а отправляет пользователь сам.
  call("voice_start", { forceSend: false }).catch(toastError);
}

/* ---- Модели ---- */

export async function refreshModels(): Promise<boolean> {
  try {
    const [sttModels, wakeModels] = await Promise.all([call<ModelStatus[]>("stt_models"), call<WakeStatus[]>("wakeword_models")]);
    store.patch({ sttModels, wakeModels });
    return true;
  } catch (error) {
    toastError(error);
    return false;
  }
}

export async function refreshDevices(): Promise<DeviceInfo[]> {
  const devices = await call<{ inputs: DeviceInfo[]; outputs: DeviceInfo[] }>("audio_devices");
  store.patch({ devices });
  return devices.outputs;
}

function setDownload(id: string, received: number, total: number | null, finished: boolean): void {
  store.patch((state) => ({ downloads: { ...state.downloads, [id]: { received, total, finished } } }));
}

export function clearDownload(id: string): void {
  store.patch((state) => {
    const downloads = { ...state.downloads };
    delete downloads[id];
    return { downloads };
  });
}

function modelTitle(kind: ModelKind, id: string): string {
  const state = store.get();
  return (kind === "stt" ? state.sttModels : state.wakeModels).find((model) => model.id === id)?.name ?? "Модель";
}

/** Скачивает модель распознавания или wake word и обновляет список. */
export async function installModel(kind: ModelKind, id: string): Promise<void> {
  const state = store.get();
  const bytes = (kind === "stt" ? state.sttModels : state.wakeModels).find((model) => model.id === id)?.bytes;
  setDownload(id, 0, bytes || null, false);
  let installed = false;
  try {
    await call(kind === "stt" ? "stt_install" : "wakeword_install", { id });
    installed = true;
    if (kind === "wake" && !settings.get().voice.wakeWordModel) {
      settings.change((draft) => {
        draft.voice.wakeWordModel = id;
      });
    }
    toast(`${modelTitle(kind, id)} установлена`, "success");
  } catch (error) {
    if (!errorText(error).includes(CANCELLED)) {
      toastError(error);
    }
  } finally {
    clearDownload(id);
    const refreshed = await refreshModels();
    if (installed && refreshed && kind === "stt") {
      ensureModelSelection("stt");
    }
  }
}

export function cancelInstall(kind: ModelKind): void {
  call(kind === "stt" ? "stt_cancel_install" : "wakeword_cancel_install").catch(toastError);
}

/** Удаляет модель. Если она была выбрана, выбор уходит на другую установленную. */
export async function removeModel(kind: ModelKind, id: string): Promise<void> {
  const title = modelTitle(kind, id);
  const confirmed = await confirmDialog({
    title: kind === "stt" ? "Удалить модель распознавания?" : "Удалить модель wake word?",
    message: `«${title}» будет удалена с диска. При необходимости её можно скачать снова.`,
    confirmLabel: "Удалить модель",
  });
  if (!confirmed) {
    return;
  }
  try {
    if (kind === "stt") {
      const sttModels = await call<ModelStatus[]>("stt_remove", { id });
      store.patch({ sttModels });
    } else {
      const wakeModels = await call<WakeStatus[]>("wakeword_remove", { id });
      store.patch({ wakeModels });
    }
    ensureModelSelection(kind);
  } catch (error) {
    toastError(error);
  }
}

/** Выбранная модель должна существовать: иначе голосовой ввод молча не работает. */
export function ensureModelSelection(kind: ModelKind): void {
  const state = store.get();
  if (kind === "stt") {
    const installed = state.sttModels.filter((model) => model.installed);
    if (installed.length > 0 && !installed.some((model) => model.id === state.settings?.stt.engine)) {
      settings.change((draft) => {
        draft.stt.engine = installed[0].id;
      });
    }
    return;
  }
  const selected = state.settings?.voice.wakeWordModel;
  if (selected && !state.wakeModels.some((model) => model.id === selected && model.installed)) {
    const next = state.wakeModels.find((model) => model.installed && model.id !== "custom") ?? state.wakeModels.find((model) => model.installed);
    settings.change((draft) => {
      draft.voice.wakeWordModel = next?.id ?? "";
    });
  }
}
