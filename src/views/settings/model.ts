/** Модель: провайдеры, ключи, адреса, выбор модели и параметры ответа. */

import { h } from "../../lib/dom";
import { plural } from "../../lib/format";
import { icon, type IconName } from "../../lib/icons";
import { call } from "../../lib/ipc";
import { settings } from "../../lib/settingsDraft";
import { store } from "../../lib/store";
import type { Protocol, Provider, SecretStatus, Settings } from "../../lib/types";
import { busy, button, comboField, heading, numberField, row, secretField, segmented, selectField, textField, toggleRow } from "../../ui/controls";
import { confirmDialog, openDialog } from "../../ui/dialog";
import { toast, toastError } from "../../ui/toast";
import type { Section } from "./section";

const PROTOCOLS = [
  { value: "openai", label: "OpenAI-совместимый" },
  { value: "anthropic", label: "Anthropic" },
  { value: "gemini", label: "Gemini" },
];

/** Адрес, который подставляется новому провайдеру и при смене протокола. */
const DEFAULT_BASE: Record<Protocol, string> = {
  openai: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com",
  gemini: "https://generativelanguage.googleapis.com",
};

const NO_KEY: SecretStatus = { present: false, persisted: false };

const activeProvider = (current: Settings | null): Provider | undefined =>
  current?.llm.providers.find((provider) => provider.id === current.llm.activeProvider);

/** Меняет активного провайдера в черновике. */
const patchActive = (section: Section, change: (provider: Provider) => void): void => {
  section.change((draft) => {
    const provider = draft.llm.providers.find((item) => item.id === draft.llm.activeProvider);
    if (provider) {
      change(provider);
    }
  });
};

/** Строка результата под кнопками. */
function statusLine(kind: "ok" | "error" | "info", iconName: IconName, text: string): HTMLElement {
  return h("div", { class: `status-line status-line--${kind}` }, icon(iconName), h("span", { class: "status-line__text", text }));
}

export function buildModel(section: Section): Node {
  const page = h("div", { class: "settings-page" });
  page.append(
    heading("Модель", "Кто отвечает на сообщения. Ключ хранится в хранилище учётных данных Windows, а не в файле настроек."),
    providerCard(section),
    modelCard(section),
    parametersCard(section),
  );
  return page;
}

/* ---- Провайдер ---- */

function providerCard(section: Section): HTMLElement {
  const editor = h("div", { class: "card__body provider-editor", attrs: { id: "provider-panel", role: "tabpanel", "aria-label": "Настройки провайдера" } });
  const tabs = h("div", { class: "chip-row", attrs: { role: "tablist", "aria-label": "Провайдеры" } });

  const renderTabs = () => {
    const current = section.current;
    tabs.replaceChildren(
      ...current.llm.providers.map((provider) =>
        h(
          "button",
          {
            class: "chip",
            attrs: { type: "button", role: "tab", "aria-selected": String(provider.id === current.llm.activeProvider), "aria-controls": "provider-panel" },
            on: {
              click: () =>
                section.change((draft) => {
                  draft.llm.activeProvider = provider.id;
                }),
            },
          },
          provider.name.trim() || "Провайдер",
        ),
      ),
      h(
        "button",
        {
          class: "chip chip--add",
          attrs: { type: "button", "aria-label": "Добавить провайдера", "data-tip": "Добавить провайдера" },
          on: {
            click: () => void addProvider(section),
          },
        },
        icon("plus"),
      ),
    );
  };

  tabs.addEventListener("keydown", (event) => {
    if (!(event instanceof KeyboardEvent) || (event.key !== "ArrowRight" && event.key !== "ArrowLeft")) {
      return;
    }
    const ids = section.current.llm.providers.map((provider) => provider.id);
    if (ids.length < 2) {
      return;
    }
    event.preventDefault();
    const step = event.key === "ArrowRight" ? 1 : -1;
    const next = ids[(ids.indexOf(section.current.llm.activeProvider) + step + ids.length) % ids.length];
    section.change((draft) => {
      draft.llm.activeProvider = next;
    });
    tabs.querySelectorAll<HTMLButtonElement>('[role="tab"]')[ids.indexOf(next)]?.focus();
  });

  const renderEditor = () => {
    const provider = activeProvider(section.current);
    editor.replaceChildren();
    if (provider) {
      editor.append(providerEditor(section, provider));
    }
  };

  section.watch(
    (state) => state.settings?.llm.providers.map((provider) => `${provider.id}:${provider.name.trim()}`).join("\n") ?? "",
    renderTabs,
  );
  section.watch(
    (state) => state.settings?.llm.activeProvider ?? "",
    () => {
      renderTabs();
      renderEditor();
    },
  );
  renderTabs();
  renderEditor();

  return h("section", { class: "card" }, h("h3", { class: "card__title", text: "Провайдер" }), tabs, editor);
}

