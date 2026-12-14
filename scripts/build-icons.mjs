// Собирает из lucide-static ровно те значки, что нужны интерфейсу, в один TS-модуль.
// Запуск: node scripts/build-icons.mjs

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(root, "node_modules", "lucide-static", "icons");
const target = join(root, "src", "generated", "icons.ts");

export const NAMES = [
  "panel-left",
  "plus",
  "settings-2",
  "mic",
  "square",
  "arrow-up",
  "arrow-left",
  "volume-2",
  "volume-x",
  "copy",
  "check",
  "chevron-down",
  "chevron-right",
  "x",
  "trash",
  "pencil",
  "download",
  "loader-circle",
  "circle-alert",
  "circle-check",
  "info",
  "search",
  "sun",
  "moon",
  "monitor",
  "play",
  "pause",
  "refresh-cw",
  "upload",
  "bookmark",
  "folder-open",
  "file-text",
  "eye",
  "eye-off",
  "triangle-alert",
  "key-round",
  "audio-lines",
  "external-link",
  "more-horizontal",
  "file-audio",
  "refresh-ccw",
  "arrow-right",
  "message-square",
  "ear",
  "sliders-horizontal",
  "palette",
  "sparkles",
  "globe",
  "hard-drive",
  "cpu",
  "lock",
  "circle-plus",
  "mic-off",
  "heart",
  "user",
  "languages",
  "brain",
  "square-pen",
  "server",
  "zap",
];

const entries = NAMES.map((name) => {
  const svg = readFileSync(join(source, `${name}.svg`), "utf8").replace(/<!--[\s\S]*?-->/, "");
  const open = svg.indexOf(">", svg.indexOf("<svg"));
  const body = svg.slice(open + 1, svg.lastIndexOf("</svg>")).replace(/\s+/g, " ").trim();
  if (!body) {
    throw new Error(`Пустой значок: ${name}`);
  }
  return `  ${JSON.stringify(name)}: ${JSON.stringify(body)}`;
});

mkdirSync(dirname(target), { recursive: true });
writeFileSync(
  target,
  `// Создано скриптом scripts/build-icons.mjs — не редактировать.
// Значки Lucide (ISC), https://lucide.dev

export const ICONS = {
${entries.join(",\n")},
} as const;

export type IconName = keyof typeof ICONS;
`,
);
console.log(`Значки: ${NAMES.length} → ${target}`);
