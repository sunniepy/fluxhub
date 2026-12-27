/**
 * 插件配置 schema 的共用纯函数（市场详情与设置页共用一份默认值口径）。
 */
import type { ConfigField } from './bridge/types';

/** 配置字段默认值：显式 default 优先；number 取 minimum（缺省 0）；其余按类型给空值。 */
export function fieldDefault(spec: ConfigField): unknown {
  if (spec.default !== undefined) return spec.default;
  switch (spec.type) {
    case 'number': return spec.minimum ?? 0;
    case 'boolean': return false;
    case 'enum': return spec.enum?.[0] ?? '';
    case 'array': return [];
    default: return '';
  }
}