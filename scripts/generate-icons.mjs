import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { spawnSync } from "node:child_process";
import { deflateSync } from "node:zlib";
import { Resvg } from "@resvg/resvg-js";

const root = resolve(import.meta.dirname, "..");
const check = process.argv.includes("--check");
if (process.argv.slice(2).some((arg) => arg !== "--check")) {
  throw new Error("Usage: bun scripts/generate-icons.mjs [--check]");
}
const master = readFileSync(join(root, "branding/logo.svg"), "utf8");
const artwork = master.replace(/^[\s\S]*?<svg\b[^>]*>/, "").replace(/<\/svg>\s*$/, "")
  .replace(/<(title|desc)\b[^>]*>[\s\S]*?<\/\1>/g, "").trim();
const glyph = artwork.match(/<g\b[\s\S]*<\/g>/)?.[0];
if (!glyph || !/viewBox="0 0 1024 1024"/.test(master) || !glyph.includes('fill="#929BB0"') || !glyph.includes('fill="#F8FAFC"')) {
  throw new Error("branding/logo.svg must retain the 1024-square canvas and the two-tone glyph group.");
}
const font = { loadSystemFonts: false, fontFiles: [join(root, "branding/fonts/MailXBrandText.ttf")] };
const outputs = new Map();
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const put = (path, bytes) => outputs.set(path, Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes));
const svg = (width, height, body, viewBox = `0 0 ${width} ${height}`) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${viewBox}">${body}</svg>\n`;
const nested = (body, x, y, size) => `<svg x="${x}" y="${y}" width="${size}" height="${size}" viewBox="0 0 1024 1024">${body}</svg>`;
function scopeIds(fragment, prefix) {
  return fragment
    .replace(/\bid="(mailx-[^"]+)"/g, `id="${prefix}-$1"`)
    .replace(/url\(#(mailx-[^)]+)\)/g, `url(#${prefix}-$1)`);
}
function recolorGlyph(primary, secondary = primary, secondaryOpacity = 1) {
  const opacityAttr = secondaryOpacity < 1 ? ` fill-opacity="${secondaryOpacity}"` : "";
  return glyph
    .replace('fill="#929BB0"', `fill="${secondary}"${opacityAttr}`)
    .replace('fill="#F8FAFC"', `fill="${primary}"`);
}
const scaledGlyph = (scale = 1, primary = "#fff", secondary = primary, secondaryOpacity = 1) =>
  `<g transform="translate(512 512) scale(${scale}) translate(-512 -512)">${recolorGlyph(primary, secondary, secondaryOpacity)}</g>`;
const png = (source, size) => new Resvg(source, { font, fitTo: { mode: "width", value: size } }).render().asPng();
const outline = (source) => new Resvg(source, { font }).toString().trimEnd() + "\n";
const text = (value, x, y, size, color = "#111") =>
  `<text x="${x}" y="${y}" font-family="MailX Brand Text" font-size="${size}" fill="${color}">${value}</text>`;

// iOS assets must have no alpha channel, even when every alpha sample is 255.
const crcTable = Array.from({ length: 256 }, (_, index) => {
  let value = index;
  for (let bit = 0; bit < 8; bit++) value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  return value >>> 0;
});
function pngChunk(type, data) {
  const bytes = Buffer.alloc(data.length + 12);
  bytes.writeUInt32BE(data.length, 0);
  bytes.write(type, 4, 4, "ascii");
  data.copy(bytes, 8);
  let crc = 0xffffffff;
  for (const byte of bytes.subarray(4, -4)) crc = crcTable[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  bytes.writeUInt32BE((crc ^ 0xffffffff) >>> 0, bytes.length - 4);
  return bytes;
}
function opaquePng(source, size) {
  const rendered = new Resvg(source, { font, fitTo: { mode: "width", value: size } }).render();
  const { width, height, pixels } = rendered;
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2; // Truecolor RGB.
  const rows = Buffer.alloc(height * (1 + width * 3));
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const pixel = (y * width + x) * 4;
      if (pixels[pixel + 3] !== 255) throw new Error("Opaque icon source contains transparency");
      pixels.copy(rows, y * (width * 3 + 1) + 1 + x * 3, pixel, pixel + 3);
    }
  }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), pngChunk("IHDR", header),
    pngChunk("IDAT", deflateSync(rows, { level: 9 })), pngChunk("IEND", Buffer.alloc(0))]);
}

