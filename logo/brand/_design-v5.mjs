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
  <linearGradient id="core" x1="168" y1="168" x2="312" y2="348" gradientUnits="userSpaceOnUse">
    <stop stop-color="#6EA8FF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
</defs>`;

// Chamfered F skeleton shared by tech variants
const fCore = `
  <path d="M168 184 L184 168 H292 L312 188 V224 H224 V328 L204 348 H168 Z" fill="url(#core)"/>
  <path d="M168 240 H284 L304 256 L284 288 H168 Z" fill="url(#core)"/>
  <path d="M264 206 L336 256 L264 306 Z" fill="#E8EDF4"/>`;

// T1: Orbital Hub — segmented circular rail with 45-degree breaks + pulse nodes
const t1 = `${defs}
  <g stroke="url(#tech)" stroke-width="44" stroke-linecap="butt" fill="none">
    <path d="M136.5 155.7 A156 156 0 0 1 375.5 155.7"/>
    <path d="M402.6 202.7 A156 156 0 0 1 283.1 409.6"/>
    <path d="M228.9 409.6 A156 156 0 0 1 109.4 202.7"/>
  </g>
  <g fill="#34D7C6">
    <circle cx="391" cy="178" r="9"/><circle cx="256" cy="412" r="9"/><circle cx="121" cy="178" r="9"/>
  </g>
  ${fCore}`;

// T2: Hex Core — beveled hexagonal rail with cut entry
const t2 = `${defs}
  <path d="M336 117.4 H416 L456 186.7 M456 325.3 L416 394.6 H176 L136 325.3 M136 186.7 L176 117.4 H256"
        stroke="url(#tech)" stroke-width="38" stroke-linejoin="bevel" stroke-linecap="butt" fill="none"/>
  <g fill="#34D7C6">
    <circle cx="436" cy="256" r="9"/><circle cx="296" cy="256" r="7" opacity=".8"/>
  </g>
  ${fCore}`;

// T3: HUD Ring — dual precision rails, tick marks, energy nodes
const t3 = `${defs}
  <circle cx="256" cy="256" r="168" stroke="url(#tech)" stroke-width="10" fill="none" opacity=".65"/>
  <g stroke="url(#tech)" stroke-width="34" stroke-linecap="butt" fill="none">
    <path d="M138 156 A156 156 0 0 1 374 156"/>
    <path d="M402 204 A156 156 0 0 1 282 410"/>
    <path d="M230 410 A156 156 0 0 1 110 204"/>
  </g>
  <g stroke="#8FB6FF" stroke-width="6" stroke-linecap="round" opacity=".8">
    <path d="M256 62 V82"/><path d="M256 430 V450"/>
  </g>
  <g fill="#34D7C6">
    <circle cx="391" cy="178" r="8"/><circle cx="256" cy="412" r="8"/><circle cx="121" cy="178" r="8"/>
  </g>
  ${fCore}`;

const items = [
  { key: 'tech-a', body: t1, label: '科技 A · 分段轨道', sub: '断弧 + 脉冲节点，干净利落', tag: '推荐', note: '三段轨道环抱切角 F，冷青能量节点' },
  { key: 'tech-b', body: t2, label: '科技 B · 六角棱核', sub: '切角六边形，硬核工业感', tag: '备选', note: '直线切角更锐利，偏硬件/极客调性' },
  { key: 'tech-c', body: t3, label: '科技 C · 精密仪表', sub: '双层轨 + 刻度，HUD 质感', tag: '备选', note: '细节最丰富，适合大尺寸与宣传' },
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
  `<text x="60" y="68" font-family="${FONT}" font-size="32" font-weight="700" fill="#E8EDF4">FluxHub · 科技感标志提案</text>`,
  `<text x="60" y="102" font-family="${FONT}" font-size="16" fill="#8B98AD">沿用汇流之环骨架：45° 切角折带 + 分段轨道 + 脉冲节点，蓝青能量渐变</text>`,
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
parts.push(`<text x="60" y="782" font-family="${FONT}" font-size="15" fill="#8B98AD">科技色板：#5B9BFF → #4285F4 → #22D3EE 能量渐变 · #34D7C6 脉冲节点（桌宠薄荷绿） · #E8EDF4 播放核心</text>`);
parts.push(`<text x="60" y="810" font-family="${FONT}" font-size="13" fill="#6F7D94">选定后生成暗/亮底、单色、字标、多尺寸 PNG 与 ICO，并同步到应用图标。</text>`);

const doc = `<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`;
fs.writeFileSync(path.join(dir, 'logo-v5-tech.svg'), doc);
fs.writeFileSync(path.join(dir, 'logo-v5-tech.png'), new Resvg(doc, { fitTo: { mode: 'width', value: W } }).render().asPng());
for (const it of items) fs.writeFileSync(path.join(dir, `variant-${it.key}.svg`), svgDoc(it.body));
console.log('v5 tech built');
