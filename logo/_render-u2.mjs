import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';
const dir = path.resolve('logo');
const items = [
  { file: 'u2a.svg', label: 'U2-A · 精修内嵌', sub: '圆角 + 光学居中' },
  { file: 'u2b.svg', label: 'U2-B · 白三角', sub: '高对比白播放键' },
  { file: 'u2c.svg', label: 'U2-C · 开口槽', sub: '右侧咬边的播放槽' },
];
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
for (const c of items) {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  fs.writeFileSync(path.join(dir, c.file.replace('.svg', '.png')), new Resvg(svg, { fitTo: { mode: 'width', value: 512 } }).render().asPng());
}
const W = 1180, cardW = 300, gap = (W - 3 * cardW) / 4, cardY = 96;
const parts = [`<rect width="${W}" height="600" fill="#070809"/>`,
  `<text x="${W / 2}" y="52" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="27" font-weight="600" fill="#EDEFF5">U2 · Play Slot 优化</text>`];
items.forEach((c, i) => {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  const cx = gap + i * (cardW + gap), mid = cx + cardW / 2;
  parts.push(`<svg x="${cx}" y="${cardY}" width="${cardW}" height="${cardW}" viewBox="0 0 512 512">${inner(svg)}</svg>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 42}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="22" font-weight="600" fill="#E4E8F0">${c.label}</text>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 72}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="17" fill="#8B94AB">${c.sub}</text>`);
});
fs.writeFileSync(path.join(dir, 'u2-preview.png'), new Resvg(`<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="600" viewBox="0 0 ${W} 600">${parts.join('')}</svg>`, { fitTo: { mode: 'width', value: W } }).render().asPng());
console.log('done');
