/** Библиотека голосов Fish Audio и клонирование своего голоса. */

import { h } from "../../lib/dom";
import { icon } from "../../lib/icons";
import { call } from "../../lib/ipc";
import { store } from "../../lib/store";
import type { Voice, VoiceFilter, VoicePage } from "../../lib/types";
import { busy, button, segmented, selectField, textField, toggleRow } from "../../ui/controls";
import { openDialog, type DialogHandle } from "../../ui/dialog";
import { toast, toastError } from "../../ui/toast";
import type { Section } from "./section";

const PAGE_SIZE = 20;

const SCOPES = [
  { value: "public", label: "Обзор" },
  { value: "mine", label: "Мои" },
  { value: "liked", label: "Нравятся" },
];

const languageName = new Intl.DisplayNames(["ru"], { type: "language" });

function cover(image: string | undefined, className: string): HTMLElement {
  const box = h("span", { class: className, attrs: { "aria-hidden": "true" } });
  if (image) {
    box.append(h("img", { attrs: { src: image, alt: "" } }));
  } else {
    box.classList.add(`${className}--empty`);
    box.append(icon("audio-lines", "icon"));
  }
  return box;
}

function hasKey(): boolean {
  if (store.get().secrets.fish?.present) {
    return true;
  }
  toast("Сначала добавьте ключ Fish Audio — библиотека голосов без него недоступна.", "info", 7000);
  return false;
}

function chooseVoice(section: Section, voice: Voice): void {
  section.change((draft) => {
    draft.tts.voiceId = voice.id;
    draft.tts.voiceTitle = voice.title;
    draft.tts.voiceCoverImage = voice.coverImage;
  });
  toast(`Голос «${voice.title}» выбран.`, "success");
}

/* ---- Библиотека ---- */

