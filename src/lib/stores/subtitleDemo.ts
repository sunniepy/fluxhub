/**
 * 双语字幕视图的内置样例字幕：三种真实格式（SRT / WebVTT / ASS），
 * 都直接喂给宿主 `subtitle_query`（按 filename 后缀选解析器），
 * 不是前端伪造的 cue 列表——解析、翻译、降级全走内核同一条链。
 * 英文句故意混入本地词典命中的词与未命中的句子，用来验收「AI 失效只留原文」。
 */
export type SubFormat = 'srt' | 'vtt' | 'ass';

export interface SubtitleSample {
  id: SubFormat;
  label: string;
  filename: string;
  text: string;
}

const SRT = [
  '1', '00:00:01,000 --> 00:00:03,000', 'hello', '',
  '2', '00:00:03,000 --> 00:00:05,000', 'world', '',
  '3', '00:00:05,000 --> 00:00:07,000', 'play', '',
  '4', '00:00:07,000 --> 00:00:09,000', 'mystery phrase', '',
].join('\n');

const VTT = [
  'WEBVTT',
  '',
  'NOTE 内置示例：WebVTT 头 + 点号时间轴 + 两段式时间',
  '',
  'cue-1',
  '00:00.500 --> 00:02.400',
  'pause',
  '',
  'cue-2',
  '00:02.400 --> 00:04.600',
  'next',
  '',
  'cue-3',
  '00:04.600 --> 00:06.900',
  'settings',
  '',
  'cue-4',
  '00:06.900 --> 00:09.200',
  'back',
  '',
  'cue-5',
  '00:09.200 --> 00:11.800',
  'vtt unknown line',
  '',
].join('\n');

const ASS = [
  '[Script Info]',
  'Title: FluxHub 内置示例',
  'ScriptType: v4.00+',
  '',
  '[V4+ Styles]',
  'Format: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Alignment',
  'Style: Default,Arial,20,&H00FFFFFF,0,0,2',
  '',
  '[Events]',
  'Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text',
  'Dialogue: 0,0:00:01.00,0:00:03.50,Default,,0,0,0,,volume up',
  'Dialogue: 0,0:00:03.50,0:00:06.00,Default,,0,0,0,,loading',
  'Dialogue: 0,0:00:06.00,0:00:08.20,Default,,0,0,0,,ok',
  'Dialogue: 0,0:00:08.20,0:00:10.80,Default,,0,0,0,,ass unknown phrase',
  '',
].join('\n');

export const SUBTITLE_SAMPLES: SubtitleSample[] = [
  { id: 'srt', label: 'SRT · 4 句', filename: 'demo.srt', text: SRT },
  { id: 'vtt', label: 'WebVTT · 5 句', filename: 'demo.vtt', text: VTT },
  { id: 'ass', label: 'ASS · 4 句', filename: 'demo.ass', text: ASS },
];

export const FORMAT_FILENAME: Record<SubFormat, string> = {
  srt: 'import.srt',
  vtt: 'import.vtt',
  ass: 'import.ass',
};