// The native ICNS writer iterates an unordered map. Canonicalize chunk order
// without changing image contents, so regeneration and --check are stable.
function canonicalIcns(bytes) {
  if (bytes.toString("ascii", 0, 4) !== "icns" || bytes.readUInt32BE(4) !== bytes.length) {
    throw new Error("Invalid ICNS header");
  }
  const chunks = [];
  for (let offset = 8; offset < bytes.length;) {
    const length = bytes.readUInt32BE(offset + 4);
    if (length < 8 || offset + length > bytes.length) throw new Error("Invalid ICNS chunk");
    const chunk = bytes.subarray(offset, offset + length);
    if (chunk.toString("ascii", 0, 4) === "TOC ") throw new Error("Update the ICNS normalizer for the new Tauri TOC format");
    chunks.push(chunk);
    offset += length;
  }
  chunks.sort((a, b) => Buffer.compare(a.subarray(0, 4), b.subarray(0, 4)));
  return Buffer.concat([bytes.subarray(0, 8), ...chunks]);
}

// Bespoke rounded-ribbon MailX logotype (unfolded M + origami cutout X) derived
// from the same tangent-circle geometry as branding/logo.svg; pure vector paths
// with standard nonzero winding and zero font dependencies.
const WORDMARK_PATHS = (() => {
  const f = (n) => Number(n.toFixed(3));
  const R = 13.5;

  // M (x: 0..168, y: 1.5..144.5, S=27)
  const ys = 15;
  const yb = 131;
  const xL = 13.5;
  const xC = 84;
  const yV = 1.5 + 0.575 * 143;
  const dx = xC - xL;
  const dy = yV - ys;
  const L = Math.hypot(dx, dy);
  const ux = dx / L;
  const uy = dy / L;
  const p1x = xL + R * uy;
  const p1y = ys - R * ux;
  const p2x = 168 - p1x;
  const yUpperV = yV - R / ux;
  const vLx = xC - R * uy;
  const vLy = yV + R * ux;
  const vRx = 168 - vLx;
  const yCrotch = vLy - ((vLx - 27) * uy) / ux;
  const mD = [
    `M 0 ${f(yb)}`,
    `L 0 ${f(ys)}`,
    `A ${R} ${R} 0 0 1 ${f(p1x)} ${f(p1y)}`,
    `L ${xC} ${f(yUpperV)}`,
    `L ${f(p2x)} ${f(p1y)}`,
    `A ${R} ${R} 0 0 1 168 ${f(ys)}`,
    `L 168 ${f(yb)}`,
    `A ${R} ${R} 0 0 1 141 ${f(yb)}`,
    `L 141 ${f(yCrotch)}`,
    `L ${f(vRx)} ${f(vLy)}`,
    `A ${R} ${R} 0 0 1 ${f(vLx)} ${f(vLy)}`,
    `L 27 ${f(yCrotch)}`,
    `L 27 ${f(yb)}`,
    `A ${R} ${R} 0 0 1 0 ${f(yb)} Z`,
  ].join(" ");

  // Single-storey geometric 'a' (clockwise outer + counter-clockwise hole + clockwise pill stem)
  const aD = [
    "M 184 91 A 47.5 53.5 0 1 1 279 91 A 47.5 53.5 0 1 1 184 91 Z",
    "M 210 91 A 23 29.5 0 1 0 256 91 A 23 29.5 0 1 0 210 91 Z",
    "M 258.5 130.5 L 258.5 51.5 A 13.5 13.5 0 0 1 285.5 51.5 L 285.5 130.5 A 13.5 13.5 0 0 1 258.5 130.5 Z",
  ].join(" ");

  // Pill 'i' + dot and pill 'l'
  const ilD = [
    "M 303 130.5 L 303 51.5 A 13.5 13.5 0 0 1 330 51.5 L 330 130.5 A 13.5 13.5 0 0 1 303 130.5 Z",
    "M 302.5 14 A 14 14 0 1 1 330.5 14 A 14 14 0 1 1 302.5 14 Z",
    "M 347 131 L 347 15 A 13.5 13.5 0 0 1 374 15 L 374 131 A 13.5 13.5 0 0 1 347 131 Z",
  ].join(" ");

  // Pill-rounded origami cutout X (x: 389..517, y: 1.5..144.5, gap=5.8)
  const TL = { x: 402.5, y: 15 };
  const BR = { x: 503.5, y: 131 };
  const BL = { x: 402.5, y: 131 };
  const C = { x: 453, y: 73 };
  const dxX = BR.x - TL.x;
  const dyX = BR.y - TL.y;
  const LX = Math.hypot(dxX, dyX);
  const uxX = dxX / LX;
  const uyX = dyX / LX;
  const nx = -uyX;
  const ny = uxX;
  const gap = 5.8;

  const tBotLeft = { x: TL.x - R * uyX, y: TL.y + R * uxX };
  const tTip = { x: TL.x - R * uxX, y: TL.y - R * uyX };
  const tTopRight = { x: TL.x + R * uyX, y: TL.y - R * uxX };
  const bTopRight = { x: BR.x + R * uyX, y: BR.y - R * uxX };
  const bTip = { x: BR.x + R * uxX, y: BR.y + R * uyX };
  const bBotLeft = { x: BR.x - R * uyX, y: BR.y + R * uxX };
  const xPrimaryD = [
    `M ${f(tBotLeft.x)} ${f(tBotLeft.y)}`,
    `A ${R} ${R} 0 0 1 ${f(tTip.x)} ${f(tTip.y)}`,
    `A ${R} ${R} 0 0 1 ${f(tTopRight.x)} ${f(tTopRight.y)}`,
    `L ${f(bTopRight.x)} ${f(bTopRight.y)}`,
    `A ${R} ${R} 0 0 1 ${f(bTip.x)} ${f(bTip.y)}`,
    `A ${R} ${R} 0 0 1 ${f(bBotLeft.x)} ${f(bBotLeft.y)} Z`,
  ].join(" ");

  const wx = uxX;
  const wy = -uyX;
  const mx = -uyX;
  const my = -uxX;
  const wDotN = wx * nx + wy * ny;
  const cutRay = (Q) => {
    const qDotN = (Q.x - C.x) * nx + (Q.y - C.y) * ny;
    const t = (R + gap - qDotN) / wDotN;
    return { x: Q.x + t * wx, y: Q.y + t * wy };
  };
  const q1 = { x: BL.x + R * mx, y: BL.y + R * my };
  const q2 = { x: BL.x - R * mx, y: BL.y - R * my };
  const tip = { x: BL.x - R * wx, y: BL.y - R * wy };
  const cut1 = cutRay(q1);
  const cut2 = cutRay(q2);
  const inv = (p) => ({ x: 2 * C.x - p.x, y: 2 * C.y - p.y });
  const iq1 = inv(q1);
  const iq2 = inv(q2);
  const itip = inv(tip);
  const icut1 = inv(cut1);
  const icut2 = inv(cut2);
  const blD = `M ${f(cut1.x)} ${f(cut1.y)} L ${f(q1.x)} ${f(q1.y)} A ${R} ${R} 0 0 0 ${f(tip.x)} ${f(tip.y)} A ${R} ${R} 0 0 0 ${f(q2.x)} ${f(q2.y)} L ${f(cut2.x)} ${f(cut2.y)} Z`;
  const trD = `M ${f(icut1.x)} ${f(icut1.y)} L ${f(iq1.x)} ${f(iq1.y)} A ${R} ${R} 0 0 0 ${f(itip.x)} ${f(itip.y)} A ${R} ${R} 0 0 0 ${f(iq2.x)} ${f(iq2.y)} L ${f(icut2.x)} ${f(icut2.y)} Z`;

  return {
    baseWidth: 517,
    baseHeight: 144.5,
    primaryD: `${mD} ${aD} ${ilD} ${xPrimaryD}`,
    secondaryD: `${blD} ${trD}`,
  };
})();

