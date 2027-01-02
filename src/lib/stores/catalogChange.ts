/**
 * 中枢目录变更明细的「人话化」（R87）：纯函数，供刷新详情与探针共用。
 *
 * 为什么要这一层：中枢给的 `id` 是稳定身份键 `rh:{归一标题}|{归一分组}`，`fields` 是
 * 8 个英文字段名。两样东西都是**机器契约**，直接贴到界面上（R85 就是这么干的）用户看到的是
 * `rh:影视演示2|演示频道:status; rh:综合演示1|演示频道:logo`——带竖线、带冒号、带英文字段名的一行编码。
 *
 * 抽成纯函数的理由和 `lineBadge` 一样：这里有四个容易写错又难从界面上看出来的分支
 * （下线的条目没有字段明细、空 `fields` 分「不可知」与「下线」两种、id 里没有 `|` 的回落、
 * 超出上限要折成「另有 N 条」），写在模板里只能靠肉眼，抽出来能在 node 里真跑。
 *
 * 语义边界：这里只负责**怎么说**，不做任何去留判断——一条变更要不要覆盖本地线路，
 * 在 `catalog_sync.patch` 里定，本模块不认识那次决策。
 */
import type { CatalogFieldNote } from './sourceModel';

/** 中枢 8 维字段名 → 用户看得懂的说法（与中枢 `CATALOG_SIG_FIELDS` 一一对应）。 */
export const FIELD_LABELS: Record<string, string> = {
  title: '标题',
  group: '分组',
  logo: '台标',
  url: '主地址',
  alts: '备线',
  kind: '类型',
  status: '探活',
  source: '来源',
};

export interface ChangeRow {
  /** 原始身份键，给 `{#each}` 当 key 用。 */
  key: string;
  /** 频道标题（从身份键里解出来的那一半）。 */
  title: string;
  /** 频道分组，解不出来就是空串。 */
  group: string;
  op: string;
  /** 更新 / 下线 / 其他（原样）。 */
  opLabel: string;
  /** 「标题、台标」或「明细不可知」或「下线」。 */
  detail: string;
}

export interface ChangeSummary {
  rows: ChangeRow[];
  /** 没展示出来的条数（截断 + 中枢侧超出上限的部分）。0 表示全展示了。 */
  more: number;
}

/**
 * 把身份键解回「标题 + 分组」。
 *
 * - `rh:影视演示2|演示频道` → `{title:'影视演示2', group:'演示频道'}`
 * - 不含 `rh:` 前缀（老中枢的 `{source_id}-{idx}` 或手工塞进来的东西）→ 整串当标题，
 *   分组留空。**不猜**：猜错的标题比一串编号更误导。
 * - 用 `lastIndexOf('|')` 而不是 `indexOf`：分组在键尾，标题里万一真含竖线（归一化没剥干净），
 *   从右边切才不会把标题腰斩。
 */
export function decodeChannelId(id: string): { title: string; group: string } {
  const raw = (id ?? '').trim();
  if (!raw.startsWith('rh:')) return { title: raw, group: '' };
  const body = raw.slice(3);
  const cut = body.lastIndexOf('|');
  if (cut <= 0) return { title: body, group: '' };
  return { title: body.slice(0, cut), group: body.slice(cut + 1) };
}

/** 单个字段名的说法；中枢将来加了新维度、这一侧还没跟上时，原样显示而不是吞掉。 */
export function fieldLabel(field: string): string {
  const key = (field ?? '').trim();
  if (!key) return '';
  return FIELD_LABELS[key] ?? key;
}

/** 更新 / 下线。别的 `op` 原样返回——认不出就别替它编一个词。 */
export function opLabel(op: string): string {
  if (op === 'delete') return '下线';
  if (op === 'upsert') return '更新';
  return op ?? '';
}

/**
 * 一条变更的说明。
 *
 * 三个分支必须分开，因为它们的**确定性不同**：
 * - `op === 'delete'`：整条没了，没有「哪几项」这回事；
 * - `fields` 为空且不是下线：中枢说改了但说不清哪项（新建 / 老库升级后的首变），
 *   显示成「无变化」就是替中枢撒谎；
 * - 有字段：翻译成中文并去重保序。
 */
export function describeChange(note: CatalogFieldNote): string {
  if (note.op === 'delete') return '下线';
  const fields = note.fields ?? [];
  if (fields.length === 0) return '明细不可知';
  const seen = new Set<string>();
  const labels: string[] = [];
  for (const f of fields) {
    const label = fieldLabel(f);
    if (!label || seen.has(label)) continue;
    seen.add(label);
    labels.push(label);
  }
  return labels.length > 0 ? labels.join('、') : '明细不可知';
}

/** 默认只展示这么多行，其余折成「另有 N 条」。 */
export const CHANGE_ROW_LIMIT = 5;

/**
 * 汇总成可直接渲染的列表。
 *
 * `fieldsMore` 是中枢侧被上限截掉的条数（`RefreshReport.catalog_fields_more`）：
 * 它和本地截断要**加在一起**说，否则「另有 3 条」会漏报——用户以为就在这 3 条里，
 * 其实后面还有。
 */
export function summarizeChanges(
  notes: CatalogFieldNote[] | undefined,
  fieldsMore = 0,
  limit = CHANGE_ROW_LIMIT
): ChangeSummary {
  const list = notes ?? [];
  const cap = Math.max(0, limit);
  const rows: ChangeRow[] = list.slice(0, cap).map((n) => {
    const { title, group } = decodeChannelId(n.id);
    return {
      key: n.id,
      title,
      group,
      op: n.op,
      opLabel: opLabel(n.op),
      detail: describeChange(n),
    };
  });
  const localMore = Math.max(0, list.length - rows.length);
  const more = localMore + Math.max(0, fieldsMore || 0);
  return { rows, more };
}
