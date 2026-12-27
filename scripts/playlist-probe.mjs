#!/usr/bin/env node
/**
 * S5 播放列表纯模型（`playlistModel.ts`）与会话态（`playlistSession.ts`）的 node 侧单测。
 *
 * 为什么需要它：筛选 / 多词 AND / 三种排序 / 分组命中 / 虚拟窗口 / 高亮片段
 * 全是纯计算，`tsc` 只能验类型，验不了「0 命中的分组清不清零」「排序稳不稳」
 * 「窗口 padding 对不对」。这些规则一旦错，表现是列表跳行或序号指错，必须钉住。
 *
 * 本文件只负责按固定顺序装配用例；基础设施在 probe/playlist-harness.mjs，
 * 用例按域拆在 probe/cases/ 下，互不 import。
 *
 * 用法：`npm run probe:playlist`（失败退出码非 0，可直接进 CI）
 */
import { createProbe } from './probe/playlist-harness.mjs';
import modelQuery from './probe/cases/model-query.mjs';
import modelView from './probe/cases/model-view.mjs';
import session from './probe/cases/session.mjs';
import liveRecovery from './probe/cases/liveRecovery.mjs';
import recentPath from './probe/cases/recent-path.mjs';

const { M, check, section, finish } = createProbe();
const ctx = { M, check, section };

// 顺序即输出顺序，写死在数组里，不依赖 import 副作用。
let boom = null;
try {
  for (const useCase of [modelQuery, modelView, session, liveRecovery, recentPath]) useCase(ctx);
} catch (err) {
  boom = err;
}

// 无论跑完还是中途抛异常，都走 finish()：清临时目录 + 出汇总 + 定退出码。
finish(boom);
