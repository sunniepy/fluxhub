import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';

const dir = path.resolve('logo/brand');
const S = 'http://www.w3.org/2000/svg';

// Core symbol: Convergence Core — pure abstract tech emblem, no letterforms.
// Twin streams feed a circular play nucleus, ringed by a segmented orbital rail.
function symbol({ dark = true, mono = false, scale = 1, dx = 0, dy = 0 } = {}) {
  const main = mono ? (dark ? '#FFFFFF' : '#0B1220') : (dark ? 'url(#fh-main)' : 'url(#fh-main-light)');
  const rail = mono ? main : (dark ? 'url(#fh-tech)' : 'url(#fh-tech-light)');
  const node = mono ? main : (dark ? '#34D7C6' : '#0E9F97');
  const play = mono ? main : (dark ? '#E8EDF4' : '#0B1220');
  const defs = mono ? '' : `<defs>
    <linearGradient id="fh-main" x1="128" y1="186" x2="364" y2="326" gradientUnits="userSpaceOnUse">
      <stop stop-color="#6EA8FF"/><stop offset="1" stop-color="#4285F4"/>
    </linearGradient>
    <linearGradient id="fh-main-light" x1="128" y1="186" x2="364" y2="326" gradientUnits="userSpaceOnUse">
      <stop stop-color="#5B9BFF"/><stop offset="1" stop-color="#2563EB"/>
    </linearGradient>
    <linearGradient id="fh-tech" x1="112" y1="112" x2="404" y2="404" gradientUnits="userSpaceOnUse">
      <stop stop-color="#5B9BFF"/><stop offset=".55" stop-color="#4285F4"/><stop offset="1" stop-color="#22D3EE"/>
    </linearGradient>
    <linearGradient id="fh-tech-light" x1="112" y1="112" x2="404" y2="404" gradientUnits="userSpaceOnUse">
      <stop stop-color="#4285F4"/><stop offset="1" stop-color="#2563EB"/>
    </linearGradient>
  </defs>`;
  const g = `<g>${defs}
    <g stroke="${rail}" stroke-width="30" stroke-linecap="butt" fill="none">
      <path d="M141.1 159.6 A150 150 0 0 1 370.9 159.6"/>
      <path d="M396.9 204.7 A150 150 0 0 1 282.1 403.7"/>
      <path d="M229.9 403.7 A150 150 0 0 1 115.1 204.7"/>
    </g>
    <g fill="${node}">
      <circle cx="386" cy="181" r="8"/><circle cx="256" cy="406" r="8"/><circle cx="126" cy="181" r="8"/>
    </g>
    <path d="M128 186 L214 242" stroke="${main}" stroke-width="30" stroke-linecap="round"/>
    <path d="M128 326 L214 270" stroke="${main}" stroke-width="30" stroke-linecap="round"/>
    <circle cx="292" cy="256" r="72" fill="${main}"/>
    <path d="M276 224 L328 256 L276 288 Z" fill="${play}"/>
  </g>`;
  if (scale === 1 && dx === 0 && dy === 0) return g;
  return `<g transform="translate(${dx} ${dy}) scale(${scale})">${g}</g>`;
}

function svgWrap(w, h, body) {
  return `<svg xmlns="${S}" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" fill="none">${body}</svg>\n`;
}

function appIcon({ dark = true, mono = false } = {}) {
  const bg = dark ? '#0B0F15' : '#F7F9FC';
  const edge = dark ? 'rgba(66,133,244,.28)' : 'rgba(37,99,235,.18)';
  const body = `<rect x="8" y="8" width="496" height="496" rx="112" fill="${bg}"/>
    <rect x="9" y="9" width="494" height="494" rx="111" stroke="${edge}" stroke-width="2"/>
    ${symbol({ dark, mono, scale: 0.88, dx: 30.72, dy: 30.72 })}`;
  return svgWrap(512, 512, body);
}

function mark({ dark = true, mono = false } = {}) {
  return svgWrap(512, 512, symbol({ dark, mono }));
}

