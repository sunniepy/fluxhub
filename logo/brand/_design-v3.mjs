import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';

const dir = path.resolve('logo/brand');
const S = 'http://www.w3.org/2000/svg';
const FONT = 'Segoe UI, Microsoft YaHei, Arial, sans-serif';
const defs = `<defs>
  <linearGradient id="main" x1="100" y1="100" x2="404" y2="404" gradientUnits="userSpaceOnUse">
    <stop stop-color="#5B9BFF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
  <linearGradient id="echo" x1="110" y1="110" x2="400" y2="400" gradientUnits="userSpaceOnUse">
    <stop stop-color="#8FB6FF"/><stop offset="1" stop-color="#4285F4"/>
  </linearGradient>
</defs>`;

// O-A: Offset overlay — complete F in front, complete H behind shifted down-right
const oa = `${defs}
  <!-- H behind -->
  <rect x="184" y="148" width="60" height="256" rx="30" fill="#8FB6FF"/>
  <rect x="344" y="148" width="60" height="256" rx="30" fill="#8FB6FF"/>
  <rect x="184" y="224" width="220" height="64" rx="32" fill="#8FB6FF"/>
  <!-- F in front -->
  <rect x="112" y="112" width="60" height="256" rx="30" fill="url(#main)"/>
  <rect x="112" y="112" width="188" height="60" rx="30" fill="url(#main)"/>
  <rect x="112" y="224" width="160" height="64" rx="32" fill="url(#main)"/>
  <!-- play key at the overlap -->
  <path d="M248 198 L316 256 L248 314 Z" fill="#E8EDF4"/>`;

// O-B: Echo overlay — near-concentric F and H with slight offset (motion trail)
const ob = `${defs}
  <!-- H echo layer -->
  <rect x="132" y="132" width="60" height="264" rx="30" fill="#8FB6FF" opacity=".85"/>
  <rect x="332" y="132" width="60" height="264" rx="30" fill="#8FB6FF" opacity=".85"/>
  <rect x="132" y="228" width="260" height="60" rx="30" fill="#8FB6FF" opacity=".85"/>
  <!-- F front layer -->
  <rect x="112" y="112" width="64" height="264" rx="32" fill="url(#main)"/>
  <rect x="112" y="112" width="188" height="64" rx="32" fill="url(#main)"/>
  <rect x="112" y="216" width="160" height="64" rx="32" fill="url(#main)"/>
  <path d="M252 194 L320 256 L252 318 Z" fill="#E8EDF4"/>`;

// O-C: Diagonal stack — F upper-left, H lower-right, overlapping crossbar
const oc = `${defs}
  <!-- F upper-left -->
  <rect x="112" y="112" width="60" height="224" rx="30" fill="url(#main)"/>
  <rect x="112" y="112" width="184" height="60" rx="30" fill="url(#main)"/>
  <rect x="112" y="212" width="164" height="60" rx="30" fill="url(#main)"/>
  <!-- H lower-right -->
  <rect x="184" y="220" width="60" height="180" rx="30" fill="#8FB6FF"/>
  <rect x="340" y="220" width="60" height="180" rx="30" fill="#8FB6FF"/>
  <rect x="184" y="260" width="216" height="60" rx="30" fill="#8FB6FF"/>
  <path d="M248 206 L316 262 L248 318 Z" fill="#E8EDF4"/>`;

const items = [
  { key: 'overlay-a', body: oa, label: '叠 A · 错位叠印', sub: 'F 前 / H 后，双轨并行', tag: '推荐', note: '两字母完整可辨，错位形成双轨' },
  { key: 'overlay-b', body: ob, label: '叠 B · 流动叠影', sub: '同心微错位 20px，残影感', tag: '备选', note: '轮廓紧凑，具「Flux」流动意象' },
  { key: 'overlay-c', body: oc, label: '叠 C · 对角叠合', sub: 'F 上左 / H 下右，阶梯交叠', tag: '备选', note: '上下错层，中横交叠出播放键' },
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
  `<text x="60" y="68" font-family="${FONT}" font-size="32" font-weight="700" fill="#E8EDF4">FluxHub · F 与 H 叠印提案</text>`,
  `<text x="60" y="102" font-family="${FONT}" font-size="16" fill="#8B98AD">两个完整字母叠在一块，主蓝 F 在前、亮蓝 H 在后，交叠处以白色播放三角收束</text>`,
  `<line x1="60" y1="128" x2="1340" y2="128" stroke="#1E2734"/>`,
];
const cardW = 410, gap = 25, startX = 60, cardY = 160;
items.forEach((it, i) => {
  const x = startX + i * (cardW + gap), mid = x + cardW / 2;
  const hi = i === 0;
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
parts.push(`<text x="60" y="782" font-family="${FONT}" font-size="15" fill="#8B98AD">叠印层次：主蓝 #5B9BFF→#4285F4（F，输入） · 亮蓝 #8FB6FF（H，汇聚） · 白色 #E8EDF4（播放核心）</text>`);
parts.push(`<text x="60" y="810" font-family="${FONT}" font-size="13" fill="#6F7D94">选定后即可生成暗/亮底、字标、多尺寸 PNG 与 ICO，并同步到应用图标。</text>`);

const doc = `<svg xmlns="${S}" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${parts.join('')}</svg>`;
fs.writeFileSync(path.join(dir, 'logo-v3-overlay.svg'), doc);
fs.writeFileSync(path.join(dir, 'logo-v3-overlay.png'), new Resvg(doc, { fitTo: { mode: 'width', value: W } }).render().asPng());
for (const it of items) fs.writeFileSync(path.join(dir, `variant-${it.key}.svg`), svgDoc(it.body));
console.log('v3 overlay built');