async function addProvider(section: Section): Promise<void> {
  const name = textField({ label: "Название", placeholder: "Например, OpenRouter", autocomplete: "off" });
  const protocol = segmented({ label: "Протокол", value: "openai", options: PROTOCOLS, onChange: () => undefined });
  const dialog = openDialog({
    title: "Новый провайдер",
    lead: "OpenAI, Anthropic, Gemini или любой совместимый сервер — локальный в том числе.",
    content: h("div", { class: "dialog__body" }, name.root, protocol.root),
    actions: [{ label: "Отмена", value: null }, { label: "Добавить", variant: "primary", value: "add" }],
  });
  if ((await dialog.closed) !== "add") {
    return;
  }
  const title = name.input.value.trim() || "Провайдер";
  const kind = (protocol.input.value || "openai") as Protocol;
  section.change((draft) => {
    const provider: Provider = {
      id: crypto.randomUUID(),
      name: title,
      protocol: kind,
      baseUrl: DEFAULT_BASE[kind],
      models: [],
      customHeaders: [],
      verifyTLS: true,
    };
    draft.llm.providers.push(provider);
    draft.llm.activeProvider = provider.id;
  });
}

async function removeProvider(section: Section, provider: Provider): Promise<void> {
  const only = section.current.llm.providers.length === 1;
  const confirmed = await confirmDialog({
    title: "Удалить провайдера?",
    message: only
      ? `«${provider.name.trim() || "Провайдер"}» — единственный провайдер. Пока вы не добавите другого, модели не смогут отвечать. Это нельзя отменить.`
      : `«${provider.name.trim() || "Провайдер"}» и его сохранённый ключ будут удалены. Это нельзя отменить.`,
    confirmLabel: "Удалить провайдера",
  });
  if (!confirmed) {
    return;
  }
  try {
    await call("forget_llm_key", { providerId: provider.id });
  } catch {
    // Ключа могло и не быть.
  }
  section.change((draft) => {
    draft.llm.providers = draft.llm.providers.filter((item) => item.id !== provider.id);
    if (draft.llm.activeProvider === provider.id) {
      draft.llm.activeProvider = draft.llm.providers[0]?.id ?? "";
    }
  });
  store.patch((state) => {
    const secrets = { ...state.secrets };
    delete secrets[provider.id];
    return { secrets };
  });
}

