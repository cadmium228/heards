/** Небольшие помощники для работы с DOM без шаблонов. */

export type Child = Node | string | number | null | undefined | false;

export interface Props {
  class?: string;
  id?: string;
  hidden?: boolean;
  text?: string;
  /** Только для доверенной разметки: результат markdown после очистки. */
  html?: string;
  attrs?: Record<string, string | number | boolean | null | undefined>;
  dataset?: Record<string, string>;
  on?: Record<string, (event: Event) => void>;
}

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props | null = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (props) {
    if (props.class) {
      element.className = props.class;
    }
    if (props.id) {
      element.id = props.id;
    }
    if (props.hidden !== undefined) {
      element.hidden = props.hidden;
    }
    if (props.text !== undefined) {
      element.textContent = props.text;
    }
    if (props.html !== undefined) {
      element.innerHTML = props.html;
    }
    for (const [name, value] of Object.entries(props.attrs ?? {})) {
      if (value === null || value === undefined || value === false) {
        continue;
      }
      element.setAttribute(name, value === true ? "" : String(value));
    }
    for (const [name, value] of Object.entries(props.dataset ?? {})) {
      element.dataset[name] = value;
    }
    for (const [type, handler] of Object.entries(props.on ?? {})) {
      element.addEventListener(type, handler);
    }
  }
  for (const child of children) {
    if (child === null || child === undefined || child === false) {
      continue;
    }
    element.append(typeof child === "object" ? child : String(child));
  }
  return element;
}

export function qs<T extends Element>(root: ParentNode, selector: string): T | null {
  return root.querySelector<T>(selector);
}

export function clear(element: Element): void {
  element.replaceChildren();
}

/** Возвращает планировщик: работу можно запросить много раз, выполнится один раз в кадре. */
export function frameThrottle(): (work: () => void) => void {
  let queued = false;
  return (work: () => void) => {
    if (queued) {
      return;
    }
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      work();
    });
  };
}

let idCounter = 0;

/** Уникальный идентификатор для связи подписей и полей. */
export function nextId(prefix: string): string {
  idCounter += 1;
  return `${prefix}-${idCounter}`;
}