function wordmark({ dark = true } = {}) {
  const w = 920, h = 240;
  const fg = dark ? '#E8EDF4' : '#0B1220';
  const accent = dark ? '#4285F4' : '#2563EB';
  const sub = dark ? '#8B98AD' : '#5D697B';
  const iconBg = dark ? '#0B0F15' : '#F7F9FC';
  const edge = dark ? 'rgba(66,133,244,.28)' : 'rgba(37,99,235,.18)';
  const body = `<g transform="translate(24 24) scale(0.375)">
      <rect x="8" y="8" width="496" height="496" rx="112" fill="${iconBg}"/>
      <rect x="9" y="9" width="494" height="494" rx="111" stroke="${edge}" stroke-width="3"/>
      ${symbol({ dark })}
    </g>
    <text x="232" y="136" font-family="Segoe UI, Arial, sans-serif" font-size="104" font-weight="700" letter-spacing="-3" fill="${fg}">Flux<tspan fill="${accent}">Hub</tspan></text>
    <text x="236" y="178" font-family="Segoe UI, Microsoft YaHei, Arial, sans-serif" font-size="22" font-weight="400" letter-spacing="3" fill="${sub}">STREAM  ·  TRANSLATE  ·  COMPANION</text>`;
  return svgWrap(w, h, body);
}

const files = {
  'fluxhub-mark.svg': mark({ dark: true }),
  'fluxhub-mark-light.svg': mark({ dark: false }),
  'fluxhub-icon-dark.svg': appIcon({ dark: true }),
  'fluxhub-icon-light.svg': appIcon({ dark: false }),
  'fluxhub-icon-mono.svg': appIcon({ dark: true, mono: true }),
  'fluxhub-wordmark-dark.svg': wordmark({ dark: true }),
  'fluxhub-wordmark-light.svg': wordmark({ dark: false }),
};
for (const [name, content] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), content);

const png = (svg, width, out) => {
  fs.writeFileSync(path.join(dir, out), new Resvg(svg, { fitTo: { mode: 'width', value: width } }).render().asPng());
};
const iconDark = files['fluxhub-icon-dark.svg'];
const iconLight = files['fluxhub-icon-light.svg'];
for (const s of [16, 24, 32, 48, 64, 128, 256, 512, 1024]) png(iconDark, s, `fluxhub-icon-dark-${s}.png`);
png(iconLight, 512, 'fluxhub-icon-light-512.png');
png(files['fluxhub-mark.svg'], 512, 'fluxhub-mark-512.png');
png(files['fluxhub-wordmark-dark.svg'], 920, 'fluxhub-wordmark-dark-920.png');
png(files['fluxhub-wordmark-light.svg'], 920, 'fluxhub-wordmark-light-920.png');

// Brand board
const W = 1400, H = 1140;
const font = 'Segoe UI, Microsoft YaHei, Arial, sans-serif';
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
const vb = (s) => (s.match(/viewBox="([^"]+)"/) || [, '0 0 512 512'])[1];
const embed = (s, x, y, w, h) => `<svg x="${x}" y="${y}" width="${w}" height="${h}" viewBox="${vb(s)}">${inner(s)}</svg>`;
const parts = [
  `<rect width="${W}" height="${H}" fill="#070A10"/>`,
  `<defs><pattern id="grid" width="40" height="40" patternUnits="userSpaceOnUse"><path d="M40 0H0V40" fill="none" stroke="#141B26" stroke-width="1"/></pattern></defs>`,
  `<rect width="${W}" height="${H}" fill="url(#grid)" opacity=".7"/>`,
  `<text x="60" y="70" font-family="${font}" font-size="34" font-weight="700" fill="#E8EDF4">FluxHub · 品牌标识系统</text>`,
  `<text x="60" y="104" font-family="${font}" font-size="17" fill="#8B98AD">纯抽象 · 汇聚核心 — 不含字母形态，双流注入播放核心，分段轨道环抱成枢纽</text>`,
  `<line x1="60" y1="132" x2="1340" y2="132" stroke="#1E2734" stroke-width="1"/>`,
];

// Left: hero icon dark + light
parts.push(`<rect x="60" y="164" width="330" height="330" rx="24" fill="#0B0F15" stroke="#1E2734"/>`);
parts.push(embed(iconDark, 100, 204, 250, 250));
parts.push(`<text x="225" y="516" text-anchor="middle" font-family="${font}" font-size="16" font-weight="600" fill="#C9D4E4">主标 · 暗底（默认主题 A）</text>`);
parts.push(`<rect x="410" y="164" width="330" height="330" rx="24" fill="#F7F9FC" stroke="#D3DDEA"/>`);
parts.push(embed(iconLight, 450, 204, 250, 250));
parts.push(`<text x="575" y="516" text-anchor="middle" font-family="${font}" font-size="16" font-weight="600" fill="#C9D4E4">亮底版（主题 C / 浅色场景）</text>`);

