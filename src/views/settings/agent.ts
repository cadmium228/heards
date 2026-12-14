/** Агент: разрешение на действия, терминал и папка созданных страниц. */

import { h } from "../../lib/dom";
import { icon } from "../../lib/icons";
import { call } from "../../lib/ipc";
import { button, heading, selectField, textField, toggleRow } from "../../ui/controls";
import { toastError } from "../../ui/toast";
import type { SafetyLevel } from "../../lib/types";
import type { Section } from "./section";

const TOOLS = [
  ["Приложения", "Discord, Photoshop, Telegram, Steam, Spotify, браузер, блокнот — по имени."],
  ["Интернет", "Поиск и чтение страниц с источниками."],
  ["Файлы", "Создаёт, читает и открывает файлы и папки; ПКМ по файлу в ответе — проводник."],
  ["Таймеры", "Ставит, показывает и отменяет таймеры и напоминания. Отсчёт виден рядом с маскотом, звонок звучит до нажатия «Стоп»."],
  ["Питание", "Выключает и перезагружает компьютер сразу или с задержкой, усыпляет, блокирует экран и отменяет запланированное выключение."],
  ["Терминал", "Выполняет команду в папке проектов; опасные команды подчиняются уровню защиты."],
];

export function buildAgent(section: Section): Node {
  const start = section.current;
  const agent = start.agent;

  const enabled = toggleRow({
    title: "Агентский режим",
    note: "Модель может не только отвечать, но и вызывать инструменты на этом компьютере. Выключено — обычный чат.",
    checked: agent.enabled,
    onChange: (checked) =>
      section.change((draft) => {
        draft.agent.enabled = checked;
      }),
  });
  section.bind((saved) => enabled.set(saved.agent.enabled));

  const terminal = toggleRow({
    title: "Разрешить терминал",
    note: "Команды выполняются в папке проектов. Опасные команды подчиняются уровню защиты ниже.",
    checked: agent.terminal,
    disabled: !agent.enabled,
    onChange: (checked) =>
      section.change((draft) => {
        draft.agent.terminal = checked;
      }),
  });
  section.bind((saved) => terminal.set(saved.agent.terminal));

  const safety = selectField({
    label: "Защита от опасных действий",
    value: agent.safety,
    options: [
      { value: "confirm", label: "Спрашивать всегда" },
      { value: "strict", label: "Голосом запрещать" },
      { value: "off", label: "Без защиты" },
    ],
    hint: "«Спрашивать всегда» показывает окно перед удалением, выключением и другими опасными действиями. «Голосом запрещать» блокирует их в голосовом режиме, текстом всё равно спрашивает. «Без защиты» выполняет сразу.",
    onChange: (value) =>
      section.change((draft) => {
        draft.agent.safety = value as SafetyLevel;
      }),
  });
  section.bind((saved) => safety.set(saved.agent.safety));

  const search = textField({
    label: "Сервер поиска",
    value: start.search.rustxngUrl,
    placeholder: "http://127.0.0.1:29483",
    hint: "RustXNG или SearXNG с JSON API. Встроенный RustXNG запускается автоматически; пусто — прямой запасной поиск.",
    spellcheck: false,
    onInput: (value) =>
      section.change((draft) => {
        draft.search.rustxngUrl = value.trim();
      }),
  });
  section.bind((saved) => search.set(saved.search.rustxngUrl));

  const syncEnabled = () => {
    const on = section.current.agent.enabled;
    terminal.input.disabled = !on;
    terminal.root.classList.toggle("is-disabled", !on);
    safety.input.disabled = !on;
    safety.root.classList.toggle("is-disabled", !on);
  };
  section.watch(
    (state) => state.settings?.agent.enabled ?? false,
    syncEnabled,
  );
  syncEnabled();

  const projects = button("Открыть папку проектов", {
    variant: "secondary",
    iconName: "folder-open",
    onClick: () => call("open_folder", { folder: "projects" }).catch(toastError),
  });

  return h(
    "div",
    { class: "settings-page" },
    heading(
      "Агент",
      "Инструменты дают ассистенту руки: искать в интернете, запускать программы, работать с файлами, ставить таймеры и управлять компьютером.",
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Разрешения" }),
      h("div", { class: "card__body stack" }, enabled.root, terminal.root, safety.root),
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Поиск" }),
      h(
        "div",
        { class: "card__body stack" },
        search.root,
        h(
          "p",
          { class: "field-hint" },
          "Поиск кэшируется на пять минут, а страницы читаются один раз на источник. Встроенный RustXNG объединяет несколько движков и сам вытаскивает текст страниц.",
        ),
      ),
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Возможности" }),
      h(
        "div",
        { class: "card__body stack" },
        h(
          "ul",
          { class: "folder-list" },
          ...TOOLS.map(([title, note]) =>
            h(
              "li",
              { class: "folder-list__item" },
              h(
                "div",
                { class: "folder-list__text" },
                h("span", { class: "folder-list__name", text: title }),
                h("span", { class: "folder-list__note", text: note }),
              ),
              icon("sparkles", "icon"),
            ),
          ),
        ),
        h("div", { class: "button-row" }, projects),
        h(
          "p",
          { class: "field-hint" },
          "Уровень защиты действует на терминал, перезапись файлов вне папки проектов и управление питанием. «Спрашивать всегда» показывает окно подтверждения, «Голосом запрещать» блокирует опасные действия в голосовом режиме, «Без защиты» выполняет их сразу.",
        ),
      ),
    ),
  );
}