function wordmark(color, size = 208) {
  const scale = (154 / WORDMARK_PATHS.baseHeight) * (size / 208);
  return {
    body:
      `<g transform="scale(${scale.toFixed(6)})">` +
      `<path fill="${color}" fill-opacity="0.58" d="${WORDMARK_PATHS.secondaryD}"/>` +
      `<path fill="${color}" d="${WORDMARK_PATHS.primaryD}"/>` +
      `</g>`,
    width: Math.ceil(WORDMARK_PATHS.baseWidth * scale),
    height: Math.ceil(WORDMARK_PATHS.baseHeight * scale),
  };
}

const darkGraphiteHex = "#17181c";
const fullBleedDarkDefs = (prefix) =>
  `<defs><linearGradient id="${prefix}-mailx-plate" x1="512" y1="0" x2="512" y2="1024" gradientUnits="userSpaceOnUse">` +
  `<stop offset="0%" stop-color="#26282E"/><stop offset="45%" stop-color="#17181C"/><stop offset="100%" stop-color="#0E0F12"/>` +
  `</linearGradient></defs><rect width="1024" height="1024" fill="url(#${prefix}-mailx-plate)"/>`;

const lightArtworkBase =
  `<defs>\n` +
  `    <linearGradient id="mailx-plate" x1="512" y1="65" x2="512" y2="959" gradientUnits="userSpaceOnUse">\n` +
  `      <stop offset="0%" stop-color="#FFFFFF"/>\n` +
  `      <stop offset="65%" stop-color="#F8F9FB"/>\n` +
  `      <stop offset="100%" stop-color="#ECEEF3"/>\n` +
  `    </linearGradient>\n` +
  `    <linearGradient id="mailx-rim" x1="512" y1="65" x2="512" y2="959" gradientUnits="userSpaceOnUse">\n` +
  `      <stop offset="0%" stop-color="#0F1115" stop-opacity="0.07"/>\n` +
  `      <stop offset="100%" stop-color="#0F1115" stop-opacity="0.13"/>\n` +
  `    </linearGradient>\n` +
  `  </defs>\n` +
  `  <rect x="65" y="65" width="894" height="894" rx="207" fill="url(#mailx-plate)"/>\n` +
  `  <rect x="69" y="69" width="886" height="886" rx="203" fill="none" stroke="url(#mailx-rim)" stroke-width="8"/>\n` +
  `  ${recolorGlyph("#181A1F", "#7C8496")}`;
const logoLight =
  `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024" role="img" aria-labelledby="light-mailx-title light-mailx-description">\n` +
  `  <title id="light-mailx-title">MailX</title>\n` +
  `  <desc id="light-mailx-description">A folded origami M ribbon with crisp cutout gaps on a porcelain rounded square.</desc>\n` +
  `  ${scopeIds(lightArtworkBase, "light")}\n` +
  `</svg>\n`;

// Apple macOS HIG app icon grid: 824x824 rounded square centered on a 1024x1024
// canvas (100px transparent margin on all four sides) with a subtle Dock drop shadow.
// Scaling the 894x894 master plate by 824/894 keeps both Dark (.icns) and Light
// (runtime NSApplication icon) identical in size, corner radius, and alignment.
const MACOS_PLATE_SCALE = (824 / 894).toFixed(6);
const macosDockSvg = (body, prefix) => svg(
  1024,
  1024,
  `<defs><filter id="${prefix}-dock-shadow" x="-15%" y="-10%" width="130%" height="135%">` +
    `<feGaussianBlur in="SourceAlpha" stdDeviation="12"/>` +
    `<feOffset dx="0" dy="10" result="offsetblur"/>` +
    `<feComponentTransfer><feFuncA type="linear" slope="0.22"/></feComponentTransfer>` +
    `<feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>` +
    `</filter></defs>` +
    `<g filter="url(#${prefix}-dock-shadow)" transform="translate(512 512) scale(${MACOS_PLATE_SCALE}) translate(-512 -512)">` +
    `${scopeIds(body, prefix)}</g>`,
);
const macosDarkSvg = macosDockSvg(artwork, "mac-dark");
const macosLightSvg = macosDockSvg(lightArtworkBase, "mac-light");

