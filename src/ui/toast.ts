/** Уведомления: снизу по центру, не крадут фокус, сами исчезают. */

import { h } from "../lib/dom";
import { icon, type IconName } from "../lib/icons";
import { errorText } from "../lib/ipc";

type Kind = "info" | "error" | "success";

const ICONS: Record<Kind, IconName> = { info: "info", error: "circle-alert", success: "circle-check" };
const MAX_VISIBLE = 3;
const DEFAULT_TIMEOUT = 5000;

export function toast(message: string, kind: Kind = "info", timeoutMs = DEFAULT_TIMEOUT): void {
  const region = document.getElementById("toast-region");
  if (!region) {
    return;
  }
  while (region.children.length >= MAX_VISIBLE) {
    region.firstElementChild?.remove();
  }

  const label = kind === "error" ? "Ошибка" : kind === "success" ? "Готово" : "Уведомление";
  const close = h(
    "button",
    {
      class: "icon-btn",
      attrs: { type: "button", "aria-label": "Закрыть уведомление" },
      on: {
        click: () => dismiss(),
      },
    },
    icon("x"),
  );
  const hint = h("span", { class: "sr-only", text: `${label}. ` });
  const item = h("div", { class: "toast" }, icon(ICONS[kind]), h("div", { class: "toast__text" }, hint, message), close);

  let timer = 0;
  const arm = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(dismiss, timeoutMs);
  };
  const dismiss = () => {
    window.clearTimeout(timer);
    item.remove();
  };
  item.addEventListener("mouseenter", () => window.clearTimeout(timer));
  item.addEventListener("mouseleave", arm);
  item.addEventListener("focusin", () => window.clearTimeout(timer));
  item.addEventListener("focusout", arm);
  region.append(item);
  arm();
}

/** Ошибка команды: текст от Rust-стороны или браузера, без технических подробностей стека. */
export function toastError(error: unknown): void {
  toast(errorText(error), "error", 8000);
}
