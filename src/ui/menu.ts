/** Всплывающее меню у кнопки: клавиатура ходит по пунктам, Esc, Tab или щелчок
 * мимо закрывают, фокус возвращается кнопке. */

import { h } from "../lib/dom";
import { icon, type IconName } from "../lib/icons";

export interface MenuItem {
  label: string;
  iconName?: IconName;
  danger?: boolean;
  onSelect: () => void;
}

let closeCurrent: (() => void) | null = null;

export function closeMenu(): void {
  closeCurrent?.();
}

export function openMenu(anchor: HTMLElement, items: MenuItem[]): void {
  closeMenu();
  const menu = h("div", { class: "menu", attrs: { role: "menu" } });
  const buttons = items.map((item) => {
    const button = h(
      "button",
      {
        class: `menu__item${item.danger ? " menu__item--danger" : ""}`,
        attrs: { type: "button", role: "menuitem", tabindex: "-1" },
      },
      item.iconName ? icon(item.iconName) : null,
      h("span", { text: item.label }),
    );
    button.addEventListener("click", () => {
      close();
      item.onSelect();
    });
    return button;
  });
  menu.append(...buttons);
  menu.addEventListener("keydown", (event) => {
    if (!(event instanceof KeyboardEvent)) {
      return;
    }
    const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      buttons[(current + step + buttons.length) % buttons.length].focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      buttons[0].focus();
    } else if (event.key === "End") {
      event.preventDefault();
      buttons.at(-1)?.focus();
    } else if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      close();
    }
  });

  const onPointerDown = (event: Event) => {
    if (event.target instanceof Node && !menu.contains(event.target) && event.target !== anchor) {
      close();
    }
  };
  const onWindowChange = () => close();

  const close = () => {
    document.removeEventListener("pointerdown", onPointerDown, true);
    window.removeEventListener("resize", onWindowChange);
    window.removeEventListener("blur", onWindowChange);
    anchor.removeAttribute("aria-expanded");
    menu.remove();
    if (closeCurrent === close) {
      closeCurrent = null;
    }
    if (menu.contains(document.activeElement)) {
      anchor.focus();
    }
  };

  document.body.append(menu);
  // Ставится после вставки: размеры уже известны.
  const rect = anchor.getBoundingClientRect();
  const left = Math.max(8, Math.min(rect.right - menu.offsetWidth, window.innerWidth - menu.offsetWidth - 8));
  const below = rect.bottom + 6;
  const top = below + menu.offsetHeight > window.innerHeight - 8 ? Math.max(8, rect.top - menu.offsetHeight - 6) : below;
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(top)}px`;

  anchor.setAttribute("aria-expanded", "true");
  document.addEventListener("pointerdown", onPointerDown, true);
  window.addEventListener("resize", onWindowChange);
  window.addEventListener("blur", onWindowChange);
  closeCurrent = close;
  buttons[0]?.focus();
}
