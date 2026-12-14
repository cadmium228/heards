/** ASCII-донат на фоне окна: медленно вращается за интерфейсом.
 *
 * Рисуется в отдельный прозрачный canvas под приложением. Панели полупрозрачные,
 * поэтому символы видны сквозь них, но не мешают читать текст.
 */

const CHARS = ".,-~:;=!*#$@";
let started = false;

function darkTheme(): boolean {
  const chosen = document.documentElement.getAttribute("data-theme");
  if (chosen) {
    return chosen === "dark";
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

// Поворот меняется каждый кадр, координаты точек на кольце — нет.
function makeRing(): Float64Array {
  const points: number[] = [];
  for (let theta = 0; theta < Math.PI * 2; theta += 0.09) {
    const ct = Math.cos(theta);
    const st = Math.sin(theta);
    for (let phi = 0; phi < Math.PI * 2; phi += 0.025) {
      const r = 2 + Math.cos(phi);
      points.push(r * ct, r * st, Math.sin(phi));
    }
  }
  return Float64Array.from(points);
}

let ring: Float64Array | undefined;
let field: string[] = [];
let depth = new Float32Array(0);

function drawDonut(
  context: CanvasRenderingContext2D,
  width: number,
  height: number,
  angleX: number,
  angleY: number,
): void {
  const columns = Math.max(40, Math.floor(width / 9));
  const rows = Math.max(20, Math.floor(height / 14));
  const cellWidth = width / columns;
  const cellHeight = height / rows;
  const points = ring ??= makeRing();
  const size = columns * rows;
  if (depth.length < size) {
    field = new Array<string>(size);
    depth = new Float32Array(size);
  }
  field.fill(" ", 0, size);
  depth.fill(-1, 0, size);
  const scale = Math.min(columns * 0.62, rows * 1.55);
  const sinX = Math.sin(angleX);
  const cosX = Math.cos(angleX);
  const sinY = Math.sin(angleY);
  const cosY = Math.cos(angleY);

  for (let i = 0; i < points.length; i += 3) {
    const x = points[i];
    const y = points[i + 1];
    const z = points[i + 2];
    const y1 = y * cosX - z * sinX;
    const z1 = y * sinX + z * cosX;
    const x1 = x * cosY + z1 * sinY;
    const z2 = -x * sinY + z1 * cosY;
    const ooz = 1 / (z2 + 6);
    const px = Math.floor(columns / 2 + scale * x1 * ooz);
    const py = Math.floor(rows / 2 - scale * y1 * ooz * 0.52);
    if (px < 0 || px >= columns || py < 0 || py >= rows) {
      continue;
    }
    const index = px + py * columns;
    if (ooz <= depth[index]) {
      continue;
    }
    depth[index] = ooz;
    const light = Math.max(0, Math.min(1, (3.4 - z2) / 6.8 + 0.12));
    field[index] = CHARS[Math.floor(light * (CHARS.length - 1))];
  }

  context.clearRect(0, 0, width, height);
  context.font = `${Math.max(10, Math.round(cellHeight))}px "Geist Mono", "Consolas", monospace`;
  context.textAlign = "left";
  context.textBaseline = "top";
  context.fillStyle = darkTheme() ? "rgba(240, 161, 132, .42)" : "rgba(112, 70, 52, .38)";
  for (let row = 0; row < rows; row++) {
    for (let column = 0; column < columns; column++) {
      const character = field[column + row * columns];
      if (character !== " ") {
        context.fillText(character, column * cellWidth, row * cellHeight);
      }
    }
  }
}

/** Запускает анимацию; при reduced-motion рисует один кадр. */
export function startAsciiBackdrop(): void {
  if (started) {
    return;
  }
  const canvases = Array.from(
    document.querySelectorAll<HTMLCanvasElement>("canvas.ascii-backdrop"),
  );
  const layers = canvases
    .map((canvas) => ({ canvas, context: canvas.getContext("2d") }))
    .filter((item): item is { canvas: HTMLCanvasElement; context: CanvasRenderingContext2D } => item.context !== null);
  if (layers.length === 0) {
    return;
  }
  started = true;

  const draw = (time: number) => {
    for (const layer of layers) {
      if (!layer.canvas.isConnected || layer.canvas.getClientRects().length === 0) {
        continue;
      }
      const width = Math.max(1, layer.canvas.clientWidth || window.innerWidth);
      const height = Math.max(1, layer.canvas.clientHeight || window.innerHeight);
      if (layer.canvas.width !== width || layer.canvas.height !== height) {
        layer.canvas.width = width;
        layer.canvas.height = height;
      }
      drawDonut(
        layer.context,
        width,
        height,
        0.95 + time * 0.0003,
        0.2 + time * 0.00055,
      );
    }
  };

  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    draw(0);
    return;
  }

  let last = 0;
  const frame = (time: number) => {
    window.requestAnimationFrame(frame);
    if (document.hidden || time - last < 55) {
      return;
    }
    last = time;
    draw(time);
  };
  window.requestAnimationFrame(frame);
}