const square = svg(1024, 1024, `${fullBleedDarkDefs("sq")}${glyph}`);
const maskable = svg(1024, 1024, `${fullBleedDarkDefs("msk")}${scaledGlyph(0.92, "#F8FAFC", "#929BB0")}`);
const favicon = svg(64, 64, scopeIds(artwork, "fav"), "64 64 896 896");
const safariMask = svg(1024, 1024, scaledGlyph(1.64, "#000", "#000", 1));
const marks = {};
const lockups = {};
put("branding/variants/logo-light.svg", logoLight);
put("branding/variants/app-square.svg", square);
put("branding/variants/app-maskable.svg", maskable);
for (const [name, color] of [["black", "#000"], ["white", "#fff"]]) {
  const short = name === "black" ? "b" : "w";
  marks[name] = svg(1024, 1024, scaledGlyph(1.64, color, color, 0.58));
  put(`branding/variants/mark-${name}.svg`, marks[name]);
  const word = wordmark(color);
  const wordSvg = svg(word.width + 32, word.height + 32, `<g transform="translate(16 16)">${word.body}</g>`);
  put(`branding/variants/wordmark-${name}.svg`, wordSvg);
  for (const width of [512, 1024]) put(`branding/png/wordmark-${name}-${width}.png`, png(wordSvg, width));
  lockups[name] = svg(360 + word.width + 24, 320,
    `${nested(scopeIds(artwork, `h${short}`), 0, 0, 320)}<g transform="translate(360 ${(320 - word.height) / 2})">${word.body}</g>`);
  put(`branding/variants/logo-horizontal-${name}.svg`, lockups[name]);
  for (const width of [512, 1024, 2048]) put(`branding/png/logo-horizontal-${name}-${width}.png`, png(lockups[name], width));
  const stackedWord = wordmark(color, 156);
  const stacked = svg(640, 760, `${nested(scopeIds(artwork, `s${short}`), 64, 16, 512)}<g transform="translate(${(640 - stackedWord.width) / 2} 576)">${stackedWord.body}</g>`);
  put(`branding/variants/logo-stacked-${name}.svg`, stacked);
  for (const width of [640, 1280]) put(`branding/png/logo-stacked-${name}-${width}.png`, png(stacked, width));
  for (const size of [64, 128, 256, 512, 1024]) put(`branding/png/mark-${name}-${size}.png`, png(marks[name], size));
}
for (const size of [16, 24, 32, 48, 64, 96, 128, 192, 256, 512, 1024, 2048]) {
  put(`branding/png/app-${size}.png`, png(master, size));
}
for (const size of [32, 64, 128, 256, 512, 1024]) {
  put(`branding/png/app-light-${size}.png`, png(logoLight, size));
}

// Favicon ICO contains multiple actual resolutions, not a renamed PNG.
function ico(source, sizes) {
  const images = sizes.map((size) => png(source, size));
  const header = Buffer.alloc(6 + sizes.length * 16);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(sizes.length, 4);
  let offset = header.length;
  sizes.forEach((size, index) => {
    const entry = 6 + index * 16;
    header[entry] = size === 256 ? 0 : size;
    header[entry + 1] = header[entry];
    header.writeUInt16LE(1, entry + 4);
    header.writeUInt16LE(32, entry + 6);
    header.writeUInt32LE(images[index].length, entry + 8);
    header.writeUInt32LE(offset, entry + 12);
    offset += images[index].length;
  });
  return Buffer.concat([header, ...images]);
}

// The MCP bridge (mailx-mcp) gets its own Windows file icon, so Task Manager and
// Explorer tell it apart from the app: the brand blue plate, a smaller M and a
// plug for "connector", all derived from the same master glyph and plate.
const mcpBlue = "#2563EB";
const mcpPlate = master.match(/<rect\b[^>]*\/>/)?.[0]
  ?.replace(/fill="[^"]*"/, `fill="${mcpBlue}"`);
