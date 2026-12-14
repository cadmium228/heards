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
  const field = new Array<string>(columns * rows).fill(" ");
  const depth = new Float32Array(columns * rows);
  depth.fill(-1);
  const radius = 1;
  const ring = 2;
  const scale = Math.min(columns * 0.62, rows * 1.55);
  const sinX = Math.sin(angleX);
  const cosX = Math.cos(angleX);
  const sinY = Math.sin(angleY);
  const cosY = Math.cos(angleY);

  for (let theta = 0; theta < Math.PI * 2; theta += 0.09) {
    const ct = Math.cos(theta);
    const st = Math.sin(theta);
    for (let phi = 0; phi < Math.PI * 2; phi += 0.025) {
      const cp = Math.cos(phi);
      const sp = Math.sin(phi);
      const x = (ring + radius * cp) * ct;
      const y = (ring + radius * cp) * st;
      const z = radius * sp;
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
  const canvas = document.getElementById("ascii-backdrop");
  if (!(canvas instanceof HTMLCanvasElement)) {
    return;
  }
  const context = canvas.getContext("2d");
  if (!context) {
    return;
  }
  started = true;

  let width = 0;
  let height = 0;
  const resize = () => {
    width = window.innerWidth;
    height = window.innerHeight;
    canvas.width = Math.max(1, width);
    canvas.height = Math.max(1, height);
  };
  resize();
  window.addEventListener("resize", resize);

  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    drawDonut(context, width, height, 0.6, 0.9);
    return;
  }

  let last = 0;
  const frame = (time: number) => {
    window.requestAnimationFrame(frame);
    if (document.hidden || time - last < 55) {
      return;
    }
    last = time;
    drawDonut(context, width, height, 0.95 + time * 0.0003, 0.2 + time * 0.00055);
  };
  window.requestAnimationFrame(frame);
}
