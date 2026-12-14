/** Состояние приложения и переходы по событиям Rust-стороны. */

import type {
  Chat,
  ChatSummary,
  DeviceInfo,
  Message,
  ModelStatus,
  SecretStatus,
  Settings,
  ToolTrace,
  VoiceState,
  WakeStatus,
  WordTiming,
  WrapperSummary,
} from "./types";

export type SettingsSection = "model" | "speech" | "tts" | "voice" | "agent" | "appearance";

export interface SpokenSegment {
  index: number;
  text: string;
  words: WordTiming[];
  current: number;
}

export interface Download {
  received: number;
  total: number | null;
  finished: boolean;
}

export interface VoiceUi {
  state: VoiceState;
  /** Запись начата кнопкой, а не по wake word. */
  manual: boolean;
  level: number;
  partial: string;
  segment: SpokenSegment | null;
  probing: boolean;
  score: number;
  /** Идёт запись демо микрофона или её прослушивание. */
  micTesting: boolean;
}

export interface AppState {
  ready: boolean;
  settings: Settings | null;
  secrets: Record<string, SecretStatus>;
  chats: ChatSummary[];
  /** Открытый чат с сообщениями. */
  chat: Chat | null;
  sttModels: ModelStatus[];
  wakeModels: WakeStatus[];
  devices: { inputs: DeviceInfo[]; outputs: DeviceInfo[] };
  outputAvailable: boolean;
  sttDefaultThreads: number;
  firstRun: boolean;
  wrapper: WrapperSummary;
  view: { name: "chat" } | { name: "settings"; section: SettingsSection };
  voice: VoiceUi;
  downloads: Record<string, Download>;
  /** Чаты, в которых сейчас модель пишет ответ. */
  streaming: ReadonlySet<string>;
  /** Фраза, которую голосовой ввод просит вставить в поле ввода. */
  compose: { text: string; seq: number } | null;
  /** Растёт, когда сохранённые настройки вернулись приведёнными к пределам. */
  settingsSync: number;
  /** Озвучивать ответы модели голосом (кнопка в шапке чата). */
  replyVoice: boolean;
}

type Selector<T> = (state: AppState) => T;

interface Subscription {
  select: Selector<unknown>;
  listener: (value: unknown) => void;
  last: unknown;
}

const initialVoice = (): VoiceUi => ({ state: "idle", manual: false, level: 0, partial: "", segment: null, probing: false, score: 0, micTesting: false });

const initialState = (): AppState => ({
  ready: false,
  settings: null,
  secrets: {},
  chats: [],
  chat: null,
  sttModels: [],
  wakeModels: [],
  devices: { inputs: [], outputs: [] },
  outputAvailable: false,
  sttDefaultThreads: 4,
  firstRun: false,
  wrapper: { settings: false, key: false },
  view: { name: "chat" },
  voice: initialVoice(),
  downloads: {},
  streaming: new Set(),
  compose: null,
  settingsSync: 0,
  replyVoice: false,
});

class Store {
  private state: AppState = initialState();
  private subscriptions: Subscription[] = [];

  get(): AppState {
    return this.state;
  }

  set(next: AppState): void {
    this.state = next;
    for (const subscription of this.subscriptions) {
      const value = subscription.select(next);
      if (!Object.is(value, subscription.last)) {
        subscription.last = value;
        subscription.listener(value);
      }
    }
  }

  patch(change: Partial<AppState> | ((state: AppState) => Partial<AppState>)): void {
    const partial = typeof change === "function" ? change(this.state) : change;
    this.set({ ...this.state, ...partial });
  }

  /** Вызывает `listener` сразу и затем при каждом изменении выбранного значения. */
  watch<T>(select: Selector<T>, listener: (value: T) => void): () => void {
    const subscription: Subscription = {
      select: select as Selector<unknown>,
      listener: listener as (value: unknown) => void,
      last: select(this.state),
    };
    listener(subscription.last as T);
    this.subscriptions.push(subscription);
    return () => {
      this.subscriptions = this.subscriptions.filter((item) => item !== subscription);
    };
  }
}

export const store = new Store();

/* ---- Сообщения ---- */

/** Чаты, свёрнутые во время ответа модели: их поток не должен потеряться. */
const parked = new Map<string, Chat>();

const pendingAssistant = (id: string): Message => ({
  id,
  role: "assistant",
  content: "",
  reasoning: "",
  status: "pending",
  error: null,
  usage: null,
  source: "text",
  spoken: false,
  tools: [],
  createdAt: Date.now(),
});

function updateMessage(chat: Chat, messageId: string, update: (message: Message) => Message): Chat {
  let changed = false;
  const messages = chat.messages.map((message) => {
    if (message.id !== messageId) {
      return message;
    }
    changed = true;
    return update(message);
  });
  return changed ? { ...chat, messages } : chat;
}

/** Заготовка чата для потока, который пришёл раньше, чем чат открыт или попал в список. */
const stubChat = (chatId: string): Chat => {
  const summary = store.get().chats.find((item) => item.id === chatId);
  const at = summary?.updatedAt ?? Date.now();
  return { id: chatId, title: summary?.title ?? "", createdAt: at, updatedAt: at, model: "", messages: [] };
};

/** Меняет сообщение открытого чата или свёрнутого (создавая заготовку через `seed`). */
function touch(chatId: string, update: (chat: Chat) => Chat, seed?: () => Chat | null): void {
  const state = store.get();
  if (state.chat?.id === chatId) {
    store.patch({ chat: update(state.chat) });
    return;
  }
  const chat = parked.get(chatId) ?? seed?.() ?? null;
  if (!chat) {
    return;
  }
  parked.set(chatId, update(chat));
}

