/** Значки Lucide: один набор на всё приложение, обводка через currentColor. */

import { ICONS, type IconName } from "../generated/icons";

export type { IconName };

const SVG_NS = "http://www.w3.org/2000/svg";

export function icon(name: IconName, className = "icon"): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.setAttribute("class", className);
  svg.innerHTML = ICONS[name];
  return svg;
}

/** Заменяет содержимое кнопки-значка, сохраняя имя и подпись. */
export function setIcon(button: Element, name: IconName): void {
  button.replaceChildren(icon(name));
}