function providerEditor(section: Section, provider: Provider): HTMLElement {
  const id = provider.id;

  const name = textField({
    label: "Название",
    value: provider.name,
    placeholder: "Как провайдер называется у вас",
    autocomplete: "off",
    onInput: (value) => patchActive(section, (target) => (target.name = value)),
  });

  const protocol = segmented({
    label: "Протокол",
    value: provider.protocol,
    options: PROTOCOLS,
    onChange: (value) => {
      const kind = value as Protocol;
      section.change((draft) => {
        const target = draft.llm.providers.find((item) => item.id === draft.llm.activeProvider);
        if (!target) {
          return;
        }
        // Стандартный адрес прежнего протокола меняем на стандартный адрес нового; свой не трогаем.
        if (!target.baseUrl.trim() || Object.values(DEFAULT_BASE).includes(target.baseUrl)) {
          target.baseUrl = DEFAULT_BASE[kind];
        }
        target.protocol = kind;
      });
    },
  });

  const base = textField({
    label: "Base URL",
    value: provider.baseUrl,
    placeholder: DEFAULT_BASE[provider.protocol],
    hint: "Адрес API. OpenAI-совместимому адресу без /v1 оно добавится само.",
    autocomplete: "off",
    spellcheck: false,
    onInput: (value) => patchActive(section, (target) => (target.baseUrl = value)),
  });

  /* --- Ключ: в черновик настроек не попадает, только в хранилище --- */

  const typedKeys = typedKeysFor(section);
  const keyHint = (): { text: string; kind: "hint" | "error" | "ok" } => {
    const status = store.get().secrets[id] ?? NO_KEY;
    if (status.present) {
      return status.persisted
        ? { text: "Ключ сохранён в хранилище учётных данных Windows.", kind: "ok" }
        : { text: "Ключ действует до закрытия приложения. Сохраните его, чтобы не вводить заново.", kind: "hint" };
    }
    return { text: "Ключ API провайдера. Локальному серверу без авторизации ключ не нужен.", kind: "hint" };
  };

  const key = secretField({
    label: "API-ключ",
    placeholder: "sk-…",
    hint: keyHint().text,
    onInput: (value) => {
      typedKeys.set(id, value.trim());
      saveKey.disabled = !value.trim();
    },
  });
  key.input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      saveKey.click();
    }
  });
  key.setHint(keyHint().text, keyHint().kind);

  let remember = true;
  const rememberToggle = toggleRow({
    title: "Запомнить ключ",
    note: "В хранилище учётных данных Windows (Credential Manager). Без этого ключ живёт до закрытия приложения.",
    checked: remember,
    onChange: (checked) => {
      remember = checked;
    },
  });

  const removeKey = button("Удалить ключ", {
    variant: "danger-quiet",
    onClick: () => {
      call<SecretStatus>("forget_llm_key", { providerId: id })
        .then((status) => {
          store.patch((state) => ({ secrets: { ...state.secrets, [id]: status } }));
          removeKey.hidden = true;
          const hint = keyHint();
          key.setHint(hint.text, hint.kind);
          toast("Ключ удалён.", "info");
        })
        .catch(toastError);
    },
  });
  removeKey.hidden = !(store.get().secrets[id] ?? NO_KEY).present;

  const saveKey = button("Сохранить ключ", {
    variant: "secondary",
    iconName: "key-round",
    disabled: !typedKeys.get(id),
    onClick: () => {
      const value = typedKeys.get(id);
      if (!value) {
        return;
      }
      busy(saveKey, true, "Сохраняю…");
      call<SecretStatus>("set_llm_key", { providerId: id, apiKey: value, remember })
        .then((status) => {
          typedKeys.set(id, "");
          key.set("");
          key.setHint(keyHint().text, "ok");
          store.patch((state) => ({ secrets: { ...state.secrets, [id]: status } }));
          removeKey.hidden = !status.present;
          toast(status.persisted ? "Ключ сохранён." : "Ключ принят — до закрытия приложения.", "success");
        })
        .catch(toastError)
        .finally(() => {
          busy(saveKey, false, "Сохранить ключ");
          saveKey.disabled = true;
        });
    },
  });

  const tls = toggleRow({
    title: "Проверять сертификат TLS",
    note: "Выключайте только для локального сервера с самоподписанным сертификатом.",
    checked: provider.verifyTLS,
    onChange: (checked) => patchActive(section, (target) => (target.verifyTLS = checked)),
  });

  const remove = button("Удалить провайдера…", {
    variant: "danger-quiet",
    onClick: () => void removeProvider(section, provider),
  });

  section.bind((saved) => {
    const target = activeProvider(saved);
    if (target?.id !== id) {
      return;
    }
    name.set(target.name);
    base.set(target.baseUrl);
    protocol.set(target.protocol);
    tls.set(target.verifyTLS);
  });

  return h(
    "div",
    { class: "stack" },
    name.root,
    protocol.root,
    base.root,
    key.root,
    h("div", { class: "button-row" }, saveKey, removeKey),
    rememberToggle.root,
    customHeaders(section),
    tls.root,
    h("div", { class: "card__footer" }, remove),
  );
}

/** Введённые, но ещё не сохранённые ключи — по идентификатору провайдера. */
const pendingKeys = new WeakMap<Section, Map<string, string>>();
const typedKeysFor = (section: Section): Map<string, string> => {
  let keys = pendingKeys.get(section);
  if (!keys) {
    keys = new Map();
    pendingKeys.set(section, keys);
  }
  return keys;
};

