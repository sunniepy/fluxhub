<script lang="ts">
  /**
   * 收藏面板的备份工具条：导出 / 导入 fluxhub-favorites.json 与结果提示。
   * 从 PlayerView 抽出后状态自成一体（切走收藏标签即重置提示），
   * 只有键盘/aria 约定和 favoritesStore 契约需要维护。
   */
  import {
    favorites,
    exportFavoritesJson,
    importFavorites,
    favoritesImportNote,
    FAVORITES_BACKUP_MAX_BYTES,
  } from '../stores/favoritesStore';
  import { downloadBlob } from '../download';

  let fileEl = $state<HTMLInputElement | null>(null);
  let note = $state('');
  let noteErr = $state(false);

  /** 导出收藏为 fluxhub-favorites.json（含标题/地址/收藏时间，便于换机或重装恢复）。 */
  function exportFavoritesFile(): void {
    const list = $favorites;
    if (list.length === 0) return;
    downloadBlob('fluxhub-favorites.json', new Blob([exportFavoritesJson()], { type: 'application/json' }));
    note = `已导出 ${list.length} 条收藏 → fluxhub-favorites.json`;
    noteErr = false;
  }

  /** 导入收藏备份（JSON）：按 URL 去重合并进当前收藏，不覆盖现有条目；坏条目跳过并计数。 */
  async function pickFavoritesFile(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      if (file.size > FAVORITES_BACKUP_MAX_BYTES) throw new Error('文件过大（收藏备份应小于 512KB）');
      const parsed: unknown = JSON.parse(await file.text());
      const res = importFavorites(parsed);
      noteErr = false;
      note = favoritesImportNote(res);
    } catch (error) {
      noteErr = true;
      note = `导入失败：${String((error as Error)?.message ?? error)}`;
    } finally {
      input.value = '';
    }
  }
</script>

<div class="md-fav-tools" role="group" aria-label="收藏备份">
  <input
    bind:this={fileEl}
    class="md-fav-file"
    type="file"
    accept=".json,application/json"
    tabindex="-1"
    aria-hidden="true"
    onchange={(e) => void pickFavoritesFile(e)}
  />
  {#if $favorites.length > 0}
    <button class="md-link focus-corner" type="button" onclick={exportFavoritesFile}>导出收藏</button>
  {/if}
  <button class="md-link focus-corner" type="button" onclick={() => fileEl?.click()}>导入收藏</button>
</div>
{#if note}
  <p class="md-fav-note" class:err={noteErr} role="status" aria-live="polite">{note}</p>
{/if}

<style>
  .md-fav-tools { display: flex; justify-content: flex-end; gap: 2px; margin: 0 4px 6px; }
  .md-fav-file { display: none; }
  .md-link {
    padding: 4px 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--accent);
    font: inherit;
    font-size: var(--fs-11);
    cursor: pointer;
    transition: background-color 140ms var(--ease);
  }
  .md-link:hover { background: var(--row-hover); text-decoration: underline; }
  .md-link:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 1px; }
  .md-fav-note { margin: 0 4px 6px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.4; }
  .md-fav-note.err { color: var(--err-fg); }
</style>
