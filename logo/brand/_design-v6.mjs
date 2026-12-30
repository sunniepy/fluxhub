import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';

const dir = path.resolve('logo/brand');
const S = 'http://www.w3.org/2000/svg';
const FONT = 'Segoe UI, Microsoft YaHei, Arial, sans-serif';
const defs = `<defs>
  <linearGradient id="tech" x1="112" y1="112" x2="404" y2="404" gradientUnits="userSpaceOnUse">
    <stop stop-color="#5B9BFF"/><stop offset=".55" stop-color="#4285F4"/><stop offset="1" stop-color="#22D3EE"/>
  </linearGradient>
  <linearGradient id="core" x1="168" y1="168" x2="360" y2="344" gradientUnits="userSpaceOnUse">
    <stop stop-color="#6EA8FF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
</defs>`;

// N-A: Convergence Core — segmented orbital rail, twin streams feeding a circular play core
const na = `${defs}
  <g stroke="url(#tech)" stroke-width="30" stroke-linecap="butt" fill="none">
    <path d="M141.1 159.6 A150 150 0 0 1 370.9 159.6"/>
    <path d="M396.9 204.7 A150 150 0 0 1 282.1 403.7"/>
    <path d="M229.9 403.7 A150 150 0 0 1 115.1 204.7"/>
  </g>
  <g fill="#34D7C6">
    <circle cx="386" cy="181" r="8"/><circle cx="256" cy="406" r="8"/><circle cx="126" cy="181" r="8"/>
  </g>
  <path d="M128 186 L214 242" stroke="url(#core)" stroke-width="30" stroke-linecap="round"/>
  <path d="M128 326 L214 270" stroke="url(#core)" stroke-width="30" stroke-linecap="round"/>
  <circle cx="292" cy="256" r="72" fill="url(#core)"/>
  <path d="M276 224 L328 256 L276 288 Z" fill="#E8EDF4"/>`;

// N-B: Twin Pulse — two symmetric chamfered energy wings driving a forward play core
const nb = `${defs}
  <path d="M116 142 H296 L340 186 H262 L222 226 H116 Z" fill="url(#tech)"/>
  <path d="M116 370 H296 L340 326 H262 L222 286 H116 Z" fill="url(#tech)"/>
  <path d="M236 204 L332 256 L236 308 Z" fill="#E8EDF4"/>
  <g fill="#34D7C6">
    <circle cx="374" cy="186" r="9"/><circle cx="374" cy="326" r="9"/>
  </g>`;

// N-C: Vortex Core — dual spiral streams around a diamond play nucleus
const nc = `${defs}
  <path d="M148 256 A108 108 0 0 1 364 256" stroke="url(#tech)" stroke-width="44" stroke-linecap="butt" fill="none"/>
  <path d="M364 256 A108 108 0 0 1 148 256" stroke="url(#core)" stroke-width="44" stroke-linecap="butt" fill="none" opacity=".55"/>
  <circle cx="256" cy="256" r="66" fill="#0B0F15" stroke="url(#tech)" stroke-width="14"/>
  <path d="M240 226 L292 256 L240 286 Z" fill="#E8EDF4"/>
  <g fill="#34D7C6">
    <circle cx="148" cy="256" r="9"/><circle cx="364" cy="256" r="9"/>
  </g>`;

const items = [
  { key: 'abstract-a', body: na, label: '抽象 A · 汇聚核心', sub: '双流注入 + 轨道环抱，叙事完整', tag: '推荐', note: '无字母，双流与播放核心一目了然' },
  { key: 'abstract-b', body: nb, label: '抽象 B · 双翼脉冲', sub: '对称切角翼，向前推进感', tag: '备选', note: '速度感强，偏动感/性能调性' },
  { key: 'abstract-c', body: nc, label: '抽象 C · 涡旋核', sub: '双螺旋流带环抱播放核', tag: '备选', note: '流动感最强，适合科技/AI 气质' },
];

const icon = (body) => `<rect x="8" y="8" width="496" height="496" rx="112" fill="#0B0F15"/>
  <rect x="9" y="9" width="494" height="494" rx="111" stroke="rgba(66,133,244,.28)" stroke-width="2"/>${body}`;
