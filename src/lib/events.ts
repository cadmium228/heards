/** События Rust-стороны → хранилище, уведомления и объявления для скринридера. */

import { h } from "./dom";
import { toast, toastError } from "../ui/toast";
import { confirmDialog } from "../ui/dialog";
import { openChat, refreshChats } from "./actions";
import { call } from "./ipc";
import { applyDelta, applyRename, applySent, applyStatus, applyTools, store, type Delta, type Status } from "./store";
import type { Message, ToolTrace, VoiceState, WordTiming } from "./types";

export interface AppEvent {
  event: string;
  data: unknown;
}

type Payload = Record<string, unknown>;

function announce(text: string): void {
  const region = document.getElementById("announcer");
  if (region) {
    region.textContent = text;
  }
}

const VOICE_ANNOUNCEMENT: Record<VoiceState, string> = {
  idle: "",
  listening: "Слушаю",
  thinking: "Модель думает",
  speaking: "Говорю",
};

/** Диалоги подтверждения не должны наслаиваться друг на друга. */
let confirmChain: Promise<void> = Promise.resolve();

function askAgentConfirmation(payload: Payload): void {
  const id = typeof payload.id === "string" ? payload.id : "";
  if (!id) {
    return;
  }
  const command = String(payload.command ?? "");
  const reason = String(payload.reason ?? "");
  confirmChain = confirmChain.then(async () => {
    const approved = await confirmDialog({
      title: "Агент просит разрешение",
      message: `${command}\n\nПочему спрашиваю: ${reason}`,
      confirmLabel: "Выполнить",
    });
    await call("agent_confirm", { id, approved });
  }).catch(() => {
    // Диалог закрыт или окно уже неактивно — команда останется невыполненной.
  });
}

interface AlarmInfo {
  id: string;
  label: string;
  kind: string;
}

/** Полоса сработавшего таймера живёт, пока звонок не остановят. */
let alarmBar: HTMLElement | null = null;
let alarmText: HTMLElement | null = null;

function renderAlarmBar(alarms: AlarmInfo[]): void {
  if (alarms.length === 0) {
    alarmBar?.remove();
    alarmBar = null;
    alarmText = null;
    return;
  }
  const first = alarms[0];
  const label = first.label?.trim() || (first.kind === "reminder" ? "Напоминание" : "Таймер");
  const text = alarms.length > 1 ? `${label} и ещё ${alarms.length - 1}` : label;
  if (!alarmBar) {
    alarmText = h("span", { class: "alarm-bar__text" });
    const stop = h(
      "button",
      {
        class: "btn btn--secondary btn--sm",
        attrs: { type: "button" },
        on: {
          click: () => call("dismiss_alarm", { id: null }).catch(toastError),
        },
      },
      h("span", { class: "btn-label", text: "Остановить" }),
    );
    alarmBar = h(
      "div",
      { class: "alarm-bar", attrs: { role: "alert", "aria-live": "assertive" } },
      h("span", { class: "alarm-bar__title", text: "Время вышло" }),
      alarmText,
      stop,
    );
    document.body.append(alarmBar);
  }
  if (alarmText) {
    alarmText.textContent = text;
  }
}

function setVoiceState(state: VoiceState, manual: boolean | undefined): void {
  const voice = store.get().voice;
  store.patch({ voice: { ...voice, state, manual: manual ?? voice.manual, partial: "" } });
  if (voice.state !== state && VOICE_ANNOUNCEMENT[state]) {
    announce(VOICE_ANNOUNCEMENT[state]);
  }
}

function setVoice(key: "partial" | "score" | "level" | "probing" | "segment" | "micTesting", value: unknown): void {
  store.patch((state) => ({ voice: { ...state.voice, [key]: value } }));
}

export function handleEvent({ event, data }: AppEvent): void {
  const payload = (data ?? {}) as Payload;
  switch (event) {
    case "chat/delta":
      applyDelta(payload as unknown as Delta);
      break;
    case "chat/status": {
      const status = payload as unknown as Status;
      applyStatus(status);
      if (status.status !== "streaming") {
        void refreshChats();
        if (status.status === "error") {
          toast(status.error?.trim() || "Модель не ответила. Попробуйте ещё раз или выберите другую модель.", "error", 9000);
          announce("Ответ не получен");
        } else {
          announce(status.status === "cancelled" ? "Ответ остановлен" : "Ответ готов");
        }
      }
      break;
    }
    case "chat/renamed":
      applyRename(String(payload.chatId), String(payload.title));
      break;
    case "chat/tool":
      applyTools(
        String(payload.chatId),
        String(payload.messageId),
        (payload.tools as ToolTrace[] | undefined) ?? [],
      );
      break;
    case "agent/confirm":
      askAgentConfirmation(payload);
      break;
    case "chat/voice-sent": {
      const chatId = String(payload.chatId);
      // Голосом можно воспользоваться, когда никакого чата не открыто: показываем тот, куда ушло.
      if (store.get().chat?.id !== chatId) {
        void openChat(chatId);
      }
      applySent(chatId, (payload.user as Message | null) ?? null, (payload.assistant as Message | null) ?? null);
      void refreshChats();
      break;
    }
    case "voice/state":
      setVoiceState(payload.state as VoiceState, payload.manual as boolean | undefined);
      break;
    case "voice/level":
      setVoice("level", typeof payload.level === "number" ? payload.level : 0);
      break;
    case "voice/partial":
      setVoice("partial", typeof payload.text === "string" ? payload.text : "");
      break;
    case "voice/segment":
      setVoice(
        "segment",
        typeof payload.index === "number"
          ? { index: payload.index, text: String(payload.text ?? ""), words: (payload.words as WordTiming[]) ?? [], current: 0 }
          : null,
      );
      break;
    case "voice/word":
      if (typeof payload.word === "number") {
        setVoice("segment", store.get().voice.segment ? { ...store.get().voice.segment, current: payload.word } : null);
      }
      break;
    case "voice/wake-score":
      setVoice("score", typeof payload.score === "number" ? payload.score : 0);
      break;
    case "voice/wake-probe":
      setVoice("probing", payload.active === true);
      break;
    case "voice/mic-test":
      setVoice("micTesting", payload.active === true);
      break;
    case "voice/error":
      toast(typeof payload.message === "string" && payload.message.trim() ? payload.message : "Голосовой ввод не сработал.", "error", 8000);
      announce("Ошибка голосового ввода");
      break;
    case "voice/compose":
      if (typeof payload.text === "string" && payload.text.trim()) {
        store.patch((state) => ({ compose: { text: payload.text as string, seq: (state.compose?.seq ?? 0) + 1 } }));
      }
      break;
    case "stt/progress":
    case "wakeword/progress":
      if (typeof payload.id === "string") {
        const id = payload.id;
        const finished = payload.finished === true;
        store.patch((state) => ({
          downloads: {
            ...state.downloads,
            [id]: { received: Number(payload.received ?? 0), total: typeof payload.total === "number" ? payload.total : null, finished },
          },
        }));
      }
      break;
    case "timer/expired": {
      const label = typeof payload.label === "string" && payload.label.trim() ? payload.label : "Таймер";
      toast(`Таймер: ${label}`, "info", 8000);
      announce("Таймер сработал. Нажмите «Остановить», чтобы выключить звонок.");
      break;
    }
    case "mascot/timers": {
      const alarms = Array.isArray(payload.alarms) ? (payload.alarms as AlarmInfo[]) : [];
      renderAlarmBar(alarms);
      break;
    }
    default:
      break;
  }
}
