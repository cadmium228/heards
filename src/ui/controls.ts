/** Элементы управления настройками: поле, выбор, выключатель, сегменты, ползунок. */

import { h, nextId } from "../lib/dom";
import { icon, type IconName } from "../lib/icons";

type Input = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;

export interface Control<T extends Input = Input> {
  root: HTMLElement;
  input: T;
  set: (value: string) => void;
  setHint: (text: string, kind?: "hint" | "error" | "ok") => void;
}

function hintLine(text?: string): HTMLElement {
  return h("span", { class: "field-hint", text: text ?? "" });
}

function setHintKind(line: HTMLElement, text: string, kind: "hint" | "error" | "ok"): void {
  line.textContent = text;
  line.className = `field-hint${kind === "error" ? " field-hint--error" : kind === "ok" ? " field-hint--ok" : ""}`;
}

export interface TextFieldOptions {
  label: string;
  value?: string;
  type?: string;
  placeholder?: string;
  hint?: string;
  autocomplete?: string;
  spellcheck?: boolean;
  multiline?: boolean;
  rows?: number;
  attrs?: Record<string, string | number | boolean | null | undefined>;
  onInput?: (value: string) => void;
  onBlur?: (value: string) => void;
  disabled?: boolean;
}

export function textField(options: TextFieldOptions & { multiline: true }): Control<HTMLTextAreaElement>;
export function textField(options: TextFieldOptions & { multiline?: false }): Control<HTMLInputElement>;
export function textField(options: TextFieldOptions): Control<HTMLInputElement | HTMLTextAreaElement>;
export function textField(options: TextFieldOptions): Control<HTMLInputElement | HTMLTextAreaElement> {
  const id = nextId("field");
  const hintId = `${id}-hint`;
  const input = options.multiline
    ? h("textarea", {
        class: "field",
        attrs: { id, rows: options.rows ?? 5, placeholder: options.placeholder, autocomplete: options.autocomplete, spellcheck: options.spellcheck, ...options.attrs },
      })
    : h("input", {
        class: "field",
        attrs: {
          id,
          type: options.type ?? "text",
          placeholder: options.placeholder,
          autocomplete: options.autocomplete,
          spellcheck: options.spellcheck,
          ...options.attrs,
        },
      });
  input.value = options.value ?? "";
  if (options.disabled) {
    input.disabled = true;
  }
  const hint = hintLine(options.hint);
  hint.id = hintId;
  input.setAttribute("aria-describedby", hintId);
  input.addEventListener("input", () => options.onInput?.(input.value));
  input.addEventListener("change", () => options.onBlur?.(input.value));

  const shell = h("div", { class: "field-shell" }, input);
  const root = h("div", { class: "field-group" }, h("label", { class: "field-label", text: options.label, attrs: { for: id } }), shell, hint);
  return {
    root,
    input,
    set: (value) => {
      input.value = value;
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
  };
}

export interface ComboFieldOptions {
  label: string;
  value?: string;
  placeholder?: string;
  hint?: string;
  options: string[];
  /** Подпись кнопки со стрелкой для скринридера. */
  listLabel?: string;
  disabled?: boolean;
  onInput?: (value: string) => void;
}

export interface ComboControl extends Control<HTMLInputElement> {
  setOptions: (items: string[]) => void;
}

/** Поле с подсказками: стрелка открывает весь список, набор текста — фильтрует.
 * Ввод свободный: значение не обязано быть из списка. */
export function comboField(options: ComboFieldOptions): ComboControl {
  const id = nextId("combo");
  const listId = `${id}-list`;
  const hintId = `${id}-hint`;
  const input = h("input", {
    class: "field combo__input",
    attrs: {
      id,
      type: "text",
      placeholder: options.placeholder,
      autocomplete: "off",
      spellcheck: "false",
      role: "combobox",
      "aria-autocomplete": "list",
      "aria-expanded": "false",
      "aria-controls": listId,
      "aria-describedby": hintId,
    },
  });
  input.value = options.value ?? "";
  if (options.disabled) {
    input.disabled = true;
  }
  const toggle = h("button", {
    class: "combo__toggle",
    attrs: { type: "button", tabindex: "-1", "aria-label": options.listLabel ?? "Показать список" },
  }, icon("chevron-down", "icon"));
  const list = h("ul", { class: "combo__list", attrs: { id: listId, role: "listbox", hidden: "" } });
  const hint = hintLine(options.hint);
  hint.id = hintId;
  const root = h(
    "div",
    { class: "field-group combo" },
    h("label", { class: "field-label", text: options.label, attrs: { for: id } }),
    h("div", { class: "combo__field" }, input, toggle, list),
    hint,
  );

  let items = [...new Set(options.options.filter(Boolean))];
  let shown: string[] = [];
  let active = -1;
  let detach: (() => void) | null = null;

  const close = () => {
    list.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
    detach?.();
    detach = null;
  };
  const isOpen = () => !list.hidden;

  const paint = () => {
    list.replaceChildren(
      ...shown.map((value, index) =>
        h(
          "li",
          {
            class: "combo__option",
            attrs: { role: "option", id: `${listId}-${index}`, "aria-selected": String(index === active) },
            on: {
              pointerdown: (event: Event) => event.preventDefault(),
              click: () => choose(value),
            },
          },
          h("span", { text: value }),
        ),
      ),
    );
    if (active >= 0) {
      input.setAttribute("aria-activedescendant", `${listId}-${active}`);
    } else {
      input.removeAttribute("aria-activedescendant");
    }
  };

  const open = (query: string | null) => {
    const needle = query?.trim().toLowerCase() ?? "";
    shown = needle ? items.filter((item) => item.toLowerCase().includes(needle)) : [...items];
    active = -1;
    paint();
    if (shown.length === 0) {
      close();
      return;
    }
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    if (!detach) {
      const outside = (event: PointerEvent) => {
        if (event.target instanceof Node && !root.contains(event.target)) {
          close();
        }
      };
      document.addEventListener("pointerdown", outside, true);
      detach = () => document.removeEventListener("pointerdown", outside, true);
    }
  };

  const choose = (value: string) => {
    input.value = value;
    options.onInput?.(value);
    close();
    input.focus();
    input.setSelectionRange(value.length, value.length);
  };

  const move = (step: number) => {
    if (!isOpen()) {
      open(null);
      if (shown.length > 0) {
        active = step > 0 ? 0 : shown.length - 1;
        paint();
      }
      return;
    }
    if (shown.length === 0) {
      return;
    }
    const from = active < 0 ? (step > 0 ? -1 : 0) : active;
    active = (from + step + shown.length) % shown.length;
    paint();
  };

  input.addEventListener("input", () => {
    options.onInput?.(input.value);
    open(input.value);
  });
  input.addEventListener("keydown", (event) => {
    if (event.isComposing) {
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      move(event.key === "ArrowDown" ? 1 : -1);
      return;
    }
    if (event.key === "Enter" && isOpen()) {
      if (active >= 0) {
        event.preventDefault();
        choose(shown[active]);
      } else {
        close();
      }
      return;
    }
    if (event.key === "Escape" && isOpen()) {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key === "Tab") {
      close();
    }
  });
  input.addEventListener("blur", () => {
    window.setTimeout(() => {
      if (!root.contains(document.activeElement)) {
        close();
      }
    }, 0);
  });
  toggle.addEventListener("pointerdown", (event) => event.preventDefault());
  toggle.addEventListener("click", () => {
    if (isOpen()) {
      close();
    } else {
      open(null);
    }
    input.focus();
  });

  return {
    root,
    input,
    set: (value) => {
      input.value = value;
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
    setOptions: (next) => {
      items = [...new Set(next.filter(Boolean))];
      if (isOpen()) {
        open(null);
      }
    },
  };
}

/** Поле для секретов с кнопкой «Показать». */
export function secretField(options: Omit<TextFieldOptions, "type"> & { onInput?: (value: string) => void }): Control<HTMLInputElement> {
  const control = textField({ ...options, type: "password", autocomplete: "off", spellcheck: false, multiline: false });
  let shown = false;
  const toggle = h("button", {
    class: "icon-btn",
    attrs: { type: "button", "aria-label": "Показать ключ", "aria-pressed": "false" },
  });
  const redraw = () => {
    toggle.replaceChildren(icon(shown ? "eye-off" : "eye"));
    toggle.setAttribute("aria-label", shown ? "Скрыть ключ" : "Показать ключ");
    toggle.setAttribute("aria-pressed", String(shown));
  };
  toggle.addEventListener("click", () => {
    shown = !shown;
    if (control.input instanceof HTMLInputElement) {
      control.input.type = shown ? "text" : "password";
    }
    redraw();
  });
  redraw();
  const shell = control.input.parentElement;
  const wrap = h("div", { class: "trailing-field" });
  if (shell) {
    shell.replaceWith(wrap);
    wrap.append(shell, toggle);
  } else {
    control.input.replaceWith(wrap);
    wrap.append(control.input, toggle);
  }
  control.input.addEventListener("keydown", (event) => {
    if (!(event instanceof KeyboardEvent)) {
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      control.input.blur();
    }
  });
  return control;
}

export interface Option {
  value: string;
  label: string;
}

export interface SelectOptions {
  label: string;
  value: string;
  options: Option[];
  hint?: string;
  disabled?: boolean;
  onChange: (value: string) => void;
}

export function selectField(options: SelectOptions): Control<HTMLSelectElement> & { setOptions: (items: Option[], value: string) => void } {
  const id = nextId("select");
  const select = h("select", { class: "field", attrs: { id }, on: { change: () => options.onChange(select.value) } });
  const apply = (items: Option[], value: string) => {
    select.replaceChildren(
      ...items.map((item) =>
        h("option", { text: item.label, attrs: { value: item.value, selected: item.value === value ? "" : undefined } }),
      ),
    );
    select.value = value;
  };
  apply(options.options, options.value);
  select.disabled = options.disabled ?? false;
  const hint = hintLine(options.hint);
  hint.id = `${id}-hint`;
  select.setAttribute("aria-describedby", hint.id);
  const root = h(
    "div",
    { class: "field-group" },
    h("label", { class: "field-label", text: options.label, attrs: { for: id } }),
    h("div", { class: "select-field" }, select, icon("chevron-down", "icon select-field__chevron")),
    hint,
  );
  return {
    root,
    input: select,
    set: (value) => {
      select.value = value;
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
    setOptions: apply,
  };
}

export interface ToggleControl {
  root: HTMLElement;
  input: HTMLInputElement;
  set: (checked: boolean) => void;
  setHint: (text: string, kind?: "hint" | "error" | "ok") => void;
}

export function toggleRow(options: { title: string; note?: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void }): ToggleControl {
  const id = nextId("switch");
  const input = h("input", {
    class: "switch",
    attrs: { id, type: "checkbox", role: "switch", checked: options.checked ? "" : undefined },
    on: {
      change: () => options.onChange(input.checked),
    },
  });
  if (options.disabled) {
    input.disabled = true;
  }
  const hint = hintLine("");
  hint.id = `${id}-hint`;
  const track = h("span", { class: "switch-track" }, input);
  const root = h(
    "label",
    { class: "switch-row", attrs: { for: id, "aria-describedby": hint.id } },
    h(
      "span",
      { class: "switch-row__text" },
      h("span", { class: "switch-row__title", text: options.title }),
      options.note ? h("span", { class: "switch-row__note", text: options.note }) : null,
      hint,
    ),
    track,
  );
  return {
    root,
    input,
    set: (checked) => {
      input.checked = checked;
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
  };
}

export function segmented(options: { label: string; value: string; options: Option[]; onChange: (value: string) => void }): Control<HTMLInputElement> {
  const name = nextId("segmented");
  const group = h(
    "fieldset",
    { class: "segmented", attrs: { role: "radiogroup", "aria-label": options.label } },
    ...options.options.map((item) =>
      h(
        "label",
        {},
        h("input", { attrs: { type: "radio", name, value: item.value, checked: item.value === options.value ? "" : undefined }, on: { change: () => options.onChange(item.value) } }),
        h("span", { text: item.label }),
      ),
    ),
  );
  const hint = hintLine("");
  const root = h("div", { class: "field-group" }, h("span", { class: "field-label", text: options.label }), group, hint);
  return {
    root,
    input: group.querySelector("input") as HTMLInputElement,
    set: (value) => {
      for (const radio of group.querySelectorAll<HTMLInputElement>("input")) {
        radio.checked = radio.value === value;
      }
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
  };
}

export interface RangeControl {
  root: HTMLElement;
  input: HTMLInputElement;
  set: (value: number) => void;
  setHint: (text: string, kind?: "hint" | "error" | "ok") => void;
}

export function rangeField(options: { label: string; min: number; max: number; step: number; value: number; format?: (value: number) => string; hint?: string; onChange: (value: number) => void }): RangeControl {
  const id = nextId("range");
  const valueLabel = h("span", { class: "range-value", attrs: { "aria-hidden": "true" } });
  const show = (value: number) => {
    valueLabel.textContent = options.format ? options.format(value) : String(value);
  };
  const input = h("input", {
    class: "range",
    attrs: { id, type: "range", min: options.min, max: options.max, step: options.step },
    on: {
      input: () => {
        show(Number(input.value));
        options.onChange(Number(input.value));
      },
    },
  });
  input.value = String(options.value);
  show(options.value);
  const hint = hintLine(options.hint);
  hint.id = `${id}-hint`;
  input.setAttribute("aria-describedby", hint.id);
  const root = h("div", { class: "field-group" }, h("label", { class: "field-label", text: options.label, attrs: { for: id } }), h("div", { class: "range-row" }, input, valueLabel), hint);
  return {
    root,
    input,
    set: (value) => {
      input.value = String(value);
      show(value);
    },
    setHint: (text, kind = "hint") => setHintKind(hint, text, kind),
  };
}

export function button(label: string, options: { variant?: "primary" | "secondary" | "quiet" | "danger" | "danger-quiet"; iconName?: IconName; onClick: () => void; disabled?: boolean; type?: "button" | "submit" }): HTMLButtonElement {
  const button = h("button", {
    class: `btn btn--${options.variant ?? "secondary"}`,
    attrs: { type: options.type ?? "button", disabled: options.disabled ? "" : undefined },
    on: { click: () => options.onClick() },
  });
  if (options.iconName) {
    button.append(icon(options.iconName));
  }
  button.append(h("span", { class: "btn-label", text: label }));
  return button;
}

export function iconButton(name: IconName, label: string, onClick: () => void, options: { pressed?: boolean; tip?: string; accent?: boolean; disabled?: boolean } = {}): HTMLButtonElement {
  const button = h("button", {
    class: `icon-btn${options.accent ? " icon-btn--accent" : ""}`,
    attrs: {
      type: "button",
      "aria-label": label,
      "data-tip": options.tip,
      "aria-pressed": options.pressed === undefined ? undefined : String(options.pressed),
      disabled: options.disabled ? "" : undefined,
    },
    on: { click: () => onClick() },
  });
  button.append(icon(name));
  return button;
}

/** Кнопка с состоянием загрузки: подпись остаётся, рядом появляется спиннер. */
export function busy(button: HTMLButtonElement, isBusy: boolean, label: string): void {
  button.setAttribute("aria-busy", String(isBusy));
  button.disabled = isBusy;
  const text = button.querySelector(".btn-label");
  button.querySelector(".icon--spin")?.remove();
  if (text) {
    text.textContent = label;
    if (isBusy) {
      text.before(icon("loader-circle", "icon icon--spin"));
    }
  }
}

export interface NumberFieldOptions {
  label: string;
  /** `null` — значение не задано, поле пустое. */
  value: number | null;
  min?: number;
  max?: number;
  step?: number;
  placeholder?: string;
  hint?: string;
  /** Вызывается только с числом в пределах или с `null` (поле очищено). */
  onChange: (value: number | null) => void;
}

const parseNumber = (text: string): number | null => {
  const trimmed = text.trim();
  if (!trimmed) {
    return null;
  }
  const parsed = Number(trimmed.replace(",", "."));
  return Number.isFinite(parsed) ? parsed : Number.NaN;
};

/** Числовое поле: запятая считается десятичным разделителем, выход за пределы — ошибка под полем. */
export function numberField(options: NumberFieldOptions): Control<HTMLInputElement> {
  const bounds = options.min !== undefined && options.max !== undefined ? ` от ${options.min} до ${options.max}` : options.min !== undefined ? ` не меньше ${options.min}` : options.max !== undefined ? ` не больше ${options.max}` : "";
  const message = `Введите число${bounds}.`;
  const inside = (value: number) => (options.min === undefined || value >= options.min) && (options.max === undefined || value <= options.max);
  const control = textField({
    label: options.label,
    value: options.value === null ? "" : String(options.value),
    type: "number",
    multiline: false,
    placeholder: options.placeholder,
    hint: options.hint,
    autocomplete: "off",
    attrs: { min: options.min, max: options.max, step: options.step ?? "any" },
    onInput: (text) => {
      const parsed = parseNumber(text);
      if (parsed === null) {
        control.setHint(options.hint ?? "", "hint");
        control.input.removeAttribute("aria-invalid");
        options.onChange(null);
        return;
      }
      if (Number.isNaN(parsed) || !inside(parsed)) {
        control.setHint(message, "error");
        control.input.setAttribute("aria-invalid", "true");
        return;
      }
      control.setHint(options.hint ?? "", "hint");
      control.input.removeAttribute("aria-invalid");
      options.onChange(parsed);
    },
    onBlur: (text) => {
      const parsed = parseNumber(text);
      if (parsed !== null && !Number.isNaN(parsed) && inside(parsed)) {
        control.set(String(Number(parsed.toPrecision(6))));
      }
    },
  });
  return control;
}

export function heading(title: string, description?: string): HTMLElement {
  return h("div", { class: "section-head" }, h("h2", { text: title }), description ? h("p", { class: "section-lead", text: description }) : null);
}

/** Строка с несколькими полями в ряд. */
export function row(...controls: Array<{ root: HTMLElement } | HTMLElement>): HTMLElement {
  return h("div", { class: "field-row" }, ...controls.map((item) => ("root" in item ? item.root : item)));
}
