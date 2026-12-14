/** Отражение типов Rust-стороны (serde с camelCase). */

export type Theme = "system" | "light" | "dark";
export type Protocol = "openai" | "anthropic" | "gemini";

export interface CustomHeader {
  key: string;
  value: string;
}

export interface Provider {
  id: string;
  name: string;
  protocol: Protocol;
  baseUrl: string;
  models: string[];
  customHeaders: CustomHeader[];
  verifyTLS: boolean;
}

export interface LlmSettings {
  providers: Provider[];
  activeProvider: string;
  model: string;
  systemPrompt: string;
  temperature: number | null;
  topP: number | null;
  maxTokens: number | null;
  contextMessages: number;
  reasoningEffort: string | null;
  stream: boolean;
  autoTitles: boolean;
}

export interface SttSettings {
  engine: string;
  language: string;
  threads: number;
}

export interface TtsSettings {
  enabled: boolean;
  baseUrl: string;
  model: string;
  voiceId: string;
  voiceTitle: string;
  voiceCoverImage: string;
  format: string;
  latency: string;
  instructions: string;
  temperature: number;
  topP: number;
  models: string[];
  defaultModel: string;
}

export interface VoiceSettings {
  wakeWordEnabled: boolean;
  wakeWordModel: string;
  wakeWordThreshold: number;
  autoSend: boolean;
  silenceMs: number;
  inputDevice: string;
  outputDevice: string;
  volume: number;
  bargeIn: boolean;
  sounds: boolean;
  noiseSuppression: boolean;
  autoGain: boolean;
  karaoke: boolean;
  /** Глобальное сочетание для записи по удержанию; пусто — выключено. */
  pushToTalk: string;
}

export interface ChatsSettings {
  /** Секунды простоя, после которых следующее сообщение начнёт новый чат; 0 — никогда. */
  newChatAfterSeconds: number;
}

export type SafetyLevel = "strict" | "confirm" | "off";

export interface AgentSettings {
  /** Модель может вызывать инструменты: приложения, сайты, файлы, таймеры, терминал. */
  enabled: boolean;
  /** Разрешить команды в терминале. */
  terminal: boolean;
  /** Насколько строго спрашивать перед опасными действиями. */
  safety: SafetyLevel;
}

export interface SearchSettings {
  /** SearXNG/RustXNG JSON API; пусто — прямой запасной поиск. */
  rustxngUrl: string;
}

export interface MascotSettings {
  /** Анимированный ассистент на рабочем столе. */
  enabled: boolean;
  /** Сторона окна маскота в пикселях. */
  size: number;
}

export interface StartupSettings {
  /** Регистрировать приложение в автозапуске Windows. */
  autostart: boolean;
}

export interface Settings {
  theme: Theme;
  activeChatId: string | null;
  sidebarCollapsed: boolean;
  /** Ширина развёрнутой панели чатов в пикселях. */
  sidebarWidth: number;
  llm: LlmSettings;
  stt: SttSettings;
  tts: TtsSettings;
  voice: VoiceSettings;
  chats: ChatsSettings;
  agent: AgentSettings;
  search: SearchSettings;
  mascot: MascotSettings;
  startup: StartupSettings;
}

export interface SecretStatus {
  present: boolean;
  persisted: boolean;
}

export interface TokenUsage {
  inputTokens: number;
  outputTokens: number;
}

export type MessageStatus = "pending" | "done" | "error" | "cancelled";

export interface ToolTrace {
  id: string;
  name: string;
  title: string;
  status: "running" | "ok" | "error" | "blocked";
  summary: string;
  /** Файл, созданный инструментом; пусто, если артефакта нет. */
  path: string;
}

export interface Message {
  id: string;
  role: "user" | "assistant";
  content: string;
  reasoning: string;
  status: MessageStatus;
  error: string | null;
  usage: TokenUsage | null;
  source: "text" | "voice";
  spoken: boolean;
  tools: ToolTrace[];
  createdAt: number;
}

export interface Chat {
  id: string;
  title: string;
  createdAt: number;
  updatedAt: number;
  model: string;
  messages: Message[];
}

export interface ChatSummary {
  id: string;
  title: string;
  updatedAt: number;
  messageCount: number;
  preview: string;
}

export interface ModelStatus {
  id: string;
  name: string;
  description: string;
  languages: string[];
  languageCodes: string[];
  bytes: number;
  installed: boolean;
  loaded: boolean;
}

export interface WakeStatus {
  id: string;
  name: string;
  phrase: string;
  bytes: number;
  installed: boolean;
  loaded: boolean;
}

export interface DeviceInfo {
  id: string;
  name: string;
  default: boolean;
}

export interface Snapshot {
  settings: Settings;
  secrets: Record<string, SecretStatus>;
  chats: ChatSummary[];
  sttModels: ModelStatus[];
  wakeModels: WakeStatus[];
  devices: { inputs: DeviceInfo[]; outputs: DeviceInfo[] };
  outputAvailable: boolean;
  sttDefaultThreads: number;
}

export interface VoiceSample {
  title: string;
  text: string;
  audioUrl: string;
}

export interface Voice {
  id: string;
  title: string;
  description: string;
  coverImage: string;
  languages: string[];
  tags: string[];
  taskCount: number;
  state: string;
  samples: VoiceSample[];
  authorId: string;
  authorName: string;
  source: string;
  licensed: boolean;
}

export interface VoicePage {
  items: Voice[];
  total: number;
  hasMore: boolean;
}

export interface VoiceFilter {
  scope: string;
  query: string;
  page: number;
  pageSize: number;
  languages: string[];
  tags: string[];
  sources: string[];
}

export interface ModelCatalog {
  models: { id: string }[];
  defaultModel: string;
}

export type VoiceState = "idle" | "listening" | "thinking" | "speaking";

export interface WordTiming {
  text: string;
  start: number;
  end: number;
}
