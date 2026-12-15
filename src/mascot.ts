/** Анимированный маскот в отдельном прозрачном окне. */

import "@fontsource-variable/onest";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/mascot.css";

type Phase = "idle" | "listening" | "thinking" | "speaking";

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

// Перетаскивание всего окна за пигги.
root?.addEventListener("mousedown", (event) => {
  if (event.button !== 0) {
    return;
  }
  event.preventDefault();
  void mascotWindow.startDragging().catch(() => undefined);
});
