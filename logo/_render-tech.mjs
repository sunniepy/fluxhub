import fs from 'node:fs';
import path from 'node:path';
import { Resvg } from '@resvg/resvg-js';
const dir = path.resolve('logo');
const items = [
  { file: 'tech-1-flux-f.svg', label: 'T1 · Flux F', sub: '扁平蓝 F + 粒子' },
  { file: 'tech-2-node-hub.svg', label: 'T2 · Node Hub', sub: '枢纽 + 四向节点' },
  { file: 'tech-3-chevron-flow.svg', label: 'T3 · Chevron Flow', sub: '流线汇聚到节点' },
];
const inner = (s) => (s.match(/<svg[^>]*>([\s\S]*)<\/svg>/) || [, s])[1];
for (const c of items) {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  fs.writeFileSync(path.join(dir, c.file.replace('.svg', '.png')), new Resvg(svg, { fitTo: { mode: 'width', value: 512 } }).render().asPng());
}
const cardW = 340, cardX = [60, 450, 840], cardY = 96;
const parts = [`<rect width="1240" height="640" fill="#070809"/>`,
  `<text x="620" y="52" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="28" font-weight="600" fill="#EDEFF5">FluxHub · 科技扁平化（几何 · 无吉祥物）</text>`];
items.forEach((c, i) => {
  const svg = fs.readFileSync(path.join(dir, c.file), 'utf8');
  const cx = cardX[i], mid = cx + cardW / 2;
  parts.push(`<svg x="${cx}" y="${cardY}" width="${cardW}" height="${cardW}" viewBox="0 0 512 512">${inner(svg)}</svg>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 44}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="24" font-weight="600" fill="#E4E8F0">${c.label}</text>`);
  parts.push(`<text x="${mid}" y="${cardY + cardW + 76}" text-anchor="middle" font-family="Segoe UI, Arial, sans-serif" font-size="18" fill="#8B94AB">${c.sub}</text>`);
});
fs.writeFileSync(path.join(dir, 'tech-preview.png'), new Resvg(`<svg xmlns="http://www.w3.org/2000/svg" width="1240" height="640" viewBox="0 0 1240 640">${parts.join('')}</svg>`, { fitTo: { mode: 'width', value: 1240 } }).render().asPng());
console.log('done');
