<script lang="ts">
  import { onMount } from 'svelte';
  import { bridge } from '../bridge';
  import type { NativeEvent } from '../bridge/types';

  /**
   * 上次异常退出的提示条。
   *
   * 数据来自宿主：启动时 Rust 侧扫 `crash/pending`（信号/panic 留下的记录），
   * 与 `session/current.json` 心跳合并后推一条 `crash.notice` 原生事件。
   * 只有在真的崩过才出现，正常启动这条路径完全静默。
   */
  interface CrashNotice {
    summary: string;
    headline: string;
    kind: string;
    signal: string | null;
    version: string;
    age: string;
    commands: number;
    similar: number;
    report: string;
  }

  let notice = $state<CrashNotice | null>(null);

  onMount(() => {
    return bridge.onNativeEvent((event: NativeEvent) => {
      if (event.topic !== 'crash.notice') return;
      notice = event.payload as unknown as CrashNotice;
    });
  });

  const KIND_LABEL: Record<string, string> = {
    signal: '被信号终止',
    panic: '内部错误',
    unclean_exit: '未正常退出',
  };
</script>

{#if notice}
  <aside class="crash" role="status" aria-live="polite">
    <div class="mark" aria-hidden="true">!</div>
    <div class="body">
      <div class="head">
        <strong>上次没有正常退出</strong>
        <span class="tag">{KIND_LABEL[notice.kind] ?? notice.kind}</span>
        {#if notice.similar > 1}
          <span class="tag warn">同类 {notice.similar} 次</span>
        {/if}
      </div>
      <p class="line">{notice.summary}</p>
      <p class="meta">
        {#if notice.version}版本 {notice.version} · {/if}{#if notice.commands > 0}崩溃前 {notice.commands} 条命令 · {/if}报告
        <code>{notice.report}</code>
      </p>
    </div>
    <button class="close" onclick={() => (notice = null)} aria-label="知道了">知道了</button>
  </aside>
{/if}

<style>
  /* 崩溃横幅：软色底 + 语义色文字走 shell.css 令牌；字号 11/12/14（§7A.2）。
     不用大阴影（§7.8 视觉禁令：禁跨区大扩散阴影），改用 1px 边框 + 左侧 4px 语义条
     做「同一时刻只有一条强提示」的视觉重量。 */
  .crash {
    /* 走常规流而不是 fixed：横幅把页面推下去，不盖住品牌区、导航与状态胶囊。 */
    width: 100%;
    margin: 0 0 16px;
    display: flex;
    gap: 12px;
    align-items: flex-start;
    padding: 12px 14px;
    border: 1px solid var(--warn-fg);
    border-left: 4px solid var(--warn-fg);
    border-radius: 12px;
    background: var(--warn-soft);
    color: var(--text-1);
    font-size: var(--fs-12);
    line-height: 1.6;
  }
  .mark {
    flex: 0 0 22px;
    height: 22px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--warn-fg);
    color: var(--bg-base);
    font-weight: 700;
    font-size: var(--fs-14);
  }
  .body { flex: 1 1 auto; min-width: 0; }
  .head { display: flex; align-items: center; gap: 8px; margin-bottom: 2px; }
  .head strong { font-size: var(--fs-14); color: var(--text-1); }
  .tag {
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--warn-fg);
    font-size: var(--fs-11);
  }
  .tag.warn { color: var(--err-fg); }
  .line {
    margin: 0;
    color: var(--text-2);
    /* panic 消息可能很长：最多两行，超出省略，避免把横幅撑成一面墙。 */
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .meta {
    margin: 4px 0 0;
    color: var(--text-3);
    font-size: var(--fs-11);
    overflow-wrap: anywhere;
  }
  code {
    font: var(--fs-11) ui-monospace, SFMono-Regular, monospace;
    background: var(--code-bg);
    color: var(--code-fg);
    border-radius: 4px;
    padding: 1px 4px;
  }
  .close {
    flex: 0 0 auto;
    min-height: 30px;
    border: 1px solid var(--warn-fg);
    background: transparent;
    color: var(--warn-fg);
    border-radius: 8px;
    padding: 0 12px;
    font: inherit;
    font-size: var(--fs-12);
    cursor: pointer;
  }
  .close:hover { background: var(--chip-bg); }

  /* ── 视觉打磨层：横幅层次与关闭按钮反馈 ── */
  .crash { box-shadow: 0 1px 3px rgba(0, 0, 0, .16); }
  .mark { box-shadow: 0 1px 2px rgba(0, 0, 0, .2); }
  :global([data-theme="C"]) .crash { box-shadow: 0 1px 3px rgba(11, 18, 32, .08); }
  :global([data-theme="C"]) .mark { box-shadow: 0 1px 2px rgba(11, 18, 32, .12); }
  .tag { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .close {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .close:hover { box-shadow: 0 0 0 3px var(--warn-soft); }
</style>