export function openVoiceLibrary(section: Section): void {
  if (!hasKey()) {
    return;
  }

  const selectedId = section.current.tts.voiceId;
  const grid = h("ul", { class: "voice-grid" });
  const sentinel = h("div", { class: "voice-library__sentinel", attrs: { "aria-hidden": "true" } });
  const status = h("div", { class: "voice-library__status", attrs: { "aria-live": "polite" } });
  const scroll = h("div", { class: "voice-library__scroll" }, grid, sentinel);

  let scope = "public";
  let query = "";
  let language = "";
  let page = 0;
  let hasMore = false;
  let loading = false;
  let sequence = 0;

  const showStatus = (kind: "skeleton" | "empty" | "error" | "more" | "done" | "", text = "") => {
    status.replaceChildren();
    status.className = `voice-library__status${kind ? ` voice-library__status--${kind}` : ""}`;
    if (kind === "skeleton") {
      status.append(...Array.from({ length: 4 }, () => h("div", { class: "skeleton voice-skeleton" })));
    } else if (kind === "error") {
      status.append(h("p", { class: "voice-library__message", text }), button("Повторить", { onClick: () => void load(true) }));
    } else if (kind) {
      status.append(h("p", { class: "voice-library__message", text }));
    }
  };

  const load = async (reset: boolean) => {
    if (loading && !reset) {
      return;
    }
    const ticket = ++sequence;
    const pageNumber = reset ? 0 : page + 1;
    if (reset) {
      grid.replaceChildren();
      showStatus("skeleton");
    } else {
      showStatus("more", "Загружаю ещё…");
    }
    loading = true;
    const filter: VoiceFilter = { scope, query, page: pageNumber, pageSize: PAGE_SIZE, languages: language ? [language] : [], tags: [], sources: [] };
    try {
      const result = await call<VoicePage>("tts_voices", { filter });
      if (ticket !== sequence) {
        return;
      }
      page = pageNumber;
      hasMore = result.hasMore;
      grid.append(...result.items.map((voice) => voiceItem(section, voice, voice.id === selectedId, dialog)));
      if (result.items.length === 0 && pageNumber === 0) {
        showStatus("empty", query ? `По запросу «${query}» голосов не нашлось. Попробуйте другое слово или язык.` : "Здесь пока нет голосов. Свои появятся после клонирования.");
      } else if (!hasMore) {
        showStatus("done", `Это все голоса: ${result.total}.`);
      } else {
        showStatus("");
      }
    } catch (error) {
      if (ticket !== sequence) {
        return;
      }
      showStatus("error", `Не удалось получить голоса. ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      if (ticket === sequence) {
        loading = false;
      }
    }
  };

  const dialog = openDialog({
    title: "Голос",
    lead: "Голос будет читать ответы. «Обзор» — публичные голоса Fish Audio, «Мои» — ваши и клонированные.",
    wide: true,
    content: h("div", { class: "voice-library" }, filters(), status, scroll),
    actions: [{ label: "Отмена" }],
  });

  function filters(): HTMLElement {
    let timer = 0;
    const search = textField({
      label: "Поиск",
      value: "",
      placeholder: "Название или описание голоса",
      autocomplete: "off",
      onInput: (value) => {
        query = value.trim();
        window.clearTimeout(timer);
        timer = window.setTimeout(() => void load(true), 300);
      },
    });
    search.input.setAttribute("type", "search");
    const tabs = segmented({
      label: "Откуда",
      value: scope,
      options: SCOPES,
      onChange: (value) => {
        scope = value;
        void load(true);
      },
    });
    const languages = selectField({
      label: "Язык",
      value: "",
      options: [{ value: "", label: "Все языки" }],
      onChange: (value) => {
        language = value;
        void load(true);
      },
    });
    call<string[]>("tts_voice_languages")
      .then((codes) => {
        languages.setOptions(
          [{ value: "", label: "Все языки" }, ...codes.map((code) => ({ value: code, label: languageName.of(code) ?? code }))],
          language,
        );
      })
      .catch(() => undefined);
    return h("div", { class: "voice-library__filters" }, search.root, h("div", { class: "voice-library__row" }, tabs.root, languages.root));
  }

  const observer = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting) && hasMore && !loading) {
        void load(false);
      }
    },
    { root: scroll, rootMargin: "240px" },
  );
  observer.observe(sentinel);
  void dialog.closed.then(() => {
    sequence += 1;
    observer.disconnect();
  });

  void load(true);
}

function voiceItem(section: Section, voice: Voice, selected: boolean, dialog: DialogHandle): HTMLElement {
  const listen = button("Послушать", {
    variant: "quiet",
    iconName: "play",
    onClick: () => {
      busy(listen, true, "Синтезирую…");
      call("tts_preview", { voiceId: voice.id })
        .catch(toastError)
        .finally(() => busy(listen, false, "Послушать"));
    },
  });
  const choose = button(selected ? "Выбран" : "Выбрать", {
    variant: "primary",
    disabled: selected,
    onClick: () => {
      chooseVoice(section, voice);
      dialog.close("choose");
    },
  });
  const meta = [...voice.languages, voice.taskCount ? `${voice.taskCount} задач` : ""].filter(Boolean).join(" · ");
  return h(
    "li",
    { class: "voice-item", dataset: { selected: String(selected) } },
    cover(voice.coverImage, "voice-item__cover"),
    h(
      "div",
      { class: "voice-item__text" },
      h("h4", { class: "voice-item__title", text: voice.title }),
      meta ? h("p", { class: "voice-item__meta", text: meta }) : null,
      voice.description ? h("p", { class: "voice-item__description", text: voice.description }) : null,
    ),
    h("div", { class: "voice-item__actions" }, listen, choose),
  );
}

/* ---- Клонирование ---- */

export function openCloneDialog(section: Section): void {
  if (!hasKey()) {
    return;
  }

  const files: string[] = [];
  const fileList = h("ul", { class: "clone-files", attrs: { "aria-label": "Файлы для клонирования" } });
  const renderFiles = () => {
    fileList.replaceChildren(
      ...files.map((path, index) =>
        h(
          "li",
          { class: "clone-files__item" },
          icon("file-audio", "icon"),
          h("span", { class: "clone-files__name", text: path.split(/[\\/]/).pop() || path, attrs: { title: path } }),
          h(
            "button",
            {
              class: "icon-btn",
              attrs: { type: "button", "aria-label": `Убрать файл ${index + 1}` },
              on: {
                click: () => {
                  files.splice(index, 1);
                  renderFiles();
                },
              },
            },
            icon("x"),
          ),
        ),
      ),
    );
    fileList.hidden = files.length === 0;
  };

  const pick = button("Выбрать файлы…", {
    iconName: "upload",
    onClick: () => {
      busy(pick, true, "Выбираю…");
      call<string[]>("tts_pick_clone_files")
        .then((picked) => {
          for (const path of picked) {
            if (!files.includes(path)) {
              files.push(path);
            }
          }
          renderFiles();
        })
        .catch(toastError)
        .finally(() => busy(pick, false, "Выбрать файлы…"));
    },
  });

  const title = textField({ label: "Название голоса", placeholder: "Например, «Мой голос»", autocomplete: "off", attrs: { maxlength: 80 } });
  const description = textField({ label: "Описание", placeholder: "Для себя: на каких записях обучен", multiline: true, rows: 2, attrs: { maxlength: 500 } });
  const enhance = toggleRow({ title: "Улучшить качество записи", note: "Fish Audio уберёт шумы и выровняет громкость.", checked: true, onChange: () => undefined });
  const sample = toggleRow({ title: "Создать пример озвучки", note: "Сразу будет что послушать в разделе «Мои».", checked: true, onChange: () => undefined });

  const dialog = openDialog({
    title: "Клонировать голос",
    lead: "Подойдёт чистая запись речи без музыки и посторонних звуков. WAV, MP3, M4A или OPUS: до 20 файлов, каждый не больше 25 МБ.",
    wide: true,
    content: h(
      "div",
      { class: "dialog__body stack" },
      h("div", { class: "field-group" }, h("span", { class: "field-label", text: "Записи голоса" }), h("div", { class: "button-row" }, pick), fileList),
      title.root,
      description.root,
      enhance.root,
      sample.root,
    ),
    actions: [
      { label: "Отмена", value: null },
      {
        label: "Создать голос",
        variant: "primary",
        close: false,
        run: async () => {
          const name = title.input.value.trim();
          if (files.length === 0) {
            toast("Выберите хотя бы одну запись голоса.", "error");
            return;
          }
          if (!name) {
            toast("Придумайте название голоса — так его будет проще найти.", "error");
            title.input.focus();
            return;
          }
          try {
            const voice = await call<Voice>("tts_clone_voice", {
              title: name,
              description: description.input.value.trim(),
              paths: files,
              enhanceAudioQuality: enhance.input.checked,
              generateSample: sample.input.checked,
            });
            chooseVoice(section, voice);
            dialog.close("clone");
          } catch (error) {
            toastError(error);
          }
        },
      },
    ],
  });
}
