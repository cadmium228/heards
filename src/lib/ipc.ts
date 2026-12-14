/** Мост к Rust-стороне: команды и поток событий. */

import { Channel, invoke } from "@tauri-apps/api/core";

/** Вызывает команду. Ошибка — всегда строка с понятным текстом от Rust. */
export function call<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  return invoke<T>(command, args);
}

export function errorText(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message;
  }
  return String(error);
}

/** Подписывается на события Rust-стороны. Возвращает отказ от подписки. */
export function subscribe(onEvent: (name: string, data: unknown) => void): () => void {
  const channel = new Channel<{ event: string; data: unknown }>();
  channel.onmessage = (message) => {
    if (message && typeof message.event === "string") {
      onEvent(message.event, message.data);
    }
  };
  void invoke("subscribe", { channel });
  return () => {
    channel.onmessage = () => {};
  };
}
