/** Markdown ответа модели: рендер markdown-it и очистка DOMPurify. */

import DOMPurify from "dompurify";
import MarkdownIt from "markdown-it";
import { copyText } from "./clipboard";

const md = new MarkdownIt({ html: false, linkify: true, breaks: true, typographer: false });

/** Возвращает очищенный HTML. `html: false` — сырая разметка от модели не исполняется. */
export function renderMarkdown(source: string): string {
  return DOMPurify.sanitize(md.render(source), {
    ADD_ATTR: ["target"],
    FORBID_TAGS: ["style", "form", "input", "button", "iframe", "object", "embed"],
  });
}

/** Рендерит `source` в `container` и оформляет блоки кода и таблицы. */
export function renderInto(container: HTMLElement, source: string): void {
  container.innerHTML = renderMarkdown(source);
  for (const anchor of container.querySelectorAll("a[href]")) {
    anchor.setAttribute("target", "_blank");
    anchor.setAttribute("rel", "noopener noreferrer");
  }
  for (const pre of container.querySelectorAll("pre")) {
    const code = pre.querySelector("code");
    const language = [...(code?.classList ?? [])].find((name) => name.startsWith("language-"))?.slice("language-".length) ?? "";
    pre.classList.add("code__pre");
    if (code) {
      code.classList.add("code__code");
    }
    const header = document.createElement("div");
    header.className = "code__header";
    const label = document.createElement("span");
    label.className = "code__language";
    label.textContent = language || "код";
    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "btn btn--sm btn--secondary code__copy";
    copy.textContent = "Копировать";
    copy.addEventListener("click", () => {
      void showCopyResult(copy, code?.textContent ?? "");
    });
    header.append(label, copy);
    const wrapper = document.createElement("div");
    wrapper.className = "code";
    pre.before(wrapper);
    wrapper.append(header, pre);
  }
  for (const table of container.querySelectorAll("table")) {
    const wrap = document.createElement("div");
    wrap.className = "table-wrap";
    wrap.tabIndex = 0;
    wrap.setAttribute("role", "region");
    wrap.setAttribute("aria-label", "Таблица, прокручивается");
    table.before(wrap);
    wrap.append(table);
  }
}

/** Меняет подпись кнопки на время, показывая результат копирования. */
async function showCopyResult(button: HTMLButtonElement, text: string): Promise<void> {
  const label = button.textContent;
  button.textContent = (await copyText(text)) ? "Скопировано" : "Не удалось — выделите код вручную";
  window.setTimeout(() => {
    button.textContent = label;
  }, 2400);
}
