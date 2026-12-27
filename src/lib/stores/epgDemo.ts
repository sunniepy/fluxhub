/**
 * 内置示例节目单。不是伪造显示：文本经 `epg_import` 命令进内核，
 * 走完整的 XMLTV 解析 → 去重事务入库 → 跨零点裁剪 → 按日查询链路。
 * 时间按传入的本地零点动态生成，切到任意日期都能用。
 */
const CHANNELS = [
  { id: 'cctv1', name: 'CCTV-1 综合' },
  { id: 'cctv5', name: 'CCTV-5 体育' },
  { id: 'bjtv', name: '北京卫视' },
];

const TITLES = [
  '早间新闻', '生活提示', '午间剧场', '体育现场',
  '纪录片', '晚间新闻', '夜场电影', '专题报道',
  '健康你我', '城市故事', '经济观察', '文化在线',
];

function xmltvTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  const offset = -d.getTimezoneOffset(); // 东八区 = +480 分钟
  const sign = offset >= 0 ? '+' : '-';
  const tz = `${sign}${pad(Math.floor(Math.abs(offset) / 60))}${pad(Math.abs(offset) % 60)}`;
  return `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}` +
    `${pad(d.getHours())}${pad(d.getMinutes())}00 ${tz}`;
}

export function sampleXmltv(dayStart: number): string {
  const lines = ['<?xml version="1.0" encoding="UTF-8"?>', '<tv>'];
  for (const ch of CHANNELS) {
    lines.push(`<channel id="${ch.id}"><display-name>${ch.name}</display-name></channel>`);
  }
  CHANNELS.forEach((ch, ci) => {
    for (let slot = 0; slot < 12; slot++) {
      const start = dayStart + slot * 2 * 3_600_000;
      const stop = start + 2 * 3_600_000;
      const title = TITLES[(slot + ci * 3) % TITLES.length];
      lines.push(
        `<programme start="${xmltvTime(start)}" stop="${xmltvTime(stop)}" channel="${ch.id}">` +
        `<title>${title}</title><desc>示例节目 · ${ch.name}</desc></programme>`,
      );
    }
  });
  // 特意留一个跨零点节目，用来验证裁剪与右缘续播箭头。
  lines.push(
    `<programme start="${xmltvTime(dayStart + 23 * 3_600_000 + 30 * 60_000)}" ` +
    `stop="${xmltvTime(dayStart + 25 * 3_600_000)}" channel="cctv1">` +
    `<title>深夜剧场</title><desc>跨零点示例</desc></programme>`,
  );
  lines.push('</tv>');
  return lines.join('\n');
}
