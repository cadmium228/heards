/** Оформление: тема, панель чатов, папки с данными и сведения о версии. */

import { getVersion } from "@tauri-apps/api/app";
import { clearAllChats } from "../../lib/actions";
import { h } from "../../lib/dom";
import { call } from "../../lib/ipc";
import type { Theme } from "../../lib/types";
import { button, heading, numberField, rangeField, segmented, toggleRow } from "../../ui/controls";
import { toastError } from "../../ui/toast";
import type { Section } from "./section";

const THEMES = [
  { value: "system", label: "Как в системе" },
  { value: "light", label: "Светлая" },
  { value: "dark", label: "Тёмная" },
];

const FOLDERS = [
  { id: "data", label: "Папка с данными", note: "Чаты и скачанные модели." },
  { id: "config", label: "Папка настроек", note: "Настройки без ключей." },
  { id: "logs", label: "Журнал", note: "Подробности работы — пригодится для разбора ошибок." },
];

export function buildAppearance(section: Section): Node {
  const start = section.current;

  const theme = segmented({
    label: "Тема",
    value: start.theme,
    options: THEMES,
    onChange: (value) =>
      section.change((draft) => {
        draft.theme = value as Theme;
      }),
  });
  section.bind((saved) => theme.set(saved.theme));

  const collapsed = toggleRow({
    title: "Свёрнутая панель чатов",
    note: "Оставляет только значки — больше места для разговора.",
    checked: start.sidebarCollapsed,
    onChange: (checked) =>
      section.change((draft) => {
        draft.sidebarCollapsed = checked;
      }),
  });
  section.bind((saved) => collapsed.set(saved.sidebarCollapsed));

  const mascot = toggleRow({
    title: "Маскот на рабочем столе",
    note: "Прозрачный анимированный ассистент поверх окон. Моргает, когда ждёт, показывает язык, когда слушает, и шевелит ртом, когда говорит.",
    checked: start.mascot.enabled,
    onChange: (checked) =>
      section.change((draft) => {
        draft.mascot.enabled = checked;
      }),
  });
  section.bind((saved) => mascot.set(saved.mascot.enabled));

  const mascotSize = rangeField({
    label: "Размер маскота",
    value: start.mascot.size,
    min: 160,
    max: 640,
    step: 20,
    format: (value) => `${value} px`,
    hint: "Размер прозрачного окна на рабочем столе. Положение можно менять перетаскиванием.",
    onChange: (value) =>
      section.change((draft) => {
        draft.mascot.size = Math.round(value);
      }),
  });
  section.bind((saved) => mascotSize.set(saved.mascot.size));

  const autostart = toggleRow({
    title: "Запускать вместе с Windows",
    note: "heards будет открываться при входе в систему. Настройка хранится в реестре текущего пользователя и не требует прав администратора.",
    checked: start.startup.autostart,
    onChange: (checked) =>
      section.change((draft) => {
        draft.startup.autostart = checked;
      }),
  });
  section.bind((saved) => autostart.set(saved.startup.autostart));

  const idle = numberField({
    label: "Новый чат после паузы, секунд",
    value: start.chats.newChatAfterSeconds,
    min: 0,
    max: 604_800,
    step: 1,
    hint: "Если с последнего сообщения прошло больше — следующий вопрос начнёт новый разговор. 0 — продолжать текущий. Пока включён режим горячей клавиши «Нажать», новый чат по паузе не создаётся.",
    onChange: (value) =>
      section.change((draft) => {
        draft.chats.newChatAfterSeconds = value === null ? 0 : Math.round(value);
      }),
  });
  section.bind((saved) => idle.set(String(saved.chats.newChatAfterSeconds)));

  const version = h("dd", { class: "about__version", text: "…" });
  getVersion()
    .then((value) => {
      version.textContent = value;
    })
    .catch(() => {
      version.textContent = "неизвестна";
    });

  return h(
    "div",
    { class: "settings-page" },
    heading("Оформление", "Как выглядит приложение и где лежат его файлы."),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Внешний вид" }),
      h("div", { class: "card__body stack" }, theme.root, collapsed.root, mascot.root, mascotSize.root, autostart.root),
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Чаты" }),
      h(
        "div",
        { class: "card__body stack" },
        idle.root,
        h("div", { class: "button-row" }, button("Удалить все чаты…", { variant: "danger-quiet", iconName: "trash", onClick: () => void clearAllChats() })),
        h("p", { class: "field-hint", text: "Удаление стирает переписку всех чатов с диска без возможности отмены." }),
      ),
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Данные" }),
      h(
        "div",
        { class: "card__body stack" },
        h(
          "ul",
          { class: "folder-list" },
          ...FOLDERS.map((folder) =>
            h(
              "li",
              { class: "folder-list__item" },
              h("div", { class: "folder-list__text" }, h("span", { class: "folder-list__name", text: folder.label }), h("span", { class: "folder-list__note", text: folder.note })),
              button("Открыть", {
                variant: "secondary",
                iconName: "folder-open",
                onClick: () => call("open_folder", { folder: folder.id }).catch(toastError),
              }),
            ),
          ),
        ),
        h("p", { class: "field-hint", text: "Ключи API в эти папки не попадают: они лежат в хранилище учётных данных Windows (Credential Manager)." }),
      ),
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "О приложении" }),
      h(
        "div",
        { class: "card__body stack" },
        h("dl", { class: "about" }, h("dt", { text: "Версия" }), version),
        h("p", { class: "about__components", text: "Распознавание речи — GigaAM (MIT) на ONNX Runtime. Wake word — openWakeWord (Apache-2.0); готовые модели к нему распространяются только для некоммерческого использования. Синтез речи — API Fish Audio. Шрифты Onest и Geist Mono, значки Lucide." }),
      ),
    ),
  );
}
