/** Поиск в интернете: только сервер RustXNG/SearXNG. */

import { h } from "../../lib/dom";
import { heading, row, textField } from "../../ui/controls";
import type { Section } from "./section";

export function buildSearch(section: Section): Node {
  const start = section.current;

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

  return h(
    "div",
    { class: "settings-page" },
    heading(
      "Поиск в интернете",
      "Модель сама ищет свежие факты, погоду, новости и цены, читает страницы и опирается на источники. Никаких действий на компьютере у неё нет.",
    ),
    h(
      "section",
      { class: "card" },
      h("h3", { class: "card__title", text: "Поисковый движок" }),
      h(
        "div",
        { class: "card__body stack" },
        row(search),
        h(
          "p",
          { class: "field-hint" },
          "Поиск кэшируется на пять минут, а страницы читаются один раз на источник. Встроенный RustXNG объединяет несколько движков и сам вытаскивает текст страниц.",
        ),
      ),
    ),
  );
}
