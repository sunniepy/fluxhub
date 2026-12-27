/* 样本：三组四条，故意带同名标题与大小写混排 ---- */
export const item = (index, title, group, url) => ({
  index,
  id: `i${index}`,
  title,
  url,
  group,
  logo: null,
});

export const items = [
  item(0, 'CCTV-1 综合', '央视', 'http://example.com/cctv1.m3u8'),
  item(1, 'CCTV-2 财经', '央视', 'http://example.com/cctv2.m3u8'),
  item(2, '湖南卫视', '卫视', 'http://example.com/hunan.m3u8'),
  item(3, 'CCTV-1 综合', '卫视', 'http://example.com/dup.m3u8'),
];

export const groups = [
  { name: '央视', count: 2 },
  { name: '卫视', count: 2 },
];

export const names = (list) => list.map((i) => i.index);
