/** Анимированный маскот в отдельном прозрачном окне. */

import "@fontsource-variable/onest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/mascot.css";

type Phase = "idle" | "listening" | "thinking" | "speaking";

interface TimerInfo {
  id: string;
  label: string;
  dueAt: number;
  kind: string;
}

const FRAMES = {
  idle: "/mascot/01_idle.png",
  blink: "/mascot/02_blink.png",
  laugh: "/mascot/03_talk_open2.png",
  tongue: "/mascot/04_tongue.png",
  talk: "/mascot/05_talk_open.png",
} as const;

type Frame = keyof typeof FRAMES;

const layers = Array.from(document.querySelectorAll<HTMLImageElement>(".mascot__layer"));
const root = document.getElementById("mascot");
const timerElement = document.getElementById("mascot-timer");
const timerLabel = timerElement?.querySelector<HTMLElement>(".mascot__timer-label");
const timerTime = timerElement?.querySelector<HTMLElement>(".mascot__timer-time");
const timerStop = timerElement?.querySelector<HTMLButtonElement>(".mascot__timer-stop");
const mascotWindow = getCurrentWindow();
for (const src of Object.values(FRAMES)) {
  const image = new Image();
  image.src = src;
}

let front = 0;
let current: Frame | null = null;
let phase: Phase = "idle";
let blinkTimer = 0;
let blinkReset = 0;
let talkTimer = 0;
let swapTimer = 0;

if (layers[0]) {
  layers[0].src = FRAMES.idle;
  layers[0].classList.add("is-visible");
  layers[0].style.zIndex = "1";
  current = "idle";
}

/** Завершает начатый кроссфейд, если кадр меняется слишком быстро. */
const settle = (): void => {
  if (!swapTimer) {
    return;
  }
  window.clearTimeout(swapTimer);
  swapTimer = 0;
  const old = front;
  front = 1 - front;
  layers[old]?.classList.remove("is-visible");
  if (layers[old]) {
    layers[old].style.zIndex = "0";
  }
  if (layers[front]) {
    layers[front].style.zIndex = "1";
  }
};

/**
 * Новый кадр всегда ложится поверх старого. Старый остаётся полностью
 * непрозрачным до конца перехода, поэтому маскот не растворяется посередине.
 */
const show = (frame: Frame): void => {
  if (current === frame) {
    return;
  }
  settle();
  const incoming = layers[1 - front];
  if (!incoming) {
    return;
  }
  incoming.src = FRAMES[frame];
  incoming.style.zIndex = "2";
  incoming.classList.add("is-visible");
  current = frame;
  const leaving = front;
  swapTimer = window.setTimeout(() => {
    front = 1 - front;
    layers[leaving]?.classList.remove("is-visible");
    if (layers[leaving]) {
      layers[leaving].style.zIndex = "0";
    }
    if (layers[front]) {
      layers[front].style.zIndex = "1";
    }
    swapTimer = 0;
  }, 180);
};

const clearTimers = (): void => {
  window.clearInterval(blinkTimer);
  window.clearInterval(talkTimer);
  window.clearTimeout(blinkReset);
  blinkTimer = 0;
  talkTimer = 0;
  blinkReset = 0;
};

const idleLoop = (): void => {
  show("idle");
  blinkTimer = window.setInterval(() => {
    if (phase !== "idle") {
      return;
    }
    show("blink");
    blinkReset = window.setTimeout(() => {
      if (phase === "idle") {
        show("idle");
      }
    }, 300);
  }, 2000);
};

const talkLoop = (): void => {
  show("talk");
  let open = true;
  talkTimer = window.setInterval(() => {
    if (phase !== "speaking") {
      return;
    }
    open = !open;
    show(open ? "talk" : "laugh");
  }, 6000);
};

