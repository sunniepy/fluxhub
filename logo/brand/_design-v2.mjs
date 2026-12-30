import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';

const dir = path.resolve('logo/brand');
const S = 'http://www.w3.org/2000/svg';
const FONT = 'Segoe UI, Microsoft YaHei, Arial, sans-serif';
const defs = `<defs>
  <linearGradient id="main" x1="116" y1="116" x2="396" y2="396" gradientUnits="userSpaceOnUse">
    <stop stop-color="#5B9BFF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
</defs>`;

// V1: current F+H monogram (shared stem, rounded)
const v1 = `${defs}
  <rect x="118" y="120" width="66" height="272" rx="33" fill="url(#main)"/>
  <rect x="118" y="120" width="178" height="66" rx="33" fill="url(#main)"/>
  <rect x="160" y="223" width="120" height="66" rx="33" fill="url(#main)"/>
  <rect x="328" y="120" width="66" height="272" rx="33" fill="#8FB6FF"/>
  <path d="M252 202 L326 256 L252 310 Z" fill="#E8EDF4"/>`;

// A: Balanced — unified 64 stroke, blue bar bridges to right stem so H reads clearly
const a = `${defs}
  <rect x="116" y="116" width="64" height="280" rx="32" fill="url(#main)"/>
  <rect x="116" y="116" width="188" height="64" rx="32" fill="url(#main)"/>
  <rect x="148" y="224" width="188" height="64" rx="32" fill="url(#main)"/>
  <rect x="332" y="116" width="64" height="280" rx="32" fill="#8FB6FF"/>
  <path d="M264 198 L322 256 L264 314 Z" fill="#E8EDF4"/>`;

// B: Angular — 45-degree chamfers, crisp tech edge, bridged H bar
const b = `${defs}
  <path d="M116 116 H180 V360 L148 396 L116 360 Z" fill="url(#main)"/>
  <path d="M116 116 H272 L304 148 V180 H116 Z" fill="url(#main)"/>
  <path d="M148 224 H336 V288 H148 Z" fill="url(#main)"/>
  <path d="M332 116 H396 V360 L364 396 L332 360 Z" fill="#8FB6FF"/>
  <path d="M270 198 L322 256 L270 314 Z" fill="#E8EDF4"/>`;

// C: Fluid — curved strokes, converging streams, bridged H bar
const c = `${defs}
  <g fill="none" stroke-linecap="round" stroke-linejoin="round">
    <path d="M148 396 C148 312 134 214 148 148 Q150 120 180 120 L288 120" stroke="url(#main)" stroke-width="64"/>
    <path d="M142 256 Q230 242 336 256" stroke="url(#main)" stroke-width="64"/>
    <path d="M364 396 C364 312 378 214 364 148" stroke="#8FB6FF" stroke-width="64"/>
  </g>
  <path d="M264 200 L322 256 L264 312 Z" fill="#E8EDF4"/>`;

const items = [
  { key: 'v1', body: v1, label: '现行 · 共享竖干', sub: '66 笔画 / 圆角稳妥', tag: '当前定稿' },
  { key: 'a', body: a, label: 'A · 均衡 Balanced', sub: '64 统一笔画 / 精确对称', tag: '推荐升级' },
  { key: 'b', body: b, label: 'B · 锐利 Angular', sub: '45° 斜切 / 科技硬朗', tag: '备选' },
  { key: 'c', body: c, label: 'C · 流动 Fluid', sub: '曲线流线 / 汇聚动势', tag: '备选' },
];

const icon = (body) => `<rect x="8" y="8" width="496" height="496" rx="112" fill="#0B0F15"/>
  <rect x="9" y="9" width="494" height="494" rx="111" stroke="rgba(66,133,244,.28)" stroke-width="2"/>
  ${body}`;
const svgDoc = (body) => `<svg xmlns="${S}" width="512" height="512" viewBox="0 0 512 512" fill="none">${icon(body)}</svg>`;
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
const embed = (s, x, y, w, h) => `<svg x="${x}" y="${y}" width="${w}" height="${h}" viewBox="0 0 512 512">${inner(s)}</svg>`;

