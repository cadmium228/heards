/** Оформление чисел, размеров и времени по-русски. */

const NBSP = "\u00A0";

const timeFormat = new Intl.DateTimeFormat("ru-RU", { hour: "2-digit", minute: "2-digit" });
const dateFormat = new Intl.DateTimeFormat("ru-RU", { day: "numeric", month: "long" });
const fullFormat = new Intl.DateTimeFormat("ru-RU", { day: "numeric", month: "long", year: "numeric" });

function sameDay(first: Date, second: Date): boolean {
  return first.getFullYear() === second.getFullYear() && first.getMonth() === second.getMonth() && first.getDate() === second.getDate();
}

/** «14:05», «Вчера», «12 марта», «12 марта 2025». */
export function formatDay(ms: number, withTime = false): string {
  const date = new Date(ms);
  const now = new Date();
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  let label: string;
  if (sameDay(date, now)) {
    label = timeFormat.format(date);
  } else if (sameDay(date, yesterday)) {
    label = `Вчера${withTime ? `, ${timeFormat.format(date)}` : ""}`;
  } else {
    label = (date.getFullYear() === now.getFullYear() ? dateFormat : fullFormat).format(date);
    if (withTime) {
      label += `, ${timeFormat.format(date)}`;
    }
  }
  return label;
}

/** «242 МБ», «1,2 ГБ», «843 КБ». */
export function formatBytes(bytes: number): string {
  const units: Array<[number, string]> = [
    [1024 ** 3, "ГБ"],
    [1024 ** 2, "МБ"],
    [1024, "КБ"],
  ];
  for (const [size, unit] of units) {
    if (bytes >= size) {
      const value = bytes / size;
      const digits = value >= 100 || unit === "КБ" ? 0 : 1;
      return `${value.toLocaleString("ru-RU", { maximumFractionDigits: digits, minimumFractionDigits: digits })}${NBSP}${unit}`;
    }
  }
  return `${bytes}${NBSP}Б`;
}

/** «812 мс», «2,4 с». */
export function formatDuration(ms: number): string {
  if (ms < 1000) {
    return `${Math.round(ms)}${NBSP}мс`;
  }
  return `${(ms / 1000).toLocaleString("ru-RU", { maximumFractionDigits: 1, minimumFractionDigits: 1 })}${NBSP}с`;
}

export function formatPercent(received: number, total: number | null): string {
  if (!total) {
    return "";
  }
  return `${Math.min(100, Math.floor((received / total) * 100))}${NBSP}%`;
}

/** «1 модель», «2 модели», «5 моделей», «21 модель». */
export function plural(count: number, forms: [one: string, few: string, many: string]): string {
  const mod10 = count % 10;
  const mod100 = count % 100;
  const form = mod10 === 1 && mod100 !== 11 ? forms[0] : mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14) ? forms[1] : forms[2];
  return `${count} ${form}`;
}