const setPhase = (next: Phase): void => {
  if (next === phase) {
    return;
  }
  phase = next;
  clearTimers();
  switch (next) {
    case "listening":
      show("tongue");
      break;
    case "speaking":
      talkLoop();
      break;
    case "idle":
    case "thinking":
      idleLoop();
      break;
  }
  root?.setAttribute("data-phase", next);
};

phase = "idle";
idleLoop();
root?.setAttribute("data-phase", "idle");
// Окно создаётся невидимым: если страница не загрузилась, оно не должно
// перехватывать клики. Показываем только после первого кадра.
requestAnimationFrame(() => {
  requestAnimationFrame(() => {
    void mascotWindow.show().catch(() => undefined);
  });
});

void listen<{ state?: Phase }>("mascot/state", (event) => {
  const next = event.payload?.state;
  if (next === "idle" || next === "listening" || next === "thinking" || next === "speaking") {
    setPhase(next);
  }
}).catch(() => {
  // Без событий маскот просто дышит и моргает.
});

document.addEventListener("contextmenu", (event) => event.preventDefault());

/* ---- Отсчёт таймера ---- */

let timers: TimerInfo[] = [];
let alarms: TimerInfo[] = [];
let stopping = false;

const formatRemaining = (milliseconds: number): string => {
  const total = Math.max(0, Math.ceil(milliseconds / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const pad = (value: number) => String(value).padStart(2, "0");
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${minutes}:${pad(seconds)}`;
};

const renderTimer = (): void => {
  if (!timerElement || !timerLabel || !timerTime) {
    return;
  }
  const alarm = alarms[0];
  if (alarm) {
    timerElement.hidden = false;
    timerElement.classList.add("is-done");
    timerLabel.textContent = alarm.label || (alarm.kind === "reminder" ? "Напоминание" : "Таймер");
    timerTime.textContent = alarms.length > 1 ? `Время! +${alarms.length - 1}` : "Время!";
    if (timerStop) {
      timerStop.hidden = false;
    }
    return;
  }
  timerElement.classList.remove("is-done");
  if (timerStop) {
    timerStop.hidden = true;
  }
  const now = Date.now();
  const next = timers
    .filter((timer) => timer.dueAt > now)
    .sort((left, right) => left.dueAt - right.dueAt)[0];
  if (!next) {
    timerElement.hidden = true;
    return;
  }
  timerElement.hidden = false;
  timerLabel.textContent = next.label || (next.kind === "reminder" ? "Напоминание" : "Таймер");
  timerTime.textContent = formatRemaining(next.dueAt - now);
};

if (timerElement) {
  window.setInterval(renderTimer, 250);
}

void listen<{ timers?: TimerInfo[]; alarms?: TimerInfo[] }>("mascot/timers", (event) => {
  timers = Array.isArray(event.payload?.timers) ? event.payload.timers : [];
  alarms = Array.isArray(event.payload?.alarms) ? event.payload.alarms : [];
  renderTimer();
}).catch(() => undefined);

void listen<TimerInfo>("mascot/timer-expired", (event) => {
  const timer = event.payload;
  if (timer?.id && !alarms.some((alarm) => alarm.id === timer.id)) {
    alarms = [...alarms, timer];
  }
  renderTimer();
}).catch(() => undefined);

timerStop?.addEventListener("mousedown", (event) => {
  event.stopPropagation();
});
timerStop?.addEventListener("click", (event) => {
  event.stopPropagation();
  if (stopping) {
    return;
  }
  stopping = true;
  void invoke("dismiss_alarm", { id: null })
    .catch(() => undefined)
    .finally(() => {
      stopping = false;
    });
});

// Перетаскивание всего окна за пигги. Кнопка «Стоп» не должна тащить окно.
root?.addEventListener("mousedown", (event) => {
  if (event.button !== 0 || (event.target instanceof Element && event.target.closest(".mascot__timer"))) {
    return;
  }
  event.preventDefault();
  void mascotWindow.startDragging().catch(() => undefined);
});
