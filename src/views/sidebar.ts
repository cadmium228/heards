/** Боковая панель: логотип, новый чат, список чатов, настройки. Свёрнутая — узкая рейка со значками. */

import { createChat, deleteChat, openChat, openSettings, renameChat } from "../lib/actions";
import { h } from "../lib/dom";
import { icon } from "../lib/icons";
import { settings } from "../lib/settingsDraft";
import { store } from "../lib/store";
import type { ChatSummary } from "../lib/types";
import { openMenu } from "../ui/menu";

interface Row {
  root: HTMLElement;
  main: HTMLButtonElement;
  title: HTMLElement;
  meta: HTMLElement;
  more: HTMLButtonElement;
  /** Последние показанные данные — чтобы не перезаписывать текст без нужды. */
  summary: ChatSummary | null;
  busy: boolean;
}

export function createSidebar(): HTMLElement {
  const element = h("aside", { class: "sidebar", attrs: { "aria-label": "Чаты" } });
  const toggle = h("button", {
    class: "icon-btn sidebar__toggle",
    attrs: { type: "button", "aria-label": "Свернуть панель", "aria-expanded": "true", "data-tip": "Свернуть панель" },
    on: {
      click: () => {
        settings.change((draft) => {
          draft.sidebarCollapsed = !draft.sidebarCollapsed;
        });
      },
    },
  }, icon("panel-left"));
  const newChat = h(
    "button",
    {
      class: "btn btn--primary sidebar__new",
      attrs: { type: "button", "data-tip": "Новый чат", "aria-label": "Новый чат", "aria-keyshortcuts": "Control+N" },
      on: {
        click: () => {
          void createChat();
        },
      },
    },
    icon("plus"),
    h("span", { class: "btn-label", text: "Новый чат" }),
  );
  const empty = h("p", { class: "chat-list__empty", text: "Чатов пока нет. Задайте первый вопрос — разговор появится здесь." });
  const list = h("nav", { class: "chat-list", attrs: { "aria-label": "Список чатов" } }, empty);
  const settingsButton = h(
    "button",
    {
      class: "btn btn--quiet sidebar__settings",
      attrs: { type: "button", "data-tip": "Настройки", "aria-label": "Настройки", "aria-keyshortcuts": "Control+," },
      on: {
        click: () => openSettings(),
      },
    },
    icon("settings-2"),
    h("span", { class: "btn-label", text: "Настройки" }),
  );
  element.append(
    h("div", { class: "sidebar__head" }, h("span", { class: "wordmark", text: "heards" }), toggle),
    newChat,
    h("div", { class: "sidebar__scroll" }, list),
    h("div", { class: "sidebar__foot" }, settingsButton),
  );

  const applyCollapsed = (value: boolean) => {
    element.dataset.collapsed = String(value);
    const label = value ? "Развернуть панель" : "Свернуть панель";
    toggle.setAttribute("aria-expanded", String(!value));
    toggle.setAttribute("aria-label", label);
    toggle.dataset.tip = label;
    newChat.dataset.tip = value ? "Новый чат" : "";
    newChat.removeAttribute("title");
    settingsButton.dataset.tip = value ? "Настройки" : "";
  };
  store.watch(
    (state) => state.settings?.sidebarCollapsed ?? false,
    (value) => applyCollapsed(value),
  );

  /* ---- Список чатов: строки переживают обновление, чтобы не терять фокус с клавиатуры ---- */

  const rows = new Map<string, Row>();

  const buildRow = (id: string): Row => {
    const title = h("span", { class: "chat-row__title" });
    const meta = h("span", { class: "chat-row__meta" });
    const main = h("button", { class: "chat-row__main", attrs: { type: "button", tabindex: "-1" } }, title, meta);
    main.addEventListener("click", () => {
      void openChat(id);
    });
    main.addEventListener("keydown", (event) => {
      if (!(event instanceof KeyboardEvent) || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) {
        return;
      }
      event.preventDefault();
      const ids = store.get().chats.map((item) => item.id);
      const step = event.key === "ArrowDown" ? 1 : -1;
      rows.get(ids[(ids.indexOf(id) + step + ids.length) % ids.length])?.main.focus();
    });
    const more = h("button", {
      class: "icon-btn chat-row__more",
      attrs: { type: "button", "aria-label": "Действия с чатом", "aria-haspopup": "menu" },
    }, icon("more-horizontal"));
    more.addEventListener("click", () => {
      openMenu(more, [
        { label: "Переименовать…", iconName: "pencil", onSelect: () => void renameChat(id) },
        { label: "Удалить…", iconName: "trash", danger: true, onSelect: () => void deleteChat(id) },
      ]);
    });
    const root = h("div", { class: "chat-row", dataset: { id } }, main, more);
    return { root, main, title, meta, more, summary: null, busy: false };
  };

  const paintRow = (row: Row, summary: ChatSummary, activeId: string | null, focusable: boolean, busy: boolean): void => {
    if (row.summary !== summary) {
      row.summary = summary;
      row.title.textContent = summary.title;
      row.meta.textContent = summary.messageCount === 0 ? "Пустой чат" : summary.preview.trim() || "…";
      row.main.title = summary.messageCount === 0 ? summary.title : `${summary.title}\n${summary.preview}`;
    }
    if (row.busy !== busy) {
      row.busy = busy;
      row.root.dataset.busy = String(busy);
    }
    row.root.dataset.active = String(summary.id === activeId);
    if (summary.id === activeId) {
      row.main.setAttribute("aria-current", "true");
    } else {
      row.main.removeAttribute("aria-current");
    }
    row.main.tabIndex = focusable ? 0 : -1;
  };

  const renderList = (): void => {
    const state = store.get();
    const activeId = state.chat?.id ?? null;
    const chats = state.chats;
    const present = new Set(chats.map((summary) => summary.id));
    for (const [id, row] of rows) {
      if (!present.has(id)) {
        row.root.remove();
        rows.delete(id);
      }
    }
    chats.forEach((summary, index) => {
      let row = rows.get(summary.id);
      if (!row) {
        row = buildRow(summary.id);
        rows.set(summary.id, row);
      }
      // С клавиатуры в список входят по активному чату, а если его нет — по первому.
      const focusable = summary.id === activeId || (activeId === null && index === 0);
      paintRow(row, summary, activeId, focusable, state.streaming.has(summary.id));
      list.append(row.root);
    });
    empty.hidden = chats.length > 0;
  };

  store.watch((state) => state.chats, renderList);
  store.watch((state) => state.chat?.id ?? null, renderList);
  store.watch((state) => state.streaming, renderList);

  return element;
}
