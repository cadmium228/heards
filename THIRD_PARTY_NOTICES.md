# Сторонние компоненты

Перечень сторонних моделей, библиотек и ресурсов, которые использует heards. Лицензии указаны по метаданным пакетов и файлам в репозиториях на момент проверки (декабрь 2026).

## Модели и данные

| Компонент | Лицензия | Источник |
|---|---|---|
| GigaAM v4 / GigaAM Multilingual v2 (веса) | MIT; части энкодера — Apache-2.0 (LICENSE, LICENSE-APACHE-2.0 и NOTICE входят в пакет) | [ai-sage/GigaAM-v4](https://huggingface.co/ai-sage/GigaAM-v4), оригинальный код — [salute-developers/GigaAM](https://github.com/salute-developers/GigaAM) |
| ONNX-пакеты GigaAM (конвертация и квантование) | MIT; части энкодера — Apache-2.0, адаптированы из работ Xiaomi Corp., Daniel Povey и Zengwei Yao | [ai-babai/gigaam-v4-onnx](https://huggingface.co/ai-babai/gigaam-v4-onnx), [ai-babai/gigaam-multilingual-v2-onnx](https://huggingface.co/ai-babai/gigaam-multilingual-v2-onnx) |
| openWakeWord: код | Apache-2.0 | [dscripka/openWakeWord](https://github.com/dscripka/openWakeWord) |
| openWakeWord: готовые модели (мел-спектрограмма, эмбеддинги, классификаторы Hey Jarvis / Hey Mycroft / Alexa) | **CC BY-NC-SA 4.0** — только некоммерческое использование, с указанием авторства и на тех же условиях | [openWakeWord releases v0.5.1](https://github.com/dscripka/openWakeWord/releases/tag/v0.5.1) |
| Модель речевых эмбеддингов Google (лежит в основе openWakeWord) | Apache-2.0 | [tfhub.dev/google/speech_embedding/1](https://tfhub.dev/google/speech_embedding/1) |
| `aria-wake` openWakeWord (движок wake word) | Apache-2.0 | [Farhad-Shabani/aria](https://github.com/Farhad-Shabani/aria), [crates.io](https://crates.io/crates/aria-wake) |

Внимание: пакеты GigaAM и готовые модели openWakeWord скачиваются приложением из указанных источников по явному действию пользователя. Вместе с приложением веса моделей не поставляются.

## Сервисы

| Сервис | Условия | Что уходит наружу |
|---|---|---|
| Выбранный LLM-провайдер (OpenAI, Anthropic, Gemini или совместимый сервер) | условия провайдера и его лицензия на модель | история чата, системный промпт |
| Fish Audio (синтез речи) | [условия Fish Audio](https://fish.audio/terms/); сервис и товарные знаки принадлежат правообладателям | текст озвучиваемых ответов, инструкция для голоса |
| DuckDuckGo (веб-поиск агента) | [политика DuckDuckGo](https://duckduckgo.com/privacy) | поисковые запросы при вызове `web_search` |
| RustXNG (встроенный локальный поиск) | **AGPL-3.0-or-later**, исходный код: [sahenjp/RustXNG](https://github.com/sahenjp/RustXNG); бинарник и тексты лицензий лежат в `src-tauri/resources` | поисковые запросы уходят движкам, которые выбирает RustXNG; страницы скачиваются локально |

heards использует публичное API Fish Audio напрямую. Настройки синтеза и клиент не связаны с другими приложениями автора и не читают их данные.

## Rust

Перечислены прямые зависимости; транзитивные — с теми же лицензиями в своих пакетах. Все лицензии разрешают использование в закрытых и открытых приложениях при сохранении уведомлений.

| Пакет | Лицензия |
|---|---|
| `tauri`, `tauri-plugin-dialog`, `tauri-plugin-opener`, `tauri-plugin-autostart` | Apache-2.0 OR MIT |
| `ort` (привязки ONNX Runtime) | MIT OR Apache-2.0 |
| `ONNX Runtime` | MIT |
| `cpal` | Apache-2.0 |
| `earshot` (детектор речи) | MIT OR Apache-2.0 |
| `nnnoiseless` (шумоподавление RNNoise на Rust) | BSD-3-Clause |
| `aria-wake`, `aria-kit` (движок wake word) | Apache-2.0 |
| `tauri-plugin-global-shortcut` (горячая клавиша) | Apache-2.0 OR MIT |
| `regex` (разбор поиска и HTML-страниц) | MIT OR Apache-2.0 |
| RNNoise (алгоритм и модель) | BSD-3-Clause, [xiph/rnnoise](https://github.com/xiph/rnnoise) |
| `realfft` | MIT |
| `reqwest`, `sha2`, `log`, `serde`, `serde_json`, `chrono`, `uuid`, `base64`, `futures-util`, `anyhow`, `thiserror`, `keyring` | MIT OR Apache-2.0 (у `uuid` порядок обратный) |
| `tokio` | MIT |
| `zip` | MIT |

В `src-tauri/vendor` лежат копии `aria-wake` и `aria-primitives` с минимальными правками: Windows-сборка без Unix-модулей и приём официальных openWakeWord-классификаторов с другим именем выходного тензора. Обе копии распространяются по Apache-2.0, файлы лицензий лежат рядом с ними.

## Интерфейс

| Ресурс | Лицензия | Источник |
|---|---|---|
| Onest (шрифт) | SIL Open Font License 1.1 | [fonts.google.com/specimen/Onest](https://fonts.google.com/specimen/Onest), пакет `@fontsource-variable/onest` |
| Geist Mono (шрифт) | SIL Open Font License 1.1 | [vercel.com/font](https://vercel.com/font), пакет `@fontsource-variable/geist-mono` |
| Lucide (значки) | ISC | [lucide.dev](https://lucide.dev), пакет `lucide-static` |
| markdown-it | MIT | [markdown-it.github.io](https://markdown-it.github.io) |
| DOMPurify | MPL-2.0 OR Apache-2.0 | [cure53/DOMPurify](https://github.com/cure53/DOMPurify) |
| RefractGL (Liquid Glass для кнопок) | MIT | [cadmium228/RefractGL](https://github.com/cadmium228/RefractGL), файл `public/refractgl.js`, лицензия рядом — `public/RefractGL-LICENSE` |
| `@tauri-apps/api` | Apache-2.0 OR MIT | [tauri.app](https://tauri.app) |

Лицензии шрифтов и Lucide допускают использование и встраивание в приложение; файлы лицензий доступны в пакетах соответствующих шрифтов и наборов значков.