/** Заголовки, которые уходят с каждым запросом к провайдеру. */
function customHeaders(section: Section): HTMLElement {
  const rows = h("div", { class: "header-rows" });
  const count = h("span", { class: "disclosure__count" });
  let rendered = "";

  const render = () => {
    const target = activeProvider(section.current);
    if (!target) {
      return;
    }
    count.textContent = target.customHeaders.length ? String(target.customHeaders.length) : "";
    // Перерисовываем только при смене провайдера или числа строк, чтобы не рвать ввод.
    const stamp = `${target.id}:${target.customHeaders.length}`;
    if (rendered === stamp) {
      return;
    }
    rendered = stamp;
    rows.replaceChildren(
      ...target.customHeaders.map((header, index) => {
        const key = textField({
          label: "Заголовок",
          value: header.key,
          placeholder: "X-Title",
          autocomplete: "off",
          spellcheck: false,
          onInput: (value) => patchActive(section, (provider) => (provider.customHeaders[index].key = value)),
        });
        const value = textField({
          label: "Значение",
          value: header.value,
          autocomplete: "off",
          spellcheck: false,
          onInput: (text) => patchActive(section, (provider) => (provider.customHeaders[index].value = text)),
        });
        const remove = h(
          "div",
          { class: "header-row__remove" },
          h(
            "button",
            {
              class: "icon-btn",
              attrs: { type: "button", "aria-label": `Удалить заголовок ${index + 1}` },
              on: {
                click: () => patchActive(section, (provider) => provider.customHeaders.splice(index, 1)),
              },
            },
            icon("x"),
          ),
        );
        return h("div", { class: "header-row", attrs: { role: "group", "aria-label": `Заголовок ${index + 1}` } }, key.root, value.root, remove);
      }),
    );
  };

  section.watch(
    (state) => {
      const target = activeProvider(state.settings);
      return target ? `${target.id}:${target.customHeaders.length}` : "";
    },
    render,
  );
  render();

  return h(
    "details",
    { class: "disclosure" },
    h("summary", {}, icon("sliders-horizontal", "icon"), h("span", { text: "Свои заголовки" }), count),
    h(
      "div",
      { class: "disclosure__body" },
      h("p", { class: "field-hint", text: "Например, HTTP-Referer и X-Title для OpenRouter." }),
      rows,
      button("Добавить заголовок", {
        variant: "quiet",
        iconName: "plus",
        onClick: () => patchActive(section, (provider) => provider.customHeaders.push({ key: "", value: "" })),
      }),
    ),
  );
}

/* ---- Модель ---- */

function modelCard(section: Section): HTMLElement {
  const typedKeys = typedKeysFor(section);

  const fill = () => {
    const known = activeProvider(section.current)?.models ?? [];
    const chosen = section.current.llm.model.trim();
    model.setOptions([chosen, ...known].filter(Boolean));
  };

  const model = comboField({
    label: "Модель",
    value: section.current.llm.model,
    placeholder: "Например, gpt-4o-mini или claude-sonnet-4-5",
    hint: "Название модели у провайдера. Список подсказывает, но не ограничивает — можно вписать своё.",
    options: [],
    listLabel: "Показать модели провайдера",
    onInput: (value) =>
      section.change((draft) => {
        draft.llm.model = value;
      }),
  });
  section.bind((saved) => model.set(saved.llm.model));

  const result = h("div", { class: "card__result", attrs: { "aria-live": "polite" } });
  /** Провайдер для запроса: настройки на диске уже свежие, ключ — если его только что ввели. */
  const request = async () => {
    await settings.flush();
    const provider = activeProvider(section.current);
    if (!provider) {
      toast("Сначала добавьте провайдера.", "info");
      return null;
    }
    return { provider, apiKey: typedKeys.get(provider.id) || undefined };
  };

  const fetch = button("Загрузить список моделей", {
    onClick: () => void loadModels(),
  });
  const loadModels = async () => {
    const sent = await request();
    if (!sent) {
      return;
    }
    busy(fetch, true, "Загружаю…");
    try {
      const models = await call<string[]>("llm_fetch_models", sent);
      section.change((draft) => {
        const target = draft.llm.providers.find((item) => item.id === sent.provider.id);
        if (target) {
          target.models = models;
        }
        if (!draft.llm.model.trim() && models.length > 0) {
          draft.llm.model = models[0];
        }
      });
      fill();
      toast(`Провайдер отдал ${plural(models.length, ["модель", "модели", "моделей"])}.`, "success");
    } catch (error) {
      toastError(error);
    } finally {
      busy(fetch, false, "Загрузить список моделей");
    }
  };

  const test = button("Проверить соединение", {
    onClick: () => void testConnection(),
  });
  const testConnection = async () => {
    const modelId = section.current.llm.model.trim();
    if (!modelId) {
      result.replaceChildren(statusLine("error", "circle-alert", "Сначала впишите название модели — проверка обращается к ней."));
      return;
    }
    const sent = await request();
    if (!sent) {
      return;
    }
    busy(test, true, "Проверяю…");
    result.replaceChildren();
    try {
      const reply = await call<{ text: string; latencyMs: number }>("llm_test", { ...sent, model: modelId });
      result.replaceChildren(statusLine("ok", "circle-check", `Модель ответила за ${reply.latencyMs} мс: «${reply.text}»`));
    } catch (error) {
      result.replaceChildren(statusLine("error", "circle-alert", error instanceof Error ? error.message : String(error)));
    } finally {
      busy(test, false, "Проверить соединение");
    }
  };

  section.watch(
    (state) => `${state.settings?.llm.activeProvider ?? ""}\n${activeProvider(state.settings)?.models.join("\n") ?? ""}\n${state.settings?.llm.model ?? ""}`,
    fill,
  );
  fill();

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Модель" }),
    h("div", { class: "card__body stack" }, model.root, h("div", { class: "button-row" }, fetch, test), result),
  );
}