if (!mcpPlate) throw new Error("branding/logo.svg must keep its plate <rect> for the MCP icon.");
const mcpRim = `<rect x="69" y="69" width="886" height="886" rx="203" fill="none" stroke="#FFFFFF" stroke-opacity="0.18" stroke-width="8"/>`;
const mcpPlug = `<svg x="412" y="684" width="200" height="200" viewBox="0 0 100 100"><g fill="#fff">` +
  `<rect x="30" y="8" width="12" height="26" rx="5"/><rect x="58" y="8" width="12" height="26" rx="5"/>` +
  `<path d="M20 32h60v14c0 17-13 30-30 30s-30-13-30-30Z"/><rect x="44" y="74" width="12" height="18" rx="4"/></g></svg>`;
const mcpIcon = svg(1024, 1024, `${mcpPlate}${mcpRim}<g transform="translate(0 -76)">${scaledGlyph(0.84, "#fff", "#fff", 0.62)}</g>${mcpPlug}`);
put("branding/variants/mcp-app.svg", mcpIcon);
for (const size of [64, 256, 1024]) put(`branding/png/mcp-app-${size}.png`, png(mcpIcon, size));
put("desktop/icons/mcp/mailx-mcp.ico", ico(mcpIcon, [16, 20, 24, 32, 40, 48, 64, 256]));

put("frontend/public/logo.svg", master);
put("frontend/public/logo-light.svg", logoLight);
put("frontend/public/favicon.svg", favicon);
put("frontend/public/favicon.ico", ico(favicon, [16, 32, 48]));
for (const size of [16, 32, 48]) put(`frontend/public/favicon-${size}x${size}.png`, png(favicon, size));
put("frontend/public/apple-touch-icon.png", opaquePng(square, 180));
put("frontend/public/safari-pinned-tab.svg", safariMask);
for (const size of [192, 512]) {
  put(`frontend/public/pwa/icon-${size}.png`, png(master, size));
  put(`frontend/public/pwa/maskable-${size}.png`, png(maskable, size));
}
put("frontend/public/site.webmanifest", JSON.stringify({
  name: "MailX", short_name: "MailX", id: "./", start_url: "./", scope: "./",
  display: "standalone", background_color: "#ffffff", theme_color: darkGraphiteHex,
  icons: [192, 512].flatMap((size) => [
    { src: `pwa/icon-${size}.png`, sizes: `${size}x${size}`, type: "image/png", purpose: "any" },
    { src: `pwa/maskable-${size}.png`, sizes: `${size}x${size}`, type: "image/png", purpose: "maskable" },
  ]),
}, null, 2) + "\n");

// Tray assets and runtime light-icon derivatives.
put("desktop/icons/icon.svg", master);
put("desktop/icons/icon-light.ico", ico(logoLight, [16, 20, 24, 32, 40, 48, 64, 256]));
put("desktop/icons/icon-light.png", png(logoLight, 512));
put("desktop/icons/icon-light-macos.png", png(macosLightSvg, 1024));
put("desktop/icons/128x128@2x-light.png", png(logoLight, 256));
put("desktop/icons/32x32-light.png", png(logoLight, 32));
for (const name of ["black", "white"]) {
  put(`desktop/icons/tray/tray-${name}.svg`, marks[name]);
  for (const size of [16, 20, 24, 32, 40, 48, 64]) put(`desktop/icons/tray/tray-${name}-${size}.png`, png(marks[name], size));
}
put("desktop/icons/tray/trayTemplate.png", png(marks.black, 22));
put("desktop/icons/tray/trayTemplate@2x.png", png(marks.black, 44));

