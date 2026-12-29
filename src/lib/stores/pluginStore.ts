import { writable } from 'svelte/store';
import { bridge, type PluginMeta } from '../bridge';

export const pluginStore = writable<PluginMeta[]>([]);
export const pluginError = writable('');

/** 一条插件配置的元信息（`plugin_config_list` 的回包，不含配置正文）。 */
export interface PluginConfigMeta {
  pluginId: string;
  bytes: number;
  updatedAt: number;
}

/**
 * 「这个插件配过没有」的唯一读点：`plugin_config_list` 是宿主回包的事实。
 *
 * 不回正文：列表只用来在设置页标一个「已存配置」，正文由插件自己的表单按 id 取
 * （`plugin_config_get`）——一次把 12 份 JSON 拉进首屏既没必要也拖慢开页。
 */
export const pluginConfigs = writable<Record<string, PluginConfigMeta>>({});
export const pluginConfigError = writable('');

export async function loadPluginConfigs(): Promise<void> {
  try {
    const reply = await bridge.sendCommand<{ items?: PluginConfigMeta[] }>('plugin_config_list');
    const map: Record<string, PluginConfigMeta> = {};
    // 浏览器预览没有这条命令（回 undefined），当成「一条都没有」，不报错——
    // 预览环境本来就不该有库，报错只会让人以为坏了。
    for (const item of reply?.items ?? []) map[item.pluginId] = item;
    pluginConfigs.set(map);
    pluginConfigError.set('');
  } catch (error) {
    pluginConfigError.set(String(error));
  }
}

/**
 * 清空一个插件的配置。删除后重拉列表，不做本地乐观更新——
 * 「界面已清空、库里还在」是这类操作最坏的失败方式。
 */
export async function clearPluginConfig(pluginId: string): Promise<void> {
  try {
    await bridge.sendCommand('plugin_config_delete', { pluginId });
    pluginConfigError.set('');
  } catch (error) {
    pluginConfigError.set(String(error));
  }
  await loadPluginConfigs();
}

/**
 * P3：打开某插件的配置正文。返回宿主事实（未配过就是 `{}`），
 * 草稿由调用方按 schema 填默认值——store 不留镜像，避免「表单改了、库没改」。
 */
export async function readPluginConfig(pluginId: string): Promise<Record<string, unknown>> {
  try {
    const reply = await bridge.sendCommand<{ config?: Record<string, unknown> | null }>(
      'plugin_config_get',
      { pluginId },
    );
    pluginConfigError.set('');
    return reply?.config ?? {};
  } catch (error) {
    pluginConfigError.set(String(error));
    return {};
  }
}

/** 整份覆盖写。写完重拉元信息，界面上的「已存配置 N B」才不会滞后。 */
export async function savePluginConfig(
  pluginId: string,
  config: Record<string, unknown>,
): Promise<void> {
  try {
    await bridge.sendCommand('plugin_config_set', { pluginId, config });
    pluginConfigError.set('');
  } catch (error) {
    pluginConfigError.set(String(error));
  }
  await loadPluginConfigs();
}

/** 插件配置备份（fluxhub-config.json）大小上限：与设置备份同口径，避免误选大文件整份读入。 */
export const PLUGIN_BACKUP_MAX_BYTES = 2 * 1024 * 1024;

/** 取宿主生成的备份对象；下载成 JSON 文件由界面负责（store 不碰 DOM）。 */
export async function exportPluginConfigs(): Promise<Record<string, unknown>> {
  try {
    const reply = await bridge.sendCommand<Record<string, unknown>>('plugin_config_export');
    pluginConfigError.set('');
    return reply ?? {};
  } catch (error) {
    pluginConfigError.set(String(error));
    throw error;
  }
}

/** 恢复备份。跳过项由回包给出，界面要明确展示，不能默默吞掉。 */
export async function importPluginConfigs(
  payload: Record<string, unknown>,
): Promise<{ applied: number; skipped: Array<{ pluginId: string; reason: string }> }> {
  try {
    const reply = await bridge.sendCommand<{
      applied?: number;
      skipped?: Array<{ pluginId: string; reason: string }>;
    }>('plugin_config_import', { payload });
    pluginConfigError.set('');
    await loadPluginConfigs();
    return { applied: reply?.applied ?? 0, skipped: reply?.skipped ?? [] };
  } catch (error) {
    pluginConfigError.set(String(error));
    throw error;
  }
}

export async function scanPlugins() {
  try {
    pluginStore.set(await bridge.sendCommand<PluginMeta[]>('plugin_scan_all'));
    pluginError.set('');
  } catch (error) {
    pluginError.set(String(error));
  }
}

/**
 * 启停状态是否已落盘（`plugin_set_enabled` 的回包）。
 *
 * 临时库时启停只活到本次进程退出——界面必须说得出这一句，否则用户会以为
 * 「我停用了，下次开还是停用」。空串 = 还没操作过，不显示。
 */
export const pluginStateStorage = writable<'persistent' | 'ephemeral' | ''>('');

/**
 * 启用 / 停用一个插件。
 *
 * 改的是**宿主进程级注册表**（`plugin_set_enabled`），不是本地状态：开关的真值
 * 在注册表的 `enabled` 集合里，前端只是它的视图。所以这里写完立刻重扫，
 * 不做本地乐观更新——「界面关掉了、宿主还在用」是这类开关最坏的失败方式。
 */
export async function setPluginEnabled(pluginId: string, enabled: boolean): Promise<void> {
  try {
    const reply = await bridge.sendCommand<{ storage?: string }>('plugin_set_enabled', { pluginId, enabled });
    const storage = reply?.storage;
    pluginStateStorage.set(storage === 'persistent' ? 'persistent' : storage === 'ephemeral' ? 'ephemeral' : '');
    pluginError.set('');
  } catch (error) {
    pluginError.set(String(error));
  }
  await scanPlugins();
}

/** 卸载报告（`plugin_uninstall` 回包）。residue 必须为 0，否则是内核零残留不变量被破坏。 */
export interface UninstallReport {
  id: string;
  residue: number;
  storage?: string;
  path?: string | null;
  problem?: string | null;
}

/**
 * 卸载一个侧载 .fxp 插件。
 *
 * 只认宿主 `app.plugins/installed` 有记录的包：随宿主发行的内置插件会被宿主以
 * `E_BUILTIN` 拒绝（它们没有 .fxp、没有卸载语义，只能停用）。宿主清完注册表 +
 * 五处落库后重扫，界面不再出现该插件，重启也不会复活。错误写入 `pluginError`。
 */
export async function uninstallPlugin(pluginId: string): Promise<void> {
  try {
    await bridge.sendCommand<UninstallReport>('plugin_uninstall', { pluginId });
    pluginError.set('');
  } catch (error) {
    pluginError.set(String(error));
    // 卸载失败也要重扫：宿主可能已改了内存注册表（例如残留校验后中止），
    // 界面真值以宿主为准，不做本地乐观删除。
    await scanPlugins();
    throw error;
  }
  await scanPlugins();
}