const W = 1400, H = 860;
const parts = [
  `<rect width="${W}" height="${H}" fill="#070A10"/>`,
  `<defs><pattern id="grid" width="40" height="40" patternUnits="userSpaceOnUse"><path d="M40 0H0V40" fill="none" stroke="#141B26" stroke-width="1"/></pattern></defs>`,
  `<rect width="${W}" height="${H}" fill="url(#grid)" opacity=".7"/>`,
  `<text x="60" y="68" font-family="${FONT}" font-size="32" font-weight="700" fill="#E8EDF4">FluxHub · F × H 组合深化提案</text>`,
  `<text x="60" y="102" font-family="${FONT}" font-size="16" fill="#8B98AD">中横贯通右竖强化 H 读感，白色播放三角叠加其上；三种几何气质：均衡 / 锐利 / 流动</text>`,
  `<line x1="60" y1="128" x2="1340" y2="128" stroke="#1E2734"/>`,
];

const cardW = 305, gap = 20, startX = 60, cardY = 160;
items.forEach((it, i) => {
  const x = startX + i * (cardW + gap);
  const mid = x + cardW / 2;
  const highlight = it.key === 'a';
  parts.push(`<rect x="${x}" y="${cardY}" width="${cardW}" height="590" rx="20" fill="${highlight ? '#0E1726' : '#0B1018'}" stroke="${highlight ? '#4285F4' : '#1E2734'}" stroke-width="${highlight ? 2 : 1}"/>`);
  parts.push(`<rect x="${x + 20}" y="${cardY + 18}" width="76" height="26" rx="13" fill="${highlight ? 'rgba(66,133,244,.22)' : '#182130'}"/>`);
  parts.push(`<text x="${x + 58}" y="${cardY + 36}" text-anchor="middle" font-family="${FONT}" font-size="13" font-weight="600" fill="${highlight ? '#8FB6FF' : '#8B98AD'}">${it.tag}</text>`);
  const doc = svgDoc(it.body);
  parts.push(embed(doc, x + 22.5, cardY + 62, 260, 260));
  parts.push(`<text x="${mid}" y="${cardY + 358}" text-anchor="middle" font-family="${FONT}" font-size="19" font-weight="600" fill="#E8EDF4">${it.label}</text>`);
  parts.push(`<text x="${mid}" y="${cardY + 386}" text-anchor="middle" font-family="${FONT}" font-size="14" fill="#8B98AD">${it.sub}</text>`);
  // small size test strip
  parts.push(`<rect x="${x + 20}" y="${cardY + 414}" width="${cardW - 40}" height="96" rx="12" fill="#0B0F15" stroke="#1E2734"/>`);
  [16, 24, 32, 48].forEach((s, k) => {
    const sx = x + 46 + k * 64;
    parts.push(embed(doc, sx, cardY + 446 - s / 2, s, s));
    parts.push(`<text x="${sx + s / 2}" y="${cardY + 492}" text-anchor="middle" font-family="${FONT}" font-size="11" fill="#8B98AD">${s}px</text>`);
  });
  parts.push(`<text x="${x + 20}" y="${cardY + 552}" font-family="${FONT}" font-size="13" fill="#6F7D94">${i === 0 ? '三角与右轨留 2px 缝，H 读感偏弱' : i === 1 ? '64 统一笔画，蓝横贯通右竖，H 明确' : i === 2 ? '45° 切角 + 横贯通，科技硬朗' : '双轨微弧内收，横贯通汇向播放核心'}</text>`);
});
parts.push(`<text x="60" y="802" font-family="${FONT}" font-size="15" fill="#8B98AD">选型建议：主程序图标优先 A（小尺寸最稳、几何统一）；品牌贴纸/宣传物料可用 B 或 C 做气质延展。</text>`);
parts.push(`<text x="60" y="830" font-family="${FONT}" font-size="13" fill="#6F7D94">配色统一沿用主题令牌：#0B0F15 底 · #5B9BFF→#4285F4 主蓝 · #8FB6FF 双轨 · #E8EDF4 播放键</text>`);

fs.writeFileSync(path.join(dir, 'logo-v2-compare.svg'), `<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`);
fs.writeFileSync(path.join(dir, 'logo-v2-compare.png'), new Resvg(`<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`, { fitTo: { mode: 'width', value: W } }).render().asPng());

// Also emit standalone SVG for each variant
for (const it of items) {
  fs.writeFileSync(path.join(dir, `variant-${it.key}.svg`), svgDoc(it.body));
}
console.log('v2 compare built');
