/**
 * 设置备份（`fluxhub-settings.json`）的纯数据层：构建导出载荷 + 解析校验。
 *
 * 从 SettingsView 拆出来有两个目的：
 * 1. 导出时把收藏与「我的播放列表」来源元数据一并带上，换机恢复只需一份文件；
 * 2. 解析规则可脱离 DOM 在 node 探针里直接断言（坏数据不得覆盖现有设置/收藏/播放列表库）。
 *
 * 收藏/播放列表库字段与设置字段彼此独立校验：各自数组坏掉只跳过并提示，不阻断设置导入；
 * 合并始终走 `favoritesStore.importFavorites` / `playlistLibrary.importPlaylistLibrary`（去重、不清空现有）。
 */
import type { AppSettings, DeepPartial } from './settingsStore';
import type { FavoriteItem } from './favoritesStore';
import type { PlaylistLibraryEntry } from './playlistLibrary';

/** 设置备份文件大小上限：纯设置+收藏正常仅几十 KB，超过即拒绝，避免把超大非备份 JSON 读进内存。 */
export const SETTINGS_BACKUP_MAX_BYTES = 2 * 1024 * 1024;

/** 设置备份大小边界校验：超限返回给用户的明确文案，未超限返回 null。 */
export function settingsBackupSizeError(size: number): string | null {
  return Number.isFinite(size) && size > SETTINGS_BACKUP_MAX_BYTES
    ? '文件过大（设置备份应小于 2MB）'
    : null;
}

export const IMPORT_GROUP_TEXT: Record<string, string> = {
  appearance: '外观', playback: '播放', voice: '语音播报', reader: '阅读',
  privacy: '隐私与日志', translation: '翻译', ai: '云端 AI', playlist: '播放列表',
};

export interface SettingsBackupFile {
  app: 'FluxHub';
  kind: 'settings';
  exportedAt: string;
  version: string;
  settings: Record<string, unknown>;
  favorites: FavoriteItem[];
  /** 「我的播放列表」来源引用元数据（不含频道副本）；旧文件可缺省。 */
  playlistLibrary: PlaylistLibraryEntry[];
}

/** 构建导出载荷：「最近导入」是本机临时路径，导出前剥掉；播放列表库只带来源引用元数据。 */
export function buildSettingsBackup(
  settings: AppSettings,
  favorites: FavoriteItem[],
  version: string,
  exportedAt = new Date().toISOString(),
  playlistLibrary: PlaylistLibraryEntry[] = [],
): SettingsBackupFile {
  return {
    app: 'FluxHub',
    kind: 'settings',
    exportedAt,
    version,
    settings: { ...settings, playlist: { ...settings.playlist, recents: [] } },
    favorites: favorites.map((f) => ({ ...f })),
    playlistLibrary: playlistLibrary.map((e) => ({ ...e })),
  };
}

export interface ParsedSettingsBackup {
  /** 可直接交给 setSettings 的设置组（未知字段保留，由 store 逐字段校验/回默认）。 */
  payload: DeepPartial<AppSettings>;
  /** 文件里包含且被识别的设置组键。 */
  groups: string[];
  /** 随设置一起导出的收藏条目；没有该字段或格式无效时为 null。 */
  favorites: unknown[] | null;
  /** 文件带 favorites 字段但不是数组：提示用户已跳过，不覆盖现有收藏。 */
  favoritesInvalid: boolean;
  /** 随设置导出的「我的播放列表」来源元数据；没有该字段或格式无效时为 null。 */
  playlistLibrary: unknown[] | null;
  /** 文件带 playlistLibrary 字段但不是数组：提示用户已跳过，不覆盖现有库。 */
  playlistLibraryInvalid: boolean;
}

/** 解析设置备份：兼容带外层壳（`{settings, favorites,...}`）与旧版裸设置对象。 */
export function parseSettingsBackup(raw: unknown): ParsedSettingsBackup {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('不是 FluxHub 设置文件（应为 JSON 对象）');
  }
  const rec = raw as Record<string, unknown>;
  const wrapped = 'settings' in rec;
  const body = wrapped ? rec.settings : rec;
  if (!body || typeof body !== 'object' || Array.isArray(body) || !('appearance' in body) || !('playback' in body)) {
    throw new Error('缺少 appearance / playback 字段，不是 FluxHub 设置文件');
  }
  // 导入时忽略对方文件里的「最近导入」：那是别人机器上的路径，不能覆盖本机记录。
  const imported = { ...(body as Record<string, unknown>) };
  if (imported.playlist && typeof imported.playlist === 'object' && !Array.isArray(imported.playlist)) {
    const pl = { ...(imported.playlist as Record<string, unknown>) };
    delete pl.recents;
    if (Object.keys(pl).length > 0) imported.playlist = pl;
    else delete imported.playlist;
  }
  const groups = Object.keys(imported).filter((k) => k in IMPORT_GROUP_TEXT);
  let favorites: unknown[] | null = null;
  let favoritesInvalid = false;
  if (wrapped && 'favorites' in rec) {
    if (Array.isArray(rec.favorites)) favorites = rec.favorites;
    else favoritesInvalid = true;
  }
  let playlistLibrary: unknown[] | null = null;
  let playlistLibraryInvalid = false;
  if (wrapped && 'playlistLibrary' in rec) {
    if (Array.isArray(rec.playlistLibrary)) playlistLibrary = rec.playlistLibrary;
    else playlistLibraryInvalid = true;
  }
  return {
    payload: imported as DeepPartial<AppSettings>,
    groups,
    favorites,
    favoritesInvalid,
    playlistLibrary,
    playlistLibraryInvalid,
  };
}