function shareCard(width, height, light = false, scopePrefix = "og") {
  const foreground = light ? "#111" : "#fff";
  const word = wordmark(foreground, 188);
  const center = height / 2;
  return outline(svg(width, height,
    `<rect width="${width}" height="${height}" fill="${light ? "#f5f5f3" : "#121416"}"/>` +
    `<path d="M64 ${height - 76}H${width - 64}" stroke="${light ? "#d5d6d4" : "#35383b"}"/>` +
    nested(scopeIds(artwork, scopePrefix), 60, center - 190, 320) +
    `<g transform="translate(424 ${center - 110})">${word.body}</g>` +
    text("Fast. Compatible. Local-first.", 426, center + 90, 30, light ? "#62676b" : "#b7bdc2") +
    text("Mail workspace", 72, height - 38, 20, foreground) +
    text("MailX", width - 140, height - 38, 20, foreground)));
}
for (const [name, width, height, prefix] of [["open-graph", 1200, 630, "og"], ["github-social", 1280, 640, "gh"]]) {
  for (const tone of ["dark", "light"]) {
    const card = shareCard(width, height, tone === "light", `${prefix}${tone[0]}`);
    put(`branding/social/${name}-${tone}.svg`, card);
    put(`branding/social/${name}-${tone}.png`, png(card, width));
  }
}
// A full-bleed avatar also works when the receiving site clips it to a circle.
put("branding/social/avatar.svg", maskable);
for (const size of [400, 1024]) put(`branding/social/avatar-${size}.png`, png(maskable, size));

// Use the installed Tauri CLI directly: `tauri icon` has no --config option.
const requireFrontend = createRequire(join(root, "frontend/package.json"));
const cli = join(dirname(requireFrontend.resolve("@tauri-apps/cli/package.json")), "tauri.js");
const temporary = mkdtempSync(join(tmpdir(), "mailx-icons-"));
function files(path) {
  return readdirSync(path, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? files(join(path, entry.name)) : [join(path, entry.name)]);
}
function tauriIcons(input, output) {
  const result = spawnSync(process.execPath, [cli, "icon", input, "--output", output, "--ios-color", darkGraphiteHex], {
    cwd: root, encoding: "utf8", maxBuffer: 8 * 1024 * 1024,
  });
  if (result.error || result.status !== 0) throw new Error(result.error?.message ?? result.stderr ?? "Tauri icon generation failed");
}
try {
  writeFileSync(join(temporary, "app.svg"), master);
  writeFileSync(join(temporary, "macos-dark.svg"), macosDarkSvg);
  writeFileSync(join(temporary, "square.svg"), square);
  writeFileSync(join(temporary, "background.svg"), svg(1024, 1024, fullBleedDarkDefs("and")));
  writeFileSync(join(temporary, "foreground.svg"), svg(1024, 1024, scaledGlyph(0.84, "#fff", "#fff", 0.6)));
  writeFileSync(join(temporary, "monochrome.svg"), svg(1024, 1024, scaledGlyph(0.84, "#fff", "#fff", 1)));
  writeFileSync(join(temporary, "mobile.json"), JSON.stringify({
    default: "square.svg", bg_color: darkGraphiteHex, android_bg: "background.svg",
    android_fg: "foreground.svg", android_fg_scale: 100, android_monochrome: "monochrome.svg",
  }));
  const desktopOutput = join(temporary, "desktop");
  const macosOutput = join(temporary, "macos");
  const mobileOutput = join(temporary, "mobile");
  tauriIcons(join(temporary, "app.svg"), desktopOutput);
  tauriIcons(join(temporary, "macos-dark.svg"), macosOutput);
  tauriIcons(join(temporary, "mobile.json"), mobileOutput);
  for (const file of files(desktopOutput)) {
    const path = relative(desktopOutput, file).split(sep).join("/");
    if (!path.includes("/") && !path.endsWith(".icns")) {
      put(`desktop/icons/${path}`, readFileSync(file));
    }
  }
  put("desktop/icons/icon.icns", canonicalIcns(readFileSync(join(macosOutput, "icon.icns"))));
  for (const file of files(mobileOutput)) {
    const path = relative(mobileOutput, file).split(sep).join("/");
    if (path.startsWith("ios/") || path.startsWith("android/")) {
      const data = readFileSync(file);
      put(`branding/mobile/${path}`, path.startsWith("ios/") && path.endsWith(".png")
        ? opaquePng(square, data.readUInt32BE(16)) : data);
    }
  }
} finally {
  if (dirname(temporary) !== resolve(tmpdir()) || !temporary.startsWith(join(tmpdir(), "mailx-icons-"))) {
    throw new Error("Refusing to clean an unexpected temporary directory");
  }
  rmSync(temporary, { recursive: true, force: true });
}

