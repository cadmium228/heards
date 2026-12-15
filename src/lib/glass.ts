/** Liquid Glass на кнопках и выключателях через RefractGL.
 *
 * Библиотека лежит в public/refractgl.js и грузится обычным <script> до main.
 * Все панели рисуются одним WebGL2-контекстом; фон рисуется в canvas под
 * интерфейсом и виден сквозь полупрозрачные поверхности.
 */

type GlassOptions = Record<string, unknown>;

interface GlassInstance {
  setOptions(options: GlassOptions): unknown;
  dispose(): void;
}

interface GlassConstructor {
  new (element: Element, options?: GlassOptions): GlassInstance;
  isSupported(): { webgl2: boolean; webgpu: boolean };
  configure(config: Record<string, unknown>): unknown;
  setBackdrop(source: HTMLCanvasElement, options?: Record<string, unknown>): void;
  invalidateBackdrop(): void;
}

declare global {
  interface Window {
    RefractGL?: GlassConstructor;
  }
}

const SELECTOR = [
  "button",
  ".segmented",
  ".switch-track",
  ".combo__option",
  "label.model-card__use",
  ".field-shell",
  ".combo__field",
  ".select-field",
  ".card",
  ".model-card",
  ".voice-item",
  ".msg__bubble",
  ".composer",
  ".menu",
  "dialog.dialog",
  ".toast",
  ".idea",
  ".folder-list__item",
  ".msg__tool",
  ".chat-row",
].join(", ");
const SURFACE = ".card, .model-card, .voice-item, .msg__bubble, .composer, .menu, dialog.dialog, .toast, .idea, .folder-list__item, .msg__tool, .chat-row, .field-shell, .combo__field, .select-field";
const instances = new Map<HTMLElement, GlassInstance>();
let backdropFrame = 0;
let started = false;

