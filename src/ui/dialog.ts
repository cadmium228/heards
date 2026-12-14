/** Модальные диалоги на нативном <dialog>: фокус удерживается, Esc и возврат
 * фокуса на кнопку открытия работают из коробки. Панель плотная, на затемнении. */

import { h, nextId } from "../lib/dom";
import { icon } from "../lib/icons";

export type ButtonVariant = "primary" | "secondary" | "quiet" | "danger";

export interface DialogAction {
  label: string;
  variant?: ButtonVariant;
  /** Значение, которое получит вызвавший код. По умолчанию — надпись кнопки. */
  value?: string | null;
  /** Закрыть диалог после нажатия (по умолчанию — да). */
  close?: boolean;
  /** Действие перед закрытием; на его время кнопка занята. */
  run?: () => void | Promise<void>;
}

export interface DialogOptions {
  title: string;
  lead?: string;
  content?: Node;
  actions: DialogAction[];
  wide?: boolean;
  /** Закрывать по щелчку на затемнении (по умолчанию да). */
  dismissOnScrim?: boolean;
}

export interface DialogHandle {
  element: HTMLDialogElement;
  /** Результат: значение нажатой кнопки или `null`, если диалог просто закрыли. */
  closed: Promise<string | null>;
  close: (value?: string | null) => void;
  /** Блокирует все кнопки, пока идёт длительное действие. */
  setBusy: (busy: boolean) => void;
}

export function openDialog(options: DialogOptions): DialogHandle {
  const titleId = nextId("dialog-title");
  const dialog = h("dialog", { class: options.wide ? "dialog dialog--wide" : "dialog", attrs: { "aria-labelledby": titleId } });
  const closeButton = h("button", { class: "icon-btn", attrs: { type: "button", "aria-label": "Закрыть" } }, icon("x"));

  let settle: (value: string | null) => void = () => {};
  const closed = new Promise<string | null>((resolve) => {
    settle = resolve;
  });

  const close = (value: string | null = null) => {
    if (dialog.open) {
      dialog.close(value ?? "");
    }
  };
  closeButton.addEventListener("click", () => close());

  const buttons: HTMLButtonElement[] = [];
  const actions = h("div", { class: "dialog__actions" });
  for (const action of options.actions) {
    const button = h("button", {
      class: `btn btn--${action.variant ?? "secondary"}`,
      text: action.label,
      attrs: { type: "button" },
    });
    button.addEventListener("click", () => {
      void (async () => {
        if (action.run) {
          button.setAttribute("aria-busy", "true");
          button.disabled = true;
          try {
            await action.run();
          } finally {
            button.removeAttribute("aria-busy");
            button.disabled = false;
          }
        }
        if (action.close !== false) {
          close(action.value === undefined ? action.label : action.value);
        }
      })();
    });
    buttons.push(button);
    actions.append(button);
  }

  dialog.append(
    h(
      "div",
      { class: "dialog__header" },
      h("div", {}, h("h2", { attrs: { id: titleId }, text: options.title }), options.lead ? h("p", { class: "dialog__lead", text: options.lead }) : null),
      closeButton,
    ),
    options.content ?? h("div"),
    actions,
  );
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  dialog.addEventListener("click", (event) => {
    // Щелчок по самому элементу диалога — это щелчок по затемнению за пределами панели.
    if (event.target === dialog && options.dismissOnScrim !== false) {
      close();
    }
  });
  dialog.addEventListener("close", () => {
    settle(dialog.returnValue || null);
    dialog.remove();
  });

  document.body.append(dialog);
  dialog.showModal();
  const first = dialog.querySelector<HTMLElement>("input:not([type=hidden]), textarea, select");
  (first ?? buttons[buttons.length - 1] ?? closeButton).focus();

  return {
    element: dialog,
    closed,
    close,
    setBusy: (busy: boolean) => {
      for (const button of [...buttons, closeButton]) {
        button.disabled = busy;
      }
    },
  };
}

/** Диалог с одним текстовым полем. Возвращает введённое значение или `null`. */
export function promptText(options: { title: string; label: string; value?: string; confirmLabel: string; maxLength?: number }): Promise<string | null> {
  const inputId = nextId("prompt");
  const input = h("input", {
    class: "field",
    attrs: { type: "text", value: options.value ?? "", maxlength: options.maxLength, autocomplete: "off", spellcheck: "false" },
  });
  const submit = () => dialog.close(input.value.trim() || null);
  const dialog = openDialog({
    title: options.title,
    content: h(
      "div",
      { class: "field-group" },
      h("label", { class: "field-label", text: options.label, attrs: { for: inputId } }),
      h("div", { class: "field-shell" }, input),
    ),
    actions: [{ label: "Отмена", value: null }, { label: options.confirmLabel, variant: "primary", run: submit, close: false }],
  });
  input.id = inputId;
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      submit();
    }
  });
  input.select();
  return dialog.closed;
}

/** Подтверждение необратимого действия. Фокус сразу на отмене. */
export function confirmDialog(options: { title: string; message: string; confirmLabel: string }): Promise<boolean> {
  const dialog = openDialog({
    title: options.title,
    content: h("p", { text: options.message }),
    actions: [{ label: "Отмена", value: "cancel" }, { label: options.confirmLabel, variant: "danger", value: "confirm" }],
  });
  dialog.element.querySelector<HTMLButtonElement>(".dialog__actions .btn")?.focus();
  return dialog.closed.then((value) => value === "confirm");
}