const svgDoc = (body) => `<svg xmlns="${S}" width="512" height="512" viewBox="0 0 512 512" fill="none">${icon(body)}</svg>`;
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
const embed = (s, x, y, w, h) => `<svg x="${x}" y="${y}" width="${w}" height="${h}" viewBox="0 0 512 512">${inner(s)}</svg>`;

const W = 1400, H = 840;
const parts = [
  `<rect width="${W}" height="${H}" fill="#070A10"/>`,
  `<defs><pattern id="grid" width="40" height="40" patternUnits="userSpaceOnUse"><path d="M40 0H0V40" fill="none" stroke="#141B26" stroke-width="1"/></pattern></defs>`,
  `<rect width="${W}" height="${H}" fill="url(#grid)" opacity=".7"/>`,
  `<text x="60" y="68" font-family="${FONT}" font-size="32" font-weight="700" fill="#E8EDF4">FluxHub · 纯抽象科技标志提案</text>`,
  `<text x="60" y="102" font-family="${FONT}" font-size="16" fill="#8B98AD">不含任何字母形态 — 以流、汇聚、播放、枢纽构建独立图案</text>`,
  `<line x1="60" y1="128" x2="1340" y2="128" stroke="#1E2734"/>`,
];
const cardW = 410, gap = 25, startX = 60, cardY = 160;
items.forEach((it, i) => {
  const x = startX + i * (cardW + gap), mid = x + cardW / 2, hi = i === 0;
  parts.push(`<rect x="${x}" y="${cardY}" width="${cardW}" height="580" rx="20" fill="${hi ? '#0E1726' : '#0B1018'}" stroke="${hi ? '#4285F4' : '#1E2734'}" stroke-width="${hi ? 2 : 1}"/>`);
  parts.push(`<rect x="${x + 20}" y="${cardY + 18}" width="76" height="26" rx="13" fill="${hi ? 'rgba(66,133,244,.22)' : '#182130'}"/>`);
  parts.push(`<text x="${x + 58}" y="${cardY + 36}" text-anchor="middle" font-family="${FONT}" font-size="13" font-weight="600" fill="${hi ? '#8FB6FF' : '#8B98AD'}">${it.tag}</text>`);
  const doc = svgDoc(it.body);
  parts.push(embed(doc, x + 55, cardY + 62, 300, 300));
  parts.push(`<text x="${mid}" y="${cardY + 396}" text-anchor="middle" font-family="${FONT}" font-size="20" font-weight="600" fill="#E8EDF4">${it.label}</text>`);
  parts.push(`<text x="${mid}" y="${cardY + 424}" text-anchor="middle" font-family="${FONT}" font-size="14" fill="#8B98AD">${it.sub}</text>`);
  parts.push(`<rect x="${x + 20}" y="${cardY + 448}" width="${cardW - 40}" height="86" rx="12" fill="#0B0F15" stroke="#1E2734"/>`);
  [16, 24, 32, 48, 64].forEach((s, k) => {
    const sx = x + 38 + k * 70;
    parts.push(embed(doc, sx, cardY + 482 - s / 2, s, s));
    parts.push(`<text x="${sx + s / 2}" y="${cardY + 522}" text-anchor="middle" font-family="${FONT}" font-size="11" fill="#8B98AD">${s}px</text>`);
  });
  parts.push(`<text x="${x + 20}" y="${cardY + 560}" font-family="${FONT}" font-size="13" fill="#6F7D94">${it.note}</text>`);
});
parts.push(`<text x="60" y="782" font-family="${FONT}" font-size="15" fill="#8B98AD">配色沿用科技色板：#5B9BFF → #4285F4 → #22D3EE 能量渐变 · #34D7C6 脉冲节点 · #E8EDF4 播放核心</text>`);
parts.push(`<text x="60" y="810" font-family="${FONT}" font-size="13" fill="#6F7D94">选定后生成暗/亮底、单色、字标、多尺寸 PNG 与 ICO，并同步到应用图标。</text>`);

const doc = `<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`;
fs.writeFileSync(path.join(dir, 'logo-v6-abstract.svg'), doc);
fs.writeFileSync(path.join(dir, 'logo-v6-abstract.png'), new Resvg(doc, { fitTo: { mode: 'width', value: W } }).render().asPng());
for (const it of items) fs.writeFileSync(path.join(dir, `variant-${it.key}.svg`), svgDoc(it.body));
console.log('v6 abstract built');
