import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';
const dir = path.resolve('logo');
const items = [
  { file: 's1-circle.svg', label: 'S1 · Circle', sub: '圆形 + 播放 + 粒子' },
  { file: 's2-squircle.svg', label: 'S2 · Squircle', sub: '超椭圆 + 内框' },
  { file: 's3-f-play.svg', label: 'S3 · F + Play', sub: 'F 的横笔变播放键' },
  { file: 's4-hex-node.svg', label: 'S4 · Hex Node', sub: '六边 + 节点续入播放' },
];
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
for (const c of items) {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  fs.writeFileSync(path.join(dir, c.file.replace('.svg', '.png')), new Resvg(svg, { fitTo: { mode: 'width', value: 512 } }).render().asPng());
}
const W = 1180, cardW = 250, gap = (W - 4 * cardW) / 5, cardY = 92;
const parts = [`<rect width="${W}" height="560" fill="#070809"/>`,
  `<text x="${W / 2}" y="50" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="26" font-weight="600" fill="#EDEFF5">FluxHub · 外形几何 × 细节/字母</text>`];
items.forEach((c, i) => {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  const cx = gap + i * (cardW + gap), mid = cx + cardW / 2;
  parts.push(`<svg x="${cx}" y="${cardY}" width="${cardW}" height="${cardW}" viewBox="0 0 512 512">${inner(svg)}</svg>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 40}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="21" font-weight="600" fill="#E4E8F0">${c.label}</text>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 68}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="16" fill="#8B94AB">${c.sub}</text>`);
});
fs.writeFileSync(path.join(dir, 'shape-preview.png'), new Resvg(`<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="560" viewBox="0 0 ${W} 560">${parts.join('')}</svg>`, { fitTo: { mode: 'width', value: W } }).render().asPng());
console.log('done');