/* ---- Параметры ответа ---- */

function parametersCard(section: Section): HTMLElement {
  const start = section.current.llm;

  const prompt = textField({
    label: "Системный промпт",
    value: start.systemPrompt,
    multiline: true,
    rows: 7,
    hint: "Инструкция для модели: язык, тон, формат ответа. Действует во всех чатах.",
    onInput: (value) =>
      section.change((draft) => {
        draft.llm.systemPrompt = value;
      }),
  });

  const temperature = numberField({
    label: "Температура",
    value: start.temperature,
    min: 0,
    max: 2,
    step: 0.1,
    placeholder: "по умолчанию",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.temperature = value;
      }),
  });
  const topP = numberField({
    label: "Top-p",
    value: start.topP,
    min: 0,
    max: 1,
    step: 0.05,
    placeholder: "по умолчанию",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.topP = value;
      }),
  });
  const maxTokens = numberField({
    label: "Макс. токенов",
    value: start.maxTokens,
    min: 1,
    max: 1_000_000,
    step: 1,
    placeholder: "по умолчанию",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.maxTokens = value === null ? null : Math.round(value);
      }),
  });
  const context = numberField({
    label: "Сообщений в контексте",
    value: start.contextMessages,
    min: 0,
    max: 400,
    step: 2,
    hint: "Сколько последних сообщений модель видит. 0 — без ограничения по числу, но действует лимит символов.",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.contextMessages = Math.max(0, Math.round(value ?? 0));
      }),
  });
  const contextChars = numberField({
    label: "Символов в контексте",
    value: start.contextChars,
    min: 2_000,
    max: 65_536,
    step: 1_000,
    hint: "Верхняя граница истории в одном запросе. Старые сообщения отбрасываются, свежий вопрос остаётся.",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.contextChars = Math.max(2_000, Math.round(value ?? 12_000));
      }),
  });
  const effort = selectField({
    label: "Усилия на размышления",
    value: start.reasoningEffort ?? "",
    options: [
      { value: "", label: "По умолчанию модели" },
      { value: "low", label: "Низкие" },
      { value: "medium", label: "Средние" },
      { value: "high", label: "Высокие" },
    ],
    hint: "Для OpenAI-совместимых моделей с размышлениями. Остальные протоколы настройку не используют.",
    onChange: (value) =>
      section.change((draft) => {
        draft.llm.reasoningEffort = value || null;
      }),
  });

  const stream = toggleRow({
    title: "Потоковый вывод",
    note: "Ответ появляется по мере написания и раньше начинает озвучиваться.",
    checked: start.stream,
    onChange: (checked) =>
      section.change((draft) => {
        draft.llm.stream = checked;
      }),
  });
  const titles = toggleRow({
    title: "Придумывать названия чатов",
    note: "Модель сама озаглавит разговор после первого ответа.",
    checked: start.autoTitles,
    onChange: (checked) =>
      section.change((draft) => {
        draft.llm.autoTitles = checked;
      }),
  });

  section.bind((saved) => {
    const llm = saved.llm;
    temperature.set(llm.temperature === null ? "" : String(llm.temperature));
    topP.set(llm.topP === null ? "" : String(llm.topP));
    maxTokens.set(llm.maxTokens === null ? "" : String(llm.maxTokens));
    context.set(String(llm.contextMessages));
    contextChars.set(String(llm.contextChars));
    effort.set(llm.reasoningEffort ?? "");
    stream.set(llm.stream);
    titles.set(llm.autoTitles);
  });

  return h(
    "section",
    { class: "card" },
    h("h3", { class: "card__title", text: "Параметры ответа" }),
    h("div", { class: "card__body stack" }, prompt.root, row(temperature, topP, maxTokens), row(context, contextChars), effort.root, stream.root, titles.root),
  );
}