export interface Delta {
  chatId: string;
  messageId: string;
  delta?: string;
  reasoningDelta?: string;
}

export interface Status {
  chatId: string;
  messageId?: string;
  status: "streaming" | "done" | "error" | "cancelled";
  error?: string | null;
  content?: string;
  reasoning?: string;
  usage?: { inputTokens: number; outputTokens: number } | null;
  updatedAt?: number;
  source?: string;
  tools?: ToolTrace[];
}

/** Чат уходит со сцены: если в нём модель пишет ответ, запоминаем его,
 * чтобы поток не потерялся, пока открыт другой чат. */
export function park(chat: Chat | null): void {
  if (chat && store.get().streaming.has(chat.id)) {
    parked.set(chat.id, chat);
  }
}

export function parkOpenChat(): void {
  park(store.get().chat);
  store.patch({ chat: null });
}

/** Вливает в только что открытый чат сообщения, накопленные пока он был свёрнут. */
export function mergeParked(chat: Chat): Chat {
  const saved = parked.get(chat.id);
  if (!saved) {
    return chat;
  }
  parked.delete(chat.id);
  let messages = chat.messages.map((message) => {
    const streamed = saved.messages.find((item) => item.id === message.id);
    // Идущий ответ ещё не записан на диск — берём то, что успело прийти потоком.
    return streamed && message.status === "pending" ? { ...streamed } : message;
  });
  for (const message of saved.messages) {
    if (!messages.some((item) => item.id === message.id)) {
      messages = [...messages, message];
    }
  }
  return { ...chat, messages };
}

export function applyDelta(delta: Delta): void {
  const text = delta.delta ?? delta.reasoningDelta ?? "";
  if (!text) {
    return;
  }
  const seed = (): Chat | null => {
    const stub = stubChat(delta.chatId);
    return stub ? { ...stub, messages: [pendingAssistant(delta.messageId)] } : null;
  };
  touch(
    delta.chatId,
    (chat) =>
      updateMessage(chat, delta.messageId, (message) =>
        delta.delta !== undefined ? { ...message, content: message.content + text } : { ...message, reasoning: message.reasoning + text },
      ),
    seed,
  );
}

export function applyStatus(status: Status): void {
  const messageId = status.messageId;
  if (status.status === "streaming") {
    if (messageId) {
      const seed = (): Chat | null => {
        const stub = stubChat(status.chatId);
        return stub ? { ...stub, messages: [pendingAssistant(messageId)] } : null;
      };
      touch(status.chatId, (chat) => (chat.messages.some((message) => message.id === messageId) ? chat : { ...chat, messages: [...chat.messages, pendingAssistant(messageId)] }), seed);
    }
    store.patch((state) => ({ streaming: new Set(state.streaming).add(status.chatId) }));
    return;
  }

  if (messageId) {
    const at = status.updatedAt;
    touch(
      status.chatId,
      (chat) => ({
        ...(at === undefined ? chat : { ...chat, updatedAt: at }),
        messages: updateMessage(chat, messageId, (message) => ({
          ...message,
          status: status.status === "streaming" ? message.status : status.status,
          error: status.error ?? null,
          content: status.content ?? message.content,
          reasoning: status.reasoning ?? message.reasoning,
          tools: status.tools ?? message.tools,
          usage: status.usage ?? null,
        })).messages,
      }),
    );
  }
  const streaming = new Set(store.get().streaming);
  if (streaming.delete(status.chatId)) {
    store.patch({ streaming });
  }
}

/** Шаги агента в сообщении: список заменяется целиком, как его прислал бэкенд. */
export function applyTools(chatId: string, messageId: string, tools: ToolTrace[]): void {
  const seed = (): Chat | null => {
    const stub = stubChat(chatId);
    return stub ? { ...stub, messages: [pendingAssistant(messageId)] } : null;
  };
  touch(
    chatId,
    (chat) => ({
      ...chat,
      messages: updateMessage(chat, messageId, (message) => ({ ...message, tools })).messages,
    }),
    seed,
  );
}

/** Сообщения только что отправленного вопроса: запись пользователя и заготовка ответа. */
export function applySent(chatId: string, user: Message | null, assistant: Message | null): void {
  const seed = (): Chat | null => stubChat(chatId);
  touch(chatId, (chat) => {
    let messages = chat.messages;
    // Поток модели может прийти раньше ответа команды: тогда вопрос встаёт
    // перед уже созданным ответом, а не после него.
    if (user && !messages.some((item) => item.id === user.id)) {
      const at = assistant ? messages.findIndex((item) => item.id === assistant.id) : -1;
      messages = at < 0 ? [...messages, user] : [...messages.slice(0, at), user, ...messages.slice(at)];
    }
    if (assistant && !messages.some((item) => item.id === assistant.id)) {
      messages = [...messages, assistant];
    }
    // Пауза до нового чата считается от последнего сообщения, а не от открытия.
    const at = Date.now();
    return messages === chat.messages ? { ...chat, updatedAt: at } : { ...chat, updatedAt: at, messages };
  }, seed);
}

/** Стирает все чаты из интерфейса после команды `chats_clear`. */
export function resetChats(): void {
  parked.clear();
  store.patch({ chats: [], chat: null, streaming: new Set() });
}

export function applyRename(chatId: string, title: string): void {
  store.patch((state) => ({
    chats: state.chats.map((summary) => (summary.id === chatId ? { ...summary, title } : summary)),
    chat: state.chat?.id === chatId ? { ...state.chat, title } : state.chat,
  }));
}