// Right: wordmarks + palette
parts.push(`<rect x="770" y="164" width="570" height="142" rx="20" fill="#0B0F15" stroke="#1E2734"/>`);
parts.push(embed(files['fluxhub-wordmark-dark.svg'], 790, 174, 530, 122));
parts.push(`<rect x="770" y="322" width="570" height="172" rx="20" fill="#F7F9FC" stroke="#D3DDEA"/>`);
parts.push(embed(files['fluxhub-wordmark-light.svg'], 790, 332, 530, 152));
parts.push(`<text x="770" y="524" font-family="${font}" font-size="16" font-weight="600" fill="#C9D4E4">横排字标 · Flux 白 / Hub 蓝（汲取主题 A 令牌）</text>`);

// Construction + meaning
parts.push(`<line x1="60" y1="562" x2="1340" y2="562" stroke="#1E2734"/>`);
parts.push(`<text x="60" y="602" font-family="${font}" font-size="22" font-weight="600" fill="#E8EDF4">构造与语义</text>`);
const ctor = [
  ['01', '分段轨道', '三段蓝青断弧环抱成枢纽\n#5B9BFF → #4285F4 → #22D3EE'],
  ['02', '双流注入', '两条斜向流带从入口汇入\n#6EA8FF → #4285F4'],
  ['03', '脉冲节点', '三颗信号点嵌于断口\n#34D7C6，呼应桌宠生机'],
  ['04', '播放核心', '圆形能量核内嵌播放键\n暗底 #E8EDF4 / 亮底 #0B1220'],
];
ctor.forEach(([n, t, d], i) => {
  const x = 60 + i * 325;
  parts.push(`<rect x="${x}" y="626" width="305" height="126" rx="16" fill="#0E131C" stroke="#1E2734"/>`);
  parts.push(`<text x="${x + 22}" y="660" font-family="${font}" font-size="14" font-weight="700" fill="#4285F4">${n}</text>`);
  parts.push(`<text x="${x + 58}" y="661" font-family="${font}" font-size="18" font-weight="600" fill="#E8EDF4">${t}</text>`);
  d.split('\n').forEach((line, k) => parts.push(`<text x="${x + 22}" y="${696 + k * 26}" font-family="${font}" font-size="14" fill="#8B98AD">${line}</text>`));
});

// Small size legibility + palette
parts.push(`<line x1="60" y1="782" x2="1340" y2="782" stroke="#1E2734"/>`);
parts.push(`<text x="60" y="820" font-family="${font}" font-size="22" font-weight="600" fill="#E8EDF4">小尺寸实测（16 / 24 / 32 / 48 / 64 px）</text>`);
parts.push(`<rect x="60" y="840" width="660" height="130" rx="16" fill="#0B0F15" stroke="#1E2734"/>`);
parts.push(`<rect x="740" y="840" width="600" height="130" rx="16" fill="#F7F9FC" stroke="#D3DDEA"/>`);
[16, 24, 32, 48, 64].forEach((s, i) => {
  const xd = 100 + i * 124, yd = 900 - s / 2;
  const xl = 782 + i * 112, yl = 900 - s / 2;
  parts.push(embed(iconDark, xd, yd, s, s));
  parts.push(embed(iconLight, xl, yl, s, s));
  parts.push(`<text x="${xd + s / 2}" y="955" text-anchor="middle" font-family="${font}" font-size="12" fill="#8B98AD">${s}px</text>`);
  parts.push(`<text x="${xl + s / 2}" y="955" text-anchor="middle" font-family="${font}" font-size="12" fill="#5D697B">${s}px</text>`);
});

// Palette swatches
parts.push(`<text x="60" y="1010" font-family="${font}" font-size="20" font-weight="600" fill="#E8EDF4">色彩规范</text>`);
const swatches = [
  ['#0B0F15', '深底 bg-base'], ['#4285F4', '主蓝 accent'], ['#22D3EE', '能量青'],
  ['#34D7C6', '脉冲绿 / 桌宠'], ['#E8EDF4', '播放键 / 浅字'], ['#F7F9FC', '浅底 bg-base(C)'],
  ['#2563EB', '浅底强调蓝(C)'],
];
swatches.forEach(([hex, label], i) => {
  const x = 60 + i * 184;
  parts.push(`<rect x="${x}" y="1028" width="168" height="46" rx="10" fill="${hex}" stroke="#27334A"/>`);
  parts.push(`<text x="${x + 4}" y="1094" font-family="${font}" font-size="13" font-weight="600" fill="#E8EDF4">${hex}</text>`);
  parts.push(`<text x="${x + 4}" y="1112" font-family="${font}" font-size="12" fill="#8B98AD">${label}</text>`);
});

fs.writeFileSync(path.join(dir, 'brand-board.svg'), svgWrap(W, H, parts.join('')));
png(fs.readFileSync(path.join(dir, 'brand-board.svg'), 'utf8'), W, 'brand-board.png');
console.log('brand assets built');