function darkTheme(): boolean {
  const chosen = document.documentElement.getAttribute("data-theme");
  if (chosen) {
    return chosen === "dark";
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

/** Рисует спокойный градиент: его преломляют стеклянные панели. */
function paintBackdrop(canvas: HTMLCanvasElement): void {
  const scale = Math.min(window.devicePixelRatio || 1, 1.5);
  const width = Math.max(1, Math.round(window.innerWidth * scale));
  const height = Math.max(1, Math.round(window.innerHeight * scale));
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  const context = canvas.getContext("2d");
  if (!context) {
    return;
  }
  const dark = darkTheme();
  context.setTransform(scale, 0, 0, scale, 0, 0);
  const w = window.innerWidth;
  const h = window.innerHeight;
  context.clearRect(0, 0, w, h);
  context.fillStyle = dark ? "#08080a" : "#f5f5f7";
  context.fillRect(0, 0, w, h);

  const warm = context.createRadialGradient(w * 0.84, h * 0.08, 0, w * 0.84, h * 0.08, Math.max(w, h) * 0.72);
  warm.addColorStop(0, dark ? "rgba(176, 71, 42, .52)" : "rgba(255, 172, 143, .55)");
  warm.addColorStop(0.55, dark ? "rgba(128, 52, 34, .20)" : "rgba(255, 198, 180, .22)");
  warm.addColorStop(1, "rgba(0, 0, 0, 0)");
  context.fillStyle = warm;
  context.fillRect(0, 0, w, h);

  const cool = context.createRadialGradient(w * 0.06, h * 0.92, 0, w * 0.06, h * 0.92, Math.max(w, h) * 0.62);
  cool.addColorStop(0, dark ? "rgba(86, 68, 156, .32)" : "rgba(176, 168, 232, .40)");
  cool.addColorStop(1, "rgba(0, 0, 0, 0)");
  context.fillStyle = cool;
  context.fillRect(0, 0, w, h);
}

function optionsFor(element: HTMLElement): GlassOptions {
  const height = element.offsetHeight || 40;
  const surface = element.matches(SURFACE);
  const checkHost = element.matches(".switch-track, label.model-card__use, .segmented");
  const disabled =
    element.matches(":disabled") ||
    (element.matches(".switch-track, .field-shell, .combo__field, .select-field") &&
      element.querySelector(":disabled") !== null);
  const primary =
    !disabled && element.matches(".btn--primary, .icon-btn--accent, .send-btn");
  const danger = !disabled && element.matches(".btn--danger, .btn--danger-quiet, .menu__item--danger");
  const active =
    !disabled &&
    (element.matches('[data-active="true"], [aria-current="page"], [aria-pressed="true"], [aria-selected="true"]') ||
      (checkHost && element.querySelector("input:checked") !== null));
  const hover = !disabled && element.matches(":hover");
  const dark = darkTheme();
  // Материал целиком задаёт пресет Liquid Glass · Regular (`ios` в RefractGL).
  // Здесь только форма конкретного элемента и оттенки состояний.
  const options: GlassOptions = {
    preset: "ios",
    radius: "auto",
    thickness: Math.round(Math.min(surface ? 10 : 16, Math.max(4, height * (surface ? 0.12 : 0.24)))),
    opacity: disabled ? 0.55 : 1,
  };
  if (primary) {
    options.tint = dark ? "rgba(176, 71, 42, .66)" : "rgba(150, 52, 30, .78)";
    options.adaptive = 0;
    options.contrast = 1.08;
  } else if (danger) {
    options.tint = "rgba(215, 0, 21, .48)";
    options.adaptive = 0;
    options.contrast = 1.08;
  } else if (active) {
    options.tint = dark ? "rgba(176, 71, 42, .34)" : "rgba(176, 71, 42, .20)";
  }
  if (hover && !primary && !danger) {
    options.brightness = dark ? 1.08 : 1.06;
  }
  return options;
}

function add(element: Element): void {
  if (!(element instanceof HTMLElement)) {
    return;
  }
  if (instances.has(element) || element.dataset.glass === "on") {
    return;
  }
  if (element.matches(".chat-header__name, .text-link")) {
    return;
  }
  if (element.closest("[data-no-glass]")) {
    return;
  }
  const library = window.RefractGL;
  if (!library) {
    return;
  }
  try {
    const glass = new library(element, optionsFor(element));
    element.dataset.glass = "on";
    element.classList.add("lg-host");
    element.style.setProperty("background", "transparent", "important");
    instances.set(element, glass);
    const update = () => {
      const current = instances.get(element);
      if (current) {
        current.setOptions(optionsFor(element));
      }
    };
    element.addEventListener("pointerenter", update);
    element.addEventListener("pointerleave", update);
    element.addEventListener("focusin", update);
    element.addEventListener("focusout", update);
  } catch (error) {
    console.warn("Liquid Glass: не удалось наложить стекло", error);
  }
}

function decorate(root: ParentNode): void {
  // Элемент может быть и стеклянным сам, и контейнером для вложенных кнопок.
  if (root instanceof Element && root.matches(SELECTOR)) {
    add(root);
  }
  root.querySelectorAll?.(SELECTOR).forEach(add);
}

function disposeElement(element: Element): void {
  if (!(element instanceof HTMLElement)) {
    return;
  }
  const glass = instances.get(element);
  if (!glass) {
    return;
  }
  glass.dispose();
  instances.delete(element);
  element.removeAttribute("data-glass");
  element.classList.remove("lg-host");
  element.style.removeProperty("background");
}

function disposeTree(root: Element): void {
  disposeElement(root);
  root.querySelectorAll?.(".lg-host").forEach(disposeElement);
}

function refreshOptions(): void {
  for (const [element, glass] of instances) {
    if (!element.isConnected) {
      glass.dispose();
      instances.delete(element);
      continue;
    }
    glass.setOptions(optionsFor(element));
  }
}

export function installGlass(): void {
  if (started) {
    return;
  }
  const canvas = document.getElementById("glass-backdrop");
  const library = window.RefractGL;
  if (!(canvas instanceof HTMLCanvasElement) || !library) {
    return;
  }
  if (!library.isSupported().webgl2) {
    return;
  }
  started = true;
  library.configure({
    backend: "webgl2",
    maxDpr: 1.5,
    renderScale: 1,
    backdropScale: 1,
    powerPreference: "low-power",
  });
  paintBackdrop(canvas);
  library.setBackdrop(canvas, {
    rect: () => ({ x: 0, y: 0, width: window.innerWidth, height: window.innerHeight }),
  });
  decorate(document);

  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      mutation.addedNodes.forEach((node) => {
        if (node instanceof Element) {
          decorate(node);
        }
      });
      mutation.removedNodes.forEach((node) => {
        if (node instanceof Element) {
          disposeTree(node);
        }
      });
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });

  // Состояние (выбранный чат, нажатый переключатель, checked) меняет оттенок.
  new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      if (mutation.target instanceof HTMLElement && instances.has(mutation.target)) {
        refreshOptions();
        break;
      }
    }
  }).observe(document.body, {
    attributes: true,
    subtree: true,
    attributeFilter: ["aria-current", "aria-pressed", "aria-selected", "data-active", "disabled", "checked"],
  });
  document.addEventListener("change", () => refreshOptions(), true);

  const redraw = () => {
    window.cancelAnimationFrame(backdropFrame);
    backdropFrame = window.requestAnimationFrame(() => {
      paintBackdrop(canvas);
      library.invalidateBackdrop();
      refreshOptions();
    });
  };
  window.addEventListener("resize", redraw);
  new MutationObserver(redraw).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", redraw);
}
