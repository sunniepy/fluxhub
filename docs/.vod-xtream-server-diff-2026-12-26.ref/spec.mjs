import { readFileSync } from 'node:fs';

const data = JSON.parse(readFileSync('E:/AI/FluxHub/.sheet-materials/20261226_125200/matrix.json', 'utf-8'));
const header = data.columns;
const body = data.rows;

const rows = [
  header.map((h) => ({ v: h, style: 'th' })),
  ...body.map((r) => [
    { v: r['序号'], style: 'num' },
    { v: r['差异点'], style: 'td' },
    { v: r['真实服务端常见形态'], style: 'tdWrap' },
    { v: r['FluxHub 0.6.96 现状'], style: 'tdWrap' },
    { v: r['影响'], style: 'tdWrap' },
    { v: r['分级'], style: 'grade' },
  ]),
];

const last = body.length + 1; // 数据末行行号（表头第 1 行）

export default {
  sheets: [
    {
      name: '差异矩阵',
      rows,
      styles: {
        th: { bold: true, fill: '#4472C4', color: '#FFFFFF', align: 'center', valign: 'center', wrap: true, border: 'thin' },
        td: { valign: 'center', wrap: true, border: 'thin' },
        tdWrap: { valign: 'top', wrap: true, border: 'thin' },
        num: { align: 'center', valign: 'center', border: 'thin' },
        grade: { align: 'center', valign: 'center', bold: true, border: 'thin' },
      },
      freeze: { rows: 1, cols: 0 },
      filter: `A1:F${last}`,
      columns: { A: 6, B: 20, C: 46, D: 46, E: 30, F: 8 },
      validations: [{ range: `F2:F${last}`, list: ['高', '中', '低'] }],
      conditionalFormats: [
        { range: `F2:F${last}`, op: '==', value: '高', style: { fill: '#FFC7CE', color: '#9C0006', bold: true } },
        { range: `F2:F${last}`, op: '==', value: '中', style: { fill: '#FFEB9C', color: '#9C6500', bold: true } },
        { range: `F2:F${last}`, op: '==', value: '低', style: { fill: '#C6EFCE', color: '#006100', bold: true } },
      ],
    },
  ],
};
