/** Экран настроек: навигация по разделам; за раз открыт один раздел. */

import { closeSettings, openSettings } from "../../lib/actions";
import { h } from "../../lib/dom";
import { icon, type IconName } from "../../lib/icons";
import { store, type SettingsSection } from "../../lib/store";
import { buildAppearance } from "./appearance";
import { buildModel } from "./model";
import { Section } from "./section";
import { buildSearch } from "./search";
import { buildSpeech } from "./speech";
import { buildTts } from "./tts";
import { buildVoice } from "./voice";

const NAV: Array<{ id: SettingsSection; label: string; iconName: IconName; build: (section: Section) => Node }> = [
  { id: "model", label: "Модель", iconName: "message-square", build: buildModel },
  { id: "speech", label: "Распознавание", iconName: "ear", build: buildSpeech },
  { id: "tts", label: "Озвучивание", iconName: "audio-lines", build: buildTts },
  { id: "voice", label: "Голосовой ввод", iconName: "mic", build: buildVoice },
  { id: "search", label: "Поиск", iconName: "globe", build: buildSearch },
  { id: "appearance", label: "Оформление", iconName: "palette", build: buildAppearance },
];

export function createSettingsView(): HTMLElement {
  const back = h(
    "button",
    {
      class: "btn btn--quiet settings-back",
      attrs: { type: "button" },
      on: {
        click: () => void closeSettings(),
      },
    },
    icon("arrow-left"),
    h("span", { class: "btn-label", text: "Назад к чату" }),
  );
  const nav = h("nav", { class: "settings-nav", attrs: { "aria-label": "Разделы настроек" } });
  const buttons = new Map<SettingsSection, HTMLButtonElement>();
  for (const item of NAV) {
    const button = h(
      "button",
      {
        class: "settings-nav__item",
        attrs: { type: "button" },
        on: {
          click: () => openSettings(item.id),
        },
      },
      icon(item.iconName),
      h("span", { text: item.label }),
    );
    buttons.set(item.id, button);
    nav.append(button);
  }
  const content = h("div", { class: "settings-content", attrs: { tabindex: "0", role: "region", "aria-label": "Параметры раздела" } });

  const ascii = h("canvas", { class: "settings-ascii ascii-backdrop", attrs: { "aria-hidden": "true" } });
  const element = h(
    "section",
    { class: "settings-view", attrs: { "aria-label": "Настройки", hidden: "" } },
    ascii,
    h(
      "header",
      { class: "settings-header" },
      back,
      h("h1", { class: "settings-header__title", text: "Настройки" }),
      h("span", { class: "settings-header__note", text: "Изменения сохраняются сразу" }),
    ),
    h("div", { class: "settings-body" }, nav, content),
  );

  let open: { id: SettingsSection; section: Section } | null = null;

  const show = (id: SettingsSection) => {
    if (open?.id === id) {
      return;
    }
    open?.section.dispose();
    const section = new Section();
    open = { id, section };
    content.replaceChildren(NAV.find((item) => item.id === id)?.build(section) ?? h("p", { text: "Раздел не найден." }));
    content.scrollTop = 0;
    for (const [key, button] of buttons) {
      if (key === id) {
        button.setAttribute("aria-current", "page");
      } else {
        button.removeAttribute("aria-current");
      }
    }
  };

  const hide = () => {
    open?.section.dispose();
    open = null;
    content.replaceChildren();
  };

  store.watch(
    (state) => (state.view.name === "settings" ? state.view.section : null),
    (id) => {
      const wasHidden = element.hidden;
      element.hidden = id === null;
      if (id === null) {
        hide();
        return;
      }
      show(id);
      // Пришли в настройки с клавиатуры: фокус — на текущий раздел, дальше Tab уходит в параметры.
      if (wasHidden) {
        buttons.get(id)?.focus();
      }
    },
  );

  return element;
}