// Standalone review sheet: the assets themselves stay transparent where appropriate.
let preview = `<rect width="1200" height="1140" fill="#eff0f0"/>` +
  `<g transform="translate(48 35)">${wordmark("#111", 46).body}</g>` +
  text("Brand assets / 2026", 50, 100, 18, "#666c72");
preview += `<rect x="32" y="130" width="552" height="364" rx="20" fill="#f6f7f9"/>` +
  `<rect x="616" y="130" width="552" height="364" rx="20" fill="#15181b"/>`;
preview += text("App icons (Dark default &amp; Light)", 56, 169, 18) +
  nested(scopeIds(artwork, "p-dark"), 68, 206, 212) +
  text("Dark Graphite", 118, 456, 15, "#666c72") +
  nested(scopeIds(lightArtworkBase, "p-light"), 336, 206, 212) +
  text("Light Porcelain", 384, 456, 15, "#666c72");
preview += text("Monochrome marks", 640, 169, 18, "#fff") +
  nested(scaledGlyph(1.64, "#fff", "#fff", 0.58), 668, 226, 172) +
  `<rect x="920" y="226" width="172" height="172" rx="12" fill="#fff"/>` + nested(scaledGlyph(1.64, "#000", "#000", 0.58), 920, 226, 172);
for (const [name, y, bg] of [["black", 518, "#fff"], ["white", 710, "#15181b"]]) {
  const content = lockups[name].replace(/^<svg\b[^>]*>/, "").replace(/<\/svg>\s*$/, "");
  const width = Number(lockups[name].match(/width="([\d.]+)"/)[1]);
  preview += `<rect x="32" y="${y}" width="1136" height="168" rx="16" fill="${bg}"/>` +
    `<svg x="64" y="${y + 4}" width="600" height="160" viewBox="0 0 ${width} 320">${content}</svg>` +
    text(name === "black" ? "For light backgrounds" : "For dark backgrounds", 792, y + 91, 19, name === "black" ? "#666c72" : "#aeb6bd");
}
preview += text("Small sizes", 48, 935, 18);
for (const [index, size] of [16, 24, 32, 48, 64, 96].entries()) {
  const x = 84 + index * 165;
  preview += nested(scopeIds(artwork, `p-s${size}`), x - size / 2, 1012 - size / 2, size) + text(`${size} px`, x - 24, 1093, 15, "#666c72");
}
put("branding/preview.png", png(svg(1200, 1140, preview), 1200));

const inventory = {
  source: "branding/logo.svg", sourceSha256: hash(Buffer.from(master)),
  fontSha256: hash(readFileSync(font.fontFiles[0])),
  generator: "scripts/generate-icons.mjs",
  files: [...outputs.entries()].sort(([a], [b]) => a.localeCompare(b, "en")).map(([path, bytes]) => ({
    path, bytes: bytes.length, sha256: hash(bytes),
    ...(path.endsWith(".png") ? { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) } : {}),
  })),
};
put("branding/generated-assets.json", JSON.stringify(inventory, null, 2) + "\n");
const mismatches = [];
for (const [path, bytes] of outputs) {
  const target = resolve(root, path);
  if (!target.startsWith(root + sep)) throw new Error(`Output is outside the repository: ${path}`);
  if (check) {
    if (!existsSync(target) || !readFileSync(target).equals(bytes)) mismatches.push(path);
  } else {
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, bytes);
  }
}
if (mismatches.length) {
  console.error(`Generated assets are missing or stale. Run bun run icons:generate:\n${mismatches.join("\n")}`);
  process.exit(1);
}
console.log(`${check ? "Verified" : "Generated"} ${outputs.size} files from branding/logo.svg.`);
