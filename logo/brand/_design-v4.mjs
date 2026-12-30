import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';

const dir = path.resolve('logo/brand');
const S = 'http://www.w3.org/2000/svg';
const FONT = 'Segoe UI, Microsoft YaHei, Arial, sans-serif';
const defs = `<defs>
  <linearGradient id="main" x1="112" y1="112" x2="400" y2="400" gradientUnits="userSpaceOnUse">
    <stop stop-color="#5B9BFF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
</defs>`;

// P1: Confluence Ring — open circular hub + F/H skeleton inside, play key at core
const p1 = `${defs}
  <path d="M 136.5 356.3 A 156 156 0 1 0 136.5 155.7" stroke="#8FB6FF" stroke-width="52" stroke-linecap="round" fill="none"/>
  <rect x="168" y="168" width="56" height="176" rx="28" fill="url(#main)"/>
  <rect x="168" y="168" width="144" height="56" rx="28" fill="url(#main)"/>
  <rect x="168" y="240" width="120" height="56" rx="28" fill="url(#main)"/>
  <path d="M272 206 L338 256 L272 306 Z" fill="#E8EDF4"/>`;

// P2: Flow Ribbon — one continuous folded band (F turn + H turn), play key in the fold
const p2 = `${defs}
  <path d="M148 384 V144 H324 V256 H224 V384" stroke="url(#main)" stroke-width="60" stroke-linecap="round" stroke-linejoin="round" fill="none"/>
  <path d="M264 206 L318 256 L264 306 Z" fill="#E8EDF4"/>`;

// P3: Knockout Block — solid rounded square, F/H carved out in negative space
const p3 = `${defs}
  <rect x="112" y="112" width="288" height="288" rx="72" fill="url(#main)"/>
  <g fill="#0B0F15">
    <rect x="160" y="160" width="48" height="192" rx="24"/>
    <rect x="160" y="160" width="176" height="48" rx="24"/>
    <rect x="160" y="240" width="144" height="48" rx="24"/>
  </g>
  <path d="M282 212 L338 256 L282 300 Z" fill="#E8EDF4"/>`;

const items = [
  { key: 'pattern-a', body: p1, label: '图案 A · 汇流之环', sub: '开口圆环 + 内嵌双横，Hub 枢纽感', tag: '推荐', note: '环即 H 右轨，内骨架神似 F，播放核心居中' },
  { key: 'pattern-b', body: p2, label: '图案 B · 折流徽记', sub: '一条连续折带，一笔成 F 与 H', tag: '备选', note: '流线一气呵成，最贴「Flux」流动语义' },
  { key: 'pattern-c', body: p3, label: '图案 C · 负空间块', sub: '整块圆角方，镂空出 F 与 H', tag: '备选', note: '极简块面，小尺寸对比最强' },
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
  `<text x="60" y="68" font-family="${FONT}" font-size="32" font-weight="700" fill="#E8EDF4">FluxHub · 图案化标志提案</text>`,
  `<text x="60" y="102" font-family="${FONT}" font-size="16" fill="#8B98AD">以独立图案为主体，F 与 H 的形态神似地融入其中 — 不做字母硬拼</text>`,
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
parts.push(`<text x="60" y="782" font-family="${FONT}" font-size="15" fill="#8B98AD">统一配色：#0B0F15 底 · #5B9BFF→#4285F4 主蓝 · #8FB6FF 辅蓝 · #E8EDF4 播放核心</text>`);
parts.push(`<text x="60" y="810" font-family="${FONT}" font-size="13" fill="#6F7D94">选定图案后可生成暗/亮底、单色、字标、多尺寸 PNG 与 ICO，并同步到应用图标。</text>`);

const doc = `<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`;
fs.writeFileSync(path.join(dir, 'logo-v4-pattern.svg'), doc);
fs.writeFileSync(path.join(dir, 'logo-v4-pattern.png'), new Resvg(doc, { fitTo: { mode: 'width', value: W } }).render().asPng());
for (const it of items) fs.writeFileSync(path.join(dir, `variant-${it.key}.svg`), svgDoc(it.body));
console.log('v4 pattern built');
