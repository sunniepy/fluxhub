<script lang="ts">
  /**
   * 设置页（方案 §5 P1）。设置组：外观 / 播放 / 阅读 / 隐私 / 翻译，另有插件与存储诊断卡。
   *
   * 三条约束（来自这几轮踩过的坑）：
   *   1. **只经 `setSettings` 写**：早先主题有三个入口、密度是局部 state，谁都能改，
   *      结果互相重置。这里所有控件都只是「读 `$settings` + 调一个写入口」。
   *   2. **不乐观**：控件显示的值永远来自 store，不自己留一份镜像——
   *      镜像一旦与真值分叉，就是「点了没反应」的来源。
   *   3. **不猜存储**：`storageInfo` 是宿主回包的事实（persistent/ephemeral + 路径），
   *      界面照抄；拿不到就说「未知」，不写「已自动保存」。
   */
  import { onDestroy, onMount, tick } from 'svelte';
  import type { PluginMeta } from '../bridge/types';
  import { fieldDefault } from '../pluginConfig';
  import { fmtBytes } from '../format';
  import { settings, setSettings, SETTINGS_DEFAULTS, settingsOrigin, bootInjected, type DeepPartial, type AppSettings, type SettingsOrigin } from '../stores/settingsStore';
  import { favorites, importFavorites } from '../stores/favoritesStore';
  import { playlistLibrary, importPlaylistLibrary, libraryImportNote } from '../stores/playlistLibrary';
  import { buildSettingsBackup, parseSettingsBackup, settingsBackupSizeError, IMPORT_GROUP_TEXT } from '../stores/settingsBackup';
  import { storageInfo, reconcileNow } from '../stores/settingsSync';
  import { pluginStore, pluginError, pluginConfigs, pluginConfigError, pluginStateStorage, scanPlugins, loadPluginConfigs, clearPluginConfig, setPluginEnabled, readPluginConfig, savePluginConfig, exportPluginConfigs, importPluginConfigs, PLUGIN_BACKUP_MAX_BYTES } from '../stores/pluginStore';
  import { downloadJson } from '../download';
  import { bridgeStore } from '../stores/bridgeStore';
  import { queryRemoteState, type RemoteState } from '../stores/remote';
  import { bridge } from '../bridge';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  /* 本机 FFmpeg 探测事实（`relay_status.ffmpeg`）：找不到时开关打开也会回退直连，
     这里如实告诉用户，而不是让人开着一个不会生效的开关。
     不叫 `unknown` 的大杂烩：宿主无此命令（旧版本 / Linux 壳 / 浏览器预览）与
     「探测本身失败（可重试）」是两回事，前者不应给一个点了也没用的重试。 */
  let relayFfmpeg = $state<'checking' | 'ready' | 'missing' | 'failed' | 'unsupported'>('checking');
  /* 最近一次中继失败原因（`relay_status.last_error`）：只放 title 作诊断，不新增界面行也不参与行高。 */
  let relayLastError = $state('');
  async function refreshRelayProbe(): Promise<void> {
    relayFfmpeg = 'checking';
    try {
      const r = await bridge.sendCommand<{
        ffmpeg?: string | null;
        last_error?: string | null;
        last_error_kind?: string | null;
      }>('relay_status');
      relayFfmpeg = r && typeof r === 'object' && 'ffmpeg' in r ? (r.ffmpeg ? 'ready' : 'missing') : 'unsupported';
      relayLastError = typeof r?.last_error === 'string' ? r.last_error : '';
    } catch (e) {
      const message = String((e as Error)?.message ?? e);
      relayLastError = '';
      // 三套宿主/预览的「没这条命令」文案：Tauri `unknown command: relay_status`、
      // WebKit `host command failed`（不含关键字时归检测失败）、预览 `unsupported in browser preview`。
      // 其余一律当探测失败，允许重试。
      relayFfmpeg = /(unknown command|not supported|unsupported)/i.test(message) ? 'unsupported' : 'failed';
    }
  }

  // 遥控事实（模式/键表/核心键表）：遥控器"按了看不见"，把宿主那份状态显示出来，
  // 用户才知道停用插件到底影响了什么。
  let remoteState = $state<RemoteState | null>(null);
  async function refreshRemote(): Promise<void> {
    remoteState = await queryRemoteState();
  }

  // 语音播报（P0-C）：试听与熔断状态都来自宿主 `announcement_*`，前端不猜是否可用。
  let voiceTrial = $state<'idle' | 'testing'>('idle');
  let voiceTrialMsg = $state('');
  // 试听文案：默认一句固定测试语，也可改成自己要听的长句/专有名词来核对音色与语速。
  let voiceTrialText = $state('语音播报测试');
  let voiceProbe = $state<{
    active: boolean;
    available: boolean;
    consecutiveFailures: number;
    unavailableReason: string;
    lastOutcome: string;
    quietActive: boolean;
    quietEnabled: boolean;
    state: string;
    queueLen: number;
    recentErrors: string[];
  } | null>(null);

  // 播报音色列表来自宿主 `tts_voices`（SAPI 已装音色 + 离线神经模型是否可用）；取不到时只留「系统默认」，不挡其它设置。
  type AnnounceVoice = { name: string; culture?: string };
  let announceVoices = $state<AnnounceVoice[]>([]);
  let announceVoicesReady = $state(false);
  // 离线神经模型是否就绪；null = 尚未探测（旧宿主/预览桥没回该字段）。
  let announceNeuralReady = $state<boolean | null>(null);

  async function loadAnnounceVoices(): Promise<void> {
    try {
      const v = await bridge.sendCommand<{ voices?: AnnounceVoice[]; neural?: boolean }>('tts_voices', {});
      announceVoices = Array.isArray(v?.voices)
        ? v.voices.filter((x) => x && typeof x.name === 'string' && x.name.trim() !== '')
        : [];
      announceNeuralReady = typeof v?.neural === 'boolean' ? v.neural : null;
    } catch {
      announceVoices = [];
      announceNeuralReady = null;
    } finally {
      announceVoicesReady = true;
    }
  }

  async function refreshVoiceProbe(): Promise<void> {
    try {
      const s = await bridge.sendCommand<Record<string, unknown>>('announcement_status');
      const c = (s?.circuit && typeof s.circuit === 'object' ? s.circuit : {}) as Record<string, unknown>;
      const cfg = (s?.config && typeof s.config === 'object' ? s.config : {}) as Record<string, unknown>;
      const qh = (cfg.quietHours && typeof cfg.quietHours === 'object' ? cfg.quietHours : {}) as Record<string, unknown>;
      voiceProbe = {
        active: c.active === true,
        available: c.available === true,
        consecutiveFailures: Number(c.consecutiveFailures ?? 0) || 0,
        unavailableReason: typeof c.unavailableReason === 'string' ? c.unavailableReason : '',
        lastOutcome: typeof c.lastOutcome === 'string' ? c.lastOutcome : 'idle',
        quietActive: qh.active === true,
        quietEnabled: qh.enabled === true,
        state: typeof s?.state === 'string' ? s.state : 'idle',
        queueLen: Number(s?.queueLen ?? 0) || 0,
        recentErrors: Array.isArray(s?.recentErrors)
          ? (s.recentErrors as unknown[]).filter((x): x is string => typeof x === 'string').slice(-3)
          : [],
      };
    } catch {
      voiceProbe = null;
    }
  }

  // 试听提交后异步起播：短轮询几次把「播报中 / 排队 / 空闲」刷出来，离开设置页即停。
  let voicePollTimer: ReturnType<typeof setTimeout> | undefined;
  function stopVoicePoll(): void {
    if (voicePollTimer) clearTimeout(voicePollTimer);
    voicePollTimer = undefined;
  }
  function startVoicePoll(rounds = 14): void {
    stopVoicePoll();
    let left = rounds;
    const step = async (): Promise<void> => {
      await refreshVoiceProbe();
      left--;
      if (left > 0) voicePollTimer = setTimeout(() => void step(), 600);
      else voicePollTimer = undefined;
    };
    voicePollTimer = setTimeout(() => void step(), 450);
  }
  async function stopVoiceTrial(): Promise<void> {
    stopVoicePoll();
    try {
      await bridge.sendCommand('tts_stop', {});
      voiceTrialMsg = '已停止播报';
    } catch (e) {
      const msg = String((e as Error)?.message ?? e);
      voiceTrialMsg = /(unknown command|not supported|unsupported)/i.test(msg)
        ? '当前宿主不支持停止播报'
        : `停止失败：${msg}`;
    }
    await refreshVoiceProbe();
  }

  // 桌宠（P2）：真值在 pet.json（桌宠进程与主程序共享，主程序关着也生效），不进 settings store。
  // 显隐 / 大小三档 / 气泡 / 语音 / 穿透 / 多屏位置与桌宠托盘、右键菜单是同一实现。
  const PET_SIZES = [
    { v: 'small', label: '小', hint: '96' },
    { v: 'medium', label: '中', hint: '128' },
    { v: 'large', label: '大', hint: '160' },
  ] as const;
  // P3 皮肤换色：四套配色（只换配色不改形象），与桌宠右键菜单 / pet.json `skin` 同源。
  const PET_SKINS = [
    { v: 'classic', label: '经典' },
    { v: 'peach', label: '蜜桃' },
    { v: 'grape', label: '葡萄' },
    { v: 'ocean', label: '海蓝' },
  ] as const;
  // P3 第二批配饰：只戴装饰、不改配色与表情，与桌宠右键菜单 / pet.json `accessory` 同源。
  const PET_ACCESSORIES = [
    { v: 'none', label: '无' },
    { v: 'bow', label: '蝴蝶结' },
    { v: 'crown', label: '小皇冠' },
    { v: 'scarf', label: '围巾' },
    { v: 'cape', label: '小披风' },
  ] as const;
  // v0.10 / R68 音色：柔声（默认，温柔耐听）/ 播音（电视播音员般纯正普通话、吐字清晰有力）/ 儿童（清亮童声），与 pet.json `voiceTone` 同源。
  const PET_VOICE_TONES = [
    { v: 'soft', label: '柔和' },
    { v: 'broadcast', label: '播音' },
    { v: 'child', label: '儿童' },
  ] as const;
  let petKnown = $state(false);
  let petVisible = $state(true);
  let petInstalled = $state(true);
  let petSize = $state('large');
  let petSkin = $state('classic');
  let petAccessory = $state('none');
  let petBubble = $state(true);
  let petWalk = $state(false);
  let petVoice = $state(true);
  let petVoiceTone = $state('soft');
  let petPassThrough = $state(false);
  let petMonitor = $state('');
  let petNote = $state('');
  let petBusy = $state(false);
  // 桌宠卡片抬头状态：一眼看清显隐 / 音色 / 大小 / 语音，不用往下翻整张表。
  const petSummary = $derived.by(() => {
    if (!petInstalled) return '未安装 · 桌宠组件缺失';
    const sizeLabel = PET_SIZES.find((s) => s.v === petSize)?.label ?? '大';
    const toneLabel = PET_VOICE_TONES.find((t) => t.v === petVoiceTone)?.label ?? '柔和';
    return `${petVisible ? '显示中' : '已隐藏'} · ${toneLabel} · ${sizeLabel}号 · ${petVoice ? '语音开' : '静音'}`;
  });

  type PetView = {
    installed?: boolean;
    visible?: boolean;
    size?: string;
    skin?: string;
    accessory?: string;
    bubble?: boolean;
    voice?: boolean;
    voiceTone?: string;
    passThrough?: boolean;
    walk?: boolean;
    monitor?: string;
    previewed?: boolean;
  };

  function applyPetView(r: PetView): void {
    petInstalled = r?.installed !== false;
    petVisible = r?.visible !== false;
    petSize = r?.size === 'small' ? 'small' : r?.size === 'medium' || r?.size === 'mid' ? 'medium' : 'large';
    petSkin = r?.skin === 'peach' || r?.skin === 'grape' || r?.skin === 'ocean' ? r.skin : 'classic';
    petAccessory = typeof r?.accessory === 'string' && ['bow', 'crown', 'scarf', 'cape'].includes(r.accessory) ? r.accessory : 'none';
    petBubble = r?.bubble !== false;
    petWalk = r?.walk === true;
    petVoice = r?.voice !== false;
    const tone = r?.voiceTone;
    petVoiceTone = tone === 'child' || tone === 'broadcast' ? tone : 'soft';
    petPassThrough = r?.passThrough === true;
    petMonitor = typeof r?.monitor === 'string' ? r.monitor : '';
  }

  async function refreshPet(): Promise<void> {
    try {
      // P2：优先取完整桌宠设置（大小/气泡/语音/穿透/位置）；旧宿主没有该命令时退回显隐只读。
      const r = await bridge.sendCommand<PetView>('pet_settings_get');
      applyPetView(r);
      petKnown = true;
    } catch {
      try {
        const r = await bridge.sendCommand<PetView>('pet_visibility_get');
        applyPetView(r);
        petKnown = true;
      } catch {
        // 旧宿主 / 浏览器预览没有这两条命令：整张卡不显示。
        petKnown = false;
      }
    }
  }

  /** P2 桌宠其余项统一写入口（大小/气泡/语音/穿透）：只传改动键，返回最新全量视图。 */
  async function setPetField(patch: PetView, note: string): Promise<void> {
    if (petBusy) return;
    petBusy = true;
    try {
      const r = await bridge.sendCommand<PetView>('pet_settings_set', patch);
      applyPetView(r);
      petNote = note;
    } catch (e) {
      petNote = `保存失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      petBusy = false;
    }
  }

  /** 桌宠音色试听：把当前音色随写入一起提交，宿主转成 pet.preview 让桌宠念一句样例。 */
  async function previewPetTone(): Promise<void> {
    if (petBusy) return;
    petBusy = true;
    try {
      const toneLabel = PET_VOICE_TONES.find((t) => t.v === petVoiceTone)?.label ?? '柔和';
      const r = await bridge.sendCommand<PetView>('pet_settings_set', {
        voiceTone: petVoiceTone,
        preview: true,
      });
      applyPetView(r);
      petNote = r?.previewed
        ? `已让桌宠用「${toneLabel}」音色念了一句样例。`
        : '桌宠当前未运行或已隐藏：显示桌宠后再试听。';
    } catch (e) {
      petNote = `试听失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      petBusy = false;
    }
  }

  /** P2 位置：归位到主显示器右下角并清掉多屏记忆（离线时只提示，下次启动生效）。 */
  async function resetPetPosition(): Promise<void> {
    if (petBusy) return;
    petBusy = true;
    try {
      const r = await bridge.sendCommand<{ ok?: boolean }>('pet_position_reset');
      petMonitor = '';
      petNote = r?.ok
        ? '已归位到主屏右下角（多屏记忆已清除）。'
        : '桌宠当前未运行：下次启动回到主屏右下角默认位。';
    } catch (e) {
      petNote = `归位失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      petBusy = false;
    }
  }

  async function togglePet(): Promise<void> {
    if (petBusy) return;
    const next = !petVisible;
    petBusy = true;
    try {
      const r = await bridge.sendCommand<{ visible?: boolean; installed?: boolean }>('pet_visibility_set', {
        visible: next,
      });
      petVisible = r?.visible !== false;
      petInstalled = r?.installed !== false;
      petNote = petVisible
        ? '已显示桌宠（托盘菜单同步勾选）。'
        : '已隐藏桌宠：托盘图标仍在，右键「显示桌宠」或按 Ctrl+Alt+H 可随时唤回。';
    } catch (e) {
      petNote = `切换失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      petBusy = false;
    }
  }

  /** 场景开关：整份 scenes 展开写回，保证类型与未知键都不丢（只改目标档）。 */
  function setVoiceScene(k: 'task' | 'playback' | 'live' | 'system', on: boolean): void {
    setSettings({
      voice: { announcements: { scenes: { ...$settings.voice.announcements.scenes, [k]: on } } },
    });
  }

  /** 免打扰开关/时段：settings_set 落库后宿主随即应用策略（400ms 合并窗口），稍后刷新状态标签。 */
  function setQuietHours(patch: Partial<{ enabled: boolean; start: string; end: string }>): void {
    setSettings({
      voice: { announcements: { quietHours: { ...$settings.voice.announcements.quietHours, ...patch } } },
    });
    setTimeout(() => void refreshVoiceProbe(), 700);
  }

  /** 试听：force=true 先重置熔断再探测（试听同时承担「重新探测 TTS 可用性」）。 */
  async function trialVoice(): Promise<void> {
    if (voiceTrial === 'testing') return;
    voiceTrial = 'testing';
    voiceTrialMsg = '';
    try {
      // 先立即下发当前语音策略再试听：settings_set 有 400ms 防抖，刚改完音色/语速就点试听时避免念成旧配置。
      await bridge
        .sendCommand('announcement_config_update', { settings: $settings })
        .catch(() => {});
      const r = await bridge.sendCommand<{ accepted?: boolean; decision?: string; reason?: string }>(
        'announcement_test',
        { force: true, text: voiceTrialText.trim() || '语音播报测试' },
      );
      voiceTrialMsg = r?.accepted ? '已提交试听' : `未播报：${r?.reason || r?.decision || '未知原因'}`;
      if (r?.accepted) startVoicePoll();
    } catch (e) {
      const msg = String((e as Error)?.message ?? e);
      voiceTrialMsg = /(unknown command|not supported|unsupported)/i.test(msg)
        ? '当前宿主不支持试听'
        : `试听失败：${msg}`;
    } finally {
      voiceTrial = 'idle';
    }
    await refreshVoiceProbe();
  }

  // 插件清单与「配过的插件」都在挂载时拉一次：前者来自 manifest 扫描，
  // 后者来自库（`plugin_config_list`）。两者都是宿主事实，不在前端猜。
  onMount(() => {
    if ($bridgeStore.ready) void scanPlugins();
    void loadPluginConfigs();
    void refreshRemote();
    void refreshRelayProbe();
    void refreshVoiceProbe();
    void loadAnnounceVoices();
    void refreshPet();
    void refreshAiStatus();
    void refreshAiUsage();
    void refreshTranslationBackend();
    // 设置页左栏分组导航：跟随主区滚动容器（App 的 <main>）高亮当前分组。
    // bind:this 与 onMount 的时序在个别壳里可能晚一拍，等一帧再解析滚动宿主并挂监听。
    requestAnimationFrame(() => {
      if (!root?.isConnected) return;
      scrollHost = resolveScrollHost();
      scrollHost?.addEventListener('scroll', onSettingsScroll, { passive: true });
      scrollHost?.addEventListener('wheel', cancelJumpScroll, { passive: true });
      scrollHost?.addEventListener('touchstart', cancelJumpScroll, { passive: true });
      window.addEventListener('resize', onSettingsScroll, { passive: true });
      // 回到设置页时恢复上次停留的分组（会话内记忆），避免每次都从顶部重新找。
      const saved = readRememberedGroup();
      if (saved && scrollHost && saved !== 'appearance' && !filtering) {
        const card = groupCard(saved);
        if (card && !card.hasAttribute('data-hide')) {
          const top =
            card.getBoundingClientRect().top - scrollHost.getBoundingClientRect().top + scrollHost.scrollTop - 8;
          scrollHost.scrollTop = Math.max(0, top);
        }
      }
      updateActiveGroup();
    });
  });
  onDestroy(() => {
    stopVoicePoll();
    scrollHost?.removeEventListener('scroll', onSettingsScroll);
    scrollHost?.removeEventListener('wheel', cancelJumpScroll);
    scrollHost?.removeEventListener('touchstart', cancelJumpScroll);
    window.removeEventListener('resize', onSettingsScroll);
    if (scrollRaf) {
      cancelAnimationFrame(scrollRaf);
      scrollRaf = 0;
    }
    if (jumpRaf) {
      cancelAnimationFrame(jumpRaf);
      jumpRaf = 0;
    }
  });

  /**
   * 停用播放驱动前先预警。"启停贯穿播放链路"后停用 core.mpv 的代价是**完全不能播**，
   * 所以这一步不能静默——但要诚实：不拦用户，确认后照停（尊重显式意图），
   * 只是把后果和回退路径说清楚。playDriver 是宿主按 manifest 给的，不硬编码 id。
   * 二次确认不用 window.confirm：Tauri/WebView2 与 QtWebKit 都可能把原生模态吞掉或卡住
   * 消息循环（点了没反应），改为按钮原地两段式（4 秒超时收回，同「恢复全部」口径）。
   */
  let pluginConfirm = $state('');
  let pluginConfirmTimer: ReturnType<typeof setTimeout> | null = null;
  let pluginBusy = $state('');
  async function togglePlugin(p: PluginMeta): Promise<void> {
    if (pluginBusy) return;
    if (p.enabled && p.playDriver && pluginConfirm !== p.id) {
      pluginConfirm = p.id;
      if (pluginConfirmTimer) clearTimeout(pluginConfirmTimer);
      pluginConfirmTimer = setTimeout(() => {
        pluginConfirm = '';
        pluginConfirmTimer = null;
      }, 4000);
      return;
    }
    if (pluginConfirmTimer) clearTimeout(pluginConfirmTimer);
    pluginConfirmTimer = null;
    pluginConfirm = '';
    pluginBusy = p.id;
    try {
      await setPluginEnabled(p.id, !p.enabled);
      await refreshRemote();
    } finally {
      pluginBusy = '';
    }
  }

  /** 插件卡「清空」：与启停共用 pluginBusy 防连点（重复删同一条会白跑一次列表重扫）。 */
  async function clearPluginConfigOne(p: PluginMeta): Promise<void> {
    if (pluginBusy) return;
    pluginBusy = p.id;
    try {
      await clearPluginConfig(p.id);
    } finally {
      pluginBusy = '';
    }
  }


  // ── P3 配置表单 ───────────────────────────────────────────
  // 草稿只在展开期间存在：关掉就丢。库里的那份由 `readPluginConfig` 读，
  // 保存走 `savePluginConfig` 整份覆盖，不在前端做「合并」——那会留下旧字段。
  let expanded = $state<string | null>(null);
  let draft = $state<Record<string, unknown>>({});
  let fileInput: HTMLInputElement | null = $state(null);
  let backupNote = $state('');

  /** File.text() 在老 WebKitGTK 上不稳定，FileReader 是这套壳里验证过的路径。 */
  async function readTextFile(file: File): Promise<string> {
    return new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result ?? ''));
      reader.onerror = () => reject(reader.error ?? new Error('读取失败'));
      reader.readAsText(file);
    });
  }

  async function toggleConfig(p: PluginMeta): Promise<void> {
    if (expanded === p.id) { expanded = null; return; }
    expanded = p.id;
    const stored = await readPluginConfig(p.id);
    const next: Record<string, unknown> = {};
    for (const [key, spec] of Object.entries(p.configSchema?.properties ?? {})) {
      next[key] = Object.prototype.hasOwnProperty.call(stored, key)
        ? stored[key]
        : fieldDefault(spec);
    }
    draft = next;
  }

  function setDraft(key: string, value: unknown): void {
    draft = { ...draft, [key]: value };
  }

  let draftBusy = $state(false);
  async function saveDraft(p: PluginMeta): Promise<void> {
    if (draftBusy) return;
    const missing = (p.configSchema?.required ?? []).filter(
      (key) => draft[key] === undefined || draft[key] === '' || draft[key] === null,
    );
    if (missing.length) {
      pluginConfigError.set(`必填项未填写：${missing.join(', ')}`);
      return;
    }
    draftBusy = true;
    try {
      await savePluginConfig(p.id, draft);
    } finally {
      draftBusy = false;
    }
    if (!$pluginConfigError) expanded = null;
  }

  async function downloadBackup(): Promise<void> {
    try {
      const payload = await exportPluginConfigs();
      downloadJson('fluxhub-config.json', payload);
      backupNote = `已导出 ${(payload.configs as unknown[] | undefined)?.length ?? 0} 项配置。`;
    } catch {
      backupNote = '导出失败，见上方错误。';
    }
  }

  async function pickBackup(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      if (file.size > PLUGIN_BACKUP_MAX_BYTES) throw new Error('文件过大（插件配置备份应小于 2MB）');
      const text = await readTextFile(file);
      const payload = JSON.parse(text) as unknown;
      if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
        throw new Error('不是 FluxHub 插件配置备份（应为 JSON 对象）');
      }
      const result = await importPluginConfigs(payload as Record<string, unknown>);
      const skipped = result.skipped.length
        ? `，跳过 ${result.skipped.length} 项（${result.skipped.map((s) => s.pluginId).join('、')}）`
        : '';
      backupNote = `已从 ${file.name} 恢复 ${result.applied} 项${skipped}。`;
    } catch (error) {
      backupNote = `导入失败：${String(error)}`;
    } finally {
      input.value = '';
    }
  }

  type Group = 'appearance' | 'playback' | 'voice' | 'reader' | 'privacy' | 'translation';

  const THEMES = [
    { v: 'A', label: 'A 纯黑' },
    { v: 'B', label: 'B 柔光' },
    { v: 'C', label: 'C 浅色' },
  ] as const;
  const DENSITIES = [
    { v: 'single', label: '单档', hint: '32 / 112 / 16' },
    { v: 'compact', label: '紧凑', hint: '26 / 90 / 12' },
  ] as const;
  const MOTIONS = [
    { v: 'system', label: '跟随系统' },
    { v: 'reduce', label: '强制减动效' },
  ] as const;
  /* 字号整体放大（§626）：只放大文字，不放大触控目标。
     三档而不是滑杆——滑杆能拖出 1.13×，排版无预期、控件也没有选中态；
     规格只提了 120% / 150%，加上默认 100% 正好三选一。 */
  const TEXT_SCALES = [
    { v: 1, label: '标准', hint: '100%' },
    { v: 1.2, label: '放大', hint: '120%' },
    { v: 1.5, label: '超大', hint: '150%' },
  ] as const;
  const MODES = [
    { v: 'embedded', label: '内置窗口' },
    { v: 'external', label: '外置窗口' },
  ] as const;
  const HWDEC = [
    { v: 'auto', label: '自动' },
    { v: 'software', label: '仅软件' },
  ] as const;
  const READER_THEMES = [
    { v: 'warm', label: '暖色' },
    { v: 'night', label: '夜间' },
  ] as const;
  const LOG_LEVELS = [
    { v: 'error', label: 'error' },
    { v: 'warn', label: 'warn' },
    { v: 'info', label: 'info' },
    { v: 'debug', label: 'debug' },
  ] as const;
  /** §9.4：auto / local / online，与宿主 `Choice::parse` 三档一致。 */
  const BACKENDS = [
    { v: 'auto', label: '自动' },
    { v: 'local', label: '仅本地' },
    { v: 'online', label: '仅在线' },
  ] as const;
  /** 直播双轨源语种：auto = 按 ASR 段检测语种自动判定；其余为固定语种。 */
  const LIVE_FROM_OPTIONS = [
    { v: 'auto', label: '自动检测' },
    { v: 'en', label: '英语' },
    { v: 'ja', label: '日语' },
    { v: 'ko', label: '韩语' },
    { v: 'zh', label: '中文' },
    { v: 'fr', label: '法语' },
    { v: 'de', label: '德语' },
    { v: 'es', label: '西班牙语' },
  ] as const;
  const LIVE_TO_OPTIONS = [
    { v: 'zh', label: '简体中文' },
    { v: 'en', label: '英语' },
    { v: 'ja', label: '日语' },
    { v: 'ko', label: '韩语' },
  ] as const;

  const VOICE_PRESETS = [
    { v: 'severe', label: '仅严重' },
    { v: 'important', label: '重要' },
    { v: 'all', label: '全部' },
  ] as const;
  // 播报语速档位（0.5–2.0）：与阅读器同刻度，映射到 SAPI Rate（对数），写进 voice.announcements.rate。
  const VOICE_RATES = [
    { v: 0.5, label: '0.5×' },
    { v: 0.75, label: '0.75×' },
    { v: 1, label: '1.0×' },
    { v: 1.25, label: '1.25×' },
    { v: 1.5, label: '1.5×' },
    { v: 2, label: '2.0×' },
  ] as const;
  const NEURAL_VOICES = [
    { v: 'neural:soft', label: '离线神经 · 柔声', short: '神经·柔声' },
    { v: 'neural:child', label: '离线神经 · 童声', short: '神经·童声' },
  ] as const;
  // 语音播报卡片抬头摘要：一眼看清总开关 / 预设 / 当前音色 / 语速 / 静音提示。
  const voiceSummary = $derived.by(() => {
    const a = $settings.voice.announcements;
    const preset = VOICE_PRESETS.find((p) => p.v === a.preset)?.label ?? '重要';
    const neural = NEURAL_VOICES.find((v) => v.v === a.voice);
    const voice = neural
      ? announceNeuralReady === false
        ? `${neural.short}·回退`
        : neural.short
      : a.voice === 'default'
        ? '系统默认'
        : a.voice.length > 16
          ? `${a.voice.slice(0, 15)}…`
          : a.voice;
    const parts = [a.enabled ? preset : '自动播报关闭', voice, `${a.rate}×`];
    if (a.volume === 0) parts.push('音量 0');
    return parts.join(' · ');
  });
  /** 场景开关（与宿主 `normalize_scene` 四档一致）；test 为试听旁路，不在此列。 */
  const VOICE_SCENES = [
    { v: 'task', label: '任务', desc: '下载 / 任务完成' },
    { v: 'playback', label: '播放', desc: '切台 / 播放失败' },
    { v: 'live', label: '直播', desc: '直播源与翻译' },
    { v: 'system', label: '系统', desc: '组件 / 磁盘等' },
  ] as const;
  const GROUP_DEFAULTS: Record<Group, DeepPartial<AppSettings>> = {
    appearance: { appearance: SETTINGS_DEFAULTS.appearance },
    playback: { playback: SETTINGS_DEFAULTS.playback },
    voice: { voice: SETTINGS_DEFAULTS.voice },
    reader: { reader: SETTINGS_DEFAULTS.reader },
    privacy: { privacy: SETTINGS_DEFAULTS.privacy },
    translation: { translation: SETTINGS_DEFAULTS.translation, ai: SETTINGS_DEFAULTS.ai },
  };

  /**
   * radiogroup 的键盘行为：←→ 循环、Home/End 到两端，**选中即生效**。
   *
   * 只拦横向：↑↓ 留给页面层的空间导航（R36）——分段控件里按 ↑↓ 也能"离开这一行"，
   * 到相邻控件/相邻卡片去；四方向全拦的话，遥控进入某张卡片就再也退不出来（遥控没有 Tab）。
   * 必须 preventDefault + stopPropagation：宿主把方向键当 seek，不挡会出现「在设置页按方向键，播放器跳了 10 秒」。
   */
  function rove<T extends string | number>(
    e: KeyboardEvent,
    order: readonly T[],
    current: T,
    apply: (v: T) => void,
  ): void {
    const i = order.indexOf(current);
    let next = -1;
    if (e.key === 'ArrowRight') next = (i + 1) % order.length;
    else if (e.key === 'ArrowLeft') next = (i - 1 + order.length) % order.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = order.length - 1;
    if (next < 0) return;
    e.preventDefault();
    e.stopPropagation();
    apply(order[next]);
  }

  function resetGroup(g: Group): void {
    setSettings(GROUP_DEFAULTS[g]);
  }

  /* 「恢复全部」二次确认：先变成「再点一次确认」，4 秒不点自动收回。
     不用 window.confirm——QtWebKit 的模态会卡住整条消息循环。 */
  let confirming = $state(false);
  let confirmTimer: ReturnType<typeof setTimeout> | null = null;

  function resetAll(): void {
    if (!confirming) {
      confirming = true;
      settingsNote = '再点一次「恢复全部默认」（或 4 秒内再按一次 R）确认';
      settingsNoteErr = false;
      confirmTimer = setTimeout(() => {
        confirming = false;
        confirmTimer = null;
      }, 4000);
      return;
    }
    if (confirmTimer) clearTimeout(confirmTimer);
    confirmTimer = null;
    confirming = false;
    setSettings({
      appearance: SETTINGS_DEFAULTS.appearance,
      playback: SETTINGS_DEFAULTS.playback,
      voice: SETTINGS_DEFAULTS.voice,
      reader: SETTINGS_DEFAULTS.reader,
      privacy: SETTINGS_DEFAULTS.privacy,
      translation: SETTINGS_DEFAULTS.translation,
      ai: SETTINGS_DEFAULTS.ai,
    });
    settingsNote = '已恢复全部默认（各组设置回出厂值；插件配置与播放记录未动）';
    settingsNoteErr = false;
  }

  // ── 翻译与 AI（§9.4 后端选择 / 候选 B ai_status 视图）──────────────
  type AiSnapshot = {
    /** 在线 AI 闸门（`ai_guard::ai_status` 顶层字段）：旧宿主可能缺失，按关闭处理。 */
    cloudAiEnabled?: boolean;
    gen?: number;
    translation?: {
      cache?: number;
      persisted?: boolean;
      cacheByTask?: Record<string, number>;
      inflightByTask?: { mt?: number; ai_aux?: number };
      inflightMaxByTask?: { mt?: number; ai_aux?: number };
    };
    live?: { segmentLen?: number; segmentCap?: number; segmentDropped?: number };
    voice?: { phase?: string; spoken?: number };
    derived?: {
      hits?: number;
      inferences?: number;
      sourceWrites?: number;
      lastLatencyMs?: number;
      avgLatencyMs?: number;
      expired?: number;
    };
    epg?: { items?: Array<{ value?: { highlight?: string } }> };
    summary?: { buffered?: number; last?: { text?: string; gen?: number; ms?: number } | null; lastMs?: number };
    voiceIntent?: {
      ruleHits?: number;
      accepted?: number;
      degraded?: number;
      pending?: number;
      last?: { text?: string; actionId?: string; confidence?: number; cached?: boolean } | null;
      lastDegraded?: { reason?: string } | null;
    };
    /** 候选 D：多 ASR 候选并发仲裁（双引擎 → 内核 arbitrate 唯一胜者 / 换台全丢弃）。 */
    asrArbitrate?: {
      total?: number;
      dual?: number;
      single?: number;
      fastAccepted?: number;
      sensevoiceWins?: number;
      nanoWins?: number;
      failed?: number;
      staleDiscarded?: number;
      last?: { engine?: string; confidence?: number; text?: string; fastAccepted?: boolean } | null;
    };
  };
  let aiSnap = $state<AiSnapshot | null>(null);
  let aiErr = $state('');
  /** P0-3 当日账只读视图：前端不自增计数，只经 ai_usage_get 读宿主事实。 */
  type AiUsage = {
    date?: string;
    requests?: number;
    blocked?: number;
    cap?: number;
    byTask?: Record<string, number>;
    byHost?: Record<string, number>;
  };
  let aiUsage = $state<AiUsage | null>(null);
  let aiUsageErr = $state('');
  let aiUsageUnsupported = $state(false);
  let aiUsageBusy = $state(false);
  /** 在途期间又被要求刷新（清缓存/复位熔断后联动）：收尾后再补跑一次，不丢最新结果。 */
  let aiUsageQueued = false;
  /** 旧宿主/浏览器预览无 ai_status.cloudAiEnabled 或 ai_usage_get 时禁用开关，按关闭处理。 */
  let cloudAiSupported = $derived(typeof aiSnap?.cloudAiEnabled === 'boolean' && !aiUsageUnsupported);
  async function refreshAiUsage(): Promise<void> {
    if (aiUsageBusy) {
      aiUsageQueued = true;
      return;
    }
    aiUsageBusy = true;
    try {
      const r = await bridge.sendCommand<AiUsage>('ai_usage_get');
      aiUsage = r && typeof r === 'object' ? r : null;
      aiUsageErr = '';
      aiUsageUnsupported = false;
    } catch (e) {
      const message = String((e as Error)?.message ?? e);
      aiUsageUnsupported = /(unknown command|not supported|unsupported)/i.test(message);
      aiUsage = null;
      aiUsageErr = aiUsageUnsupported ? '' : message;
    } finally {
      aiUsageBusy = false;
      if (aiUsageQueued) {
        aiUsageQueued = false;
        void refreshAiUsage();
      }
    }
  }
  let probeText = $state('');
  let probeResult = $state('');
  let probeErr = $state('');
  let probeBusy = $state(false);

  /** 只读视图：分桶在途 / 缓存分区 / gen / SegmentBus 水位 / 声音路相位。 */
  async function refreshAiStatus(): Promise<void> {
    try {
      aiSnap = await bridge.sendCommand<AiSnapshot>('ai_status');
      aiErr = '';
    } catch (e) {
      aiErr = String((e as Error)?.message ?? e);
    }
    // ai_status 刷新后联动用量视图；refreshAiUsage 自带 busy 闸且不回调 refreshAiStatus，
    // 因此即使 cloudAiSupported 依赖 aiUsageUnsupported 也不会形成无限刷新。
    void refreshAiUsage();
  }

  /** §9.4 的 `translation_route` 前端入口：把设置里的后端选择真正传给宿主。 */
  async function runTranslationProbe(): Promise<void> {
    const text = probeText.trim();
    if (!text || probeBusy) return;
    probeBusy = true;
    probeErr = '';
    probeResult = '';
    try {
      const from = $settings.translation.liveFrom === 'auto' ? 'en' : $settings.translation.liveFrom;
      const r = await bridge.sendCommand<{
        texts?: string[]; backend?: string; degraded?: boolean; cached?: number; time?: number;
      }>('translation_route', {
        text,
        from,
        to: $settings.translation.liveTo,
        backend: $settings.translation.backend,
        scene: 'live',
      });
      const first = Array.isArray(r?.texts) ? (r.texts[0] ?? '') : '';
      probeResult = `${first || '（无译文）'} · ${r?.backend ?? '—'} · ${r?.time ?? 0}ms`
        + `${r?.degraded ? ' · 降级保留原文' : ''}${r?.cached ? ' · 缓存命中' : ''}`;
    } catch (e) {
      probeErr = String((e as Error)?.message ?? e);
    } finally {
      probeBusy = false;
    }
  }

  /** AI 状态卡的三个按钮（刷新 / 清缓存 / 复位熔断）：同一时间只跑一个，失败写 aiErr。 */
  let aiActBusy = $state(false);
  async function runAiAction(kind: 'refresh' | 'clear' | 'reset'): Promise<void> {
    if (aiActBusy) return;
    aiActBusy = true;
    try {
      if (kind === 'clear') await bridge.sendCommand('translation_cache_clear');
      else if (kind === 'reset') await bridge.sendCommand('translation_breaker_reset');
      await refreshAiStatus();
    } catch (e) {
      aiErr = String((e as Error)?.message ?? e);
    } finally {
      aiActBusy = false;
    }
  }

  // ── 在线翻译模型配置（com.acme.translate；Key 只存本机、不回显）──────────
  type TranslationBackendCfg = {
    provider?: string;
    endpoint?: string;
    model?: string;
    allowPrivate?: boolean;
    apiKeySet?: boolean;
    apiKeyMasked?: string;
    configured?: boolean;
    preset?: { provider?: string; endpoint?: string; model?: string; allowPrivate?: boolean };
    saved?: boolean;
    onlineReady?: boolean;
    storage?: string;
    problem?: string | null;
  };
  let onlineCfg = $state<TranslationBackendCfg | null>(null);
  let onlineDraft = $state({ endpoint: '', model: '', apiKey: '', allowPrivate: false });
  let onlineBusy = $state(false);
  let onlineMsg = $state('');
  let onlineErr = $state('');
  let onlineProbeBusy = $state(false);

  function takeOnlineCfg(r: TranslationBackendCfg): void {
    onlineCfg = r;
    onlineDraft.endpoint = r.endpoint ?? '';
    onlineDraft.model = r.model ?? '';
    onlineDraft.apiKey = '';
    onlineDraft.allowPrivate = Boolean(r.allowPrivate);
  }

  async function refreshTranslationBackend(): Promise<void> {
    try {
      const r = await bridge.sendCommand<TranslationBackendCfg>('translation_backend_get');
      takeOnlineCfg(r);
      onlineErr = '';
    } catch (e) {
      onlineErr = String((e as Error)?.message ?? e);
    }
  }

  /** 一键填入硅基流动免费翻译模型（§8.1 首选）：endpoint/model 预设，Key 仍需用户填写。 */
  function fillOnlinePreset(): void {
    const p = onlineCfg?.preset;
    onlineDraft.endpoint = p?.endpoint ?? 'https://api.siliconflow.cn/v1/chat/completions';
    onlineDraft.model = p?.model ?? 'tencent/Hunyuan-MT-7B';
    onlineDraft.allowPrivate = false;
    onlineMsg = '已填入硅基流动预设：请填 API 密钥后点「保存在线配置」';
    onlineErr = '';
  }

  /** 保存：空白 Key 保留已存密钥；`clearKey` 是清空密钥的唯一入口。回包不回显密钥原文。 */
  async function saveOnlineCfg(clearKey = false): Promise<void> {
    if (onlineBusy) return;
    onlineBusy = true;
    onlineMsg = '';
    onlineErr = '';
    try {
      const args: Record<string, unknown> = {
        provider: onlineCfg?.provider === 'none' ? 'openai' : (onlineCfg?.provider ?? 'openai'),
        endpoint: onlineDraft.endpoint.trim(),
        model: onlineDraft.model.trim(),
        allow_private: onlineDraft.allowPrivate,
      };
      if (clearKey) args.clearKey = true;
      else if (onlineDraft.apiKey.trim()) args.api_key = onlineDraft.apiKey.trim();
      const r = await bridge.sendCommand<TranslationBackendCfg>('translation_backend_set', args);
      takeOnlineCfg(r);
      onlineMsg = clearKey
        ? '已清除在线密钥（仅在线通道不可用；自动模式会回落本地）'
        : `已保存在线配置 · 密钥${r.apiKeySet ? '已配置' : '未配置'}${r.onlineReady ? ' · 在线通道就绪' : ''}`;
      await refreshAiStatus();
    } catch (e) {
      onlineErr = String((e as Error)?.message ?? e);
    } finally {
      onlineBusy = false;
    }
  }

  /** 强制走在线通道试译（用上方「试译」输入框里的句子），验证 Key/端点/模型真实可用。 */
  async function probeOnline(): Promise<void> {
    const text = probeText.trim();
    if (!text || onlineProbeBusy) return;
    onlineProbeBusy = true;
    onlineMsg = '';
    onlineErr = '';
    try {
      const r = await bridge.sendCommand<{
        texts?: string[];
        backend?: string;
        degraded?: boolean;
        cached?: number;
        time?: number;
        attempts?: string[];
      }>('translation_route', {
        text,
        from: $settings.translation.liveFrom === 'auto' ? 'en' : $settings.translation.liveFrom,
        to: $settings.translation.liveTo,
        backend: 'online',
        scene: 'live',
      });
      const first = r?.texts?.[0] ?? '';
      if (r?.degraded) {
        onlineErr = `在线试译未成功（${(r?.attempts ?? []).join('、') || '降级保留原文'}）；请检查 Key、端点与联网`;
      } else {
        onlineMsg = `在线试译：${first || '（无译文）'} · ${r?.backend ?? '—'} · ${r?.time ?? 0}ms${r?.cached ? ' · 缓存命中' : ''}`;
      }
    } catch (e) {
      onlineErr = String((e as Error)?.message ?? e);
    } finally {
      onlineProbeBusy = false;
    }
  }

  /** 输入框内按键不冒泡到全局播放快捷键（与试译框同口径）。 */
  function fieldKeys(e: KeyboardEvent): void {
    if (e.key === 'Enter' || e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
  }

  const onlineSummary = $derived(
    onlineCfg
      ? `密钥：${onlineCfg.apiKeySet ? `已保存（${onlineCfg.apiKeyMasked || '••••'}）` : '未配置'} · 服务 ${onlineCfg.provider ?? 'openai'} · 端点 ${onlineCfg.endpoint || '未设置'} · 模型 ${onlineCfg.model || '—'}${onlineCfg.allowPrivate ? ' · 允许本机/内网端点' : ''}`
      : '读取中…',
  );

  const storageText = $derived(
    $storageInfo.storage === 'persistent'
      ? '已落盘'
      : $storageInfo.storage === 'ephemeral'
        ? '本次不落盘'
        : '未知',
  );

  // `settingsOrigin()` 是模块初始化时定下的，不会随写入变化——它答的是
  // 「这次启动的第一帧用的哪份设置」，不是「现在的值从哪来」。
  const ORIGIN_TEXT: Record<SettingsOrigin, string> = {
    local: '本地缓存',
    legacy: '旧散键迁移',
    boot: '壳注入',
    defaults: '出厂默认',
  };
  const originText = ORIGIN_TEXT[settingsOrigin()];
  const booted = bootInjected();

  // ── 搜索（Ctrl+K）/ 导出导入 / 已改计数 ─────────────────────
  // 过滤不复制一份字段表：直接看已渲染的 .card > .field 的文本，
  // 新增字段时搜索自动覆盖，不会出现「表单加了、搜索漏了」的漂移。
  let root = $state<HTMLElement | null>(null);
  let searchInput = $state<HTMLInputElement | null>(null);
  let query = $state('');
  let onlyChanged = $state(false);

  // ── 左栏分组导航：快速跳转 + 当前分组高亮；窄屏（≤1279）收起为可展开分组条 ──
  type NavGroupId = 'appearance' | 'playback' | 'voice' | 'pet' | 'reader' | 'translation' | 'plugin' | 'storage';
  const SETTINGS_GROUPS: Array<{ id: NavGroupId; label: string }> = [
    { id: 'appearance', label: '外观' },
    { id: 'playback', label: '播放' },
    { id: 'voice', label: '语音播报' },
    { id: 'pet', label: '桌宠' },
    { id: 'reader', label: '阅读' },
    { id: 'translation', label: '翻译与 AI' },
    { id: 'plugin', label: '插件' },
    { id: 'storage', label: '存储与诊断' },
  ];
  let activeGroup = $state<NavGroupId>('appearance');
  let navCompactOpen = $state(false);
  let navToggle = $state<HTMLButtonElement | null>(null);
  let groupHits = $state<Record<string, number>>({});
  const GROUP_MEMORY_KEY = 'fluxhub.settings.group';
  let scrollHost: HTMLElement | null = null;
  let scrollRaf = 0;
  let jumpRaf = 0;
  const filtering = $derived(!!query.trim() || onlyChanged);
  const activeNavLabel = $derived(SETTINGS_GROUPS.find((g) => g.id === activeGroup)?.label ?? '设置');
  function navChanged(id: NavGroupId): number {
    if (id === 'appearance' || id === 'playback' || id === 'voice' || id === 'reader' || id === 'translation') {
      return diffCount(id);
    }
    if (id === 'storage') return diffCount('privacy');
    return 0;
  }
  function readRememberedGroup(): NavGroupId | null {
    try {
      const v = sessionStorage.getItem(GROUP_MEMORY_KEY);
      return SETTINGS_GROUPS.some((g) => g.id === v) ? (v as NavGroupId) : null;
    } catch {
      return null;
    }
  }
  function rememberGroup(id: NavGroupId): void {
    try {
      sessionStorage.setItem(GROUP_MEMORY_KEY, id);
    } catch {
      // sessionStorage 不可用（隐私模式/无存储权限）时不记忆，不影响跳转。
    }
  }
  function groupCard(id: NavGroupId): HTMLElement | null {
    const head = root?.querySelector<HTMLElement>(`#grp-${id}`);
    return head?.closest<HTMLElement>('section.card') ?? null;
  }
  /** 解析真正可滚动的宿主：优先 App 的 <main>，否则向上找第一个可滚动祖先。 */
  function resolveScrollHost(): HTMLElement | null {
    if (scrollHost?.isConnected) return scrollHost;
    const main = root?.closest('main');
    if (main instanceof HTMLElement) {
      scrollHost = main;
      return main;
    }
    let el = root?.parentElement ?? null;
    while (el) {
      const overflowY = getComputedStyle(el).overflowY;
      if ((overflowY === 'auto' || overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 1) {
        scrollHost = el;
        return el;
      }
      el = el.parentElement;
    }
    return null;
  }
  function visibleGroupIds(): NavGroupId[] {
    const out: NavGroupId[] = [];
    for (const g of SETTINGS_GROUPS) {
      if (g.id === 'pet' && !petKnown) continue;
      const card = groupCard(g.id);
      if (!card || card.hasAttribute('data-hide')) continue;
      out.push(g.id);
    }
    return out;
  }
  /** 滚动高亮：卡片顶端越过滚动容器顶部 + 96px 的最后一个分组为当前分组；滚到底激活最后一项。 */
  function updateActiveGroup(): void {
    if (!root) return;
    const ids = visibleGroupIds();
    if (ids.length === 0) return;
    const host = resolveScrollHost();
    let hostTop = 0;
    let atEnd = false;
    if (host) {
      hostTop = host.getBoundingClientRect().top;
      atEnd = host.scrollTop + host.clientHeight >= host.scrollHeight - 4;
    } else {
      atEnd = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 4;
    }
    let current = ids[0];
    if (atEnd) {
      current = ids[ids.length - 1];
    } else {
      const probe = hostTop + 96;
      for (const id of ids) {
        const card = groupCard(id);
        if (card && card.getBoundingClientRect().top <= probe) current = id;
        else break;
      }
    }
    if (activeGroup !== current) {
      activeGroup = current;
      rememberGroup(current);
    }
  }
  /** 用户滚轮/触摸接管滚动时立刻停止程序化动画，避免和用户抢滚动条。 */
  function cancelJumpScroll(): void {
    if (!jumpRaf) return;
    cancelAnimationFrame(jumpRaf);
    jumpRaf = 0;
    updateActiveGroup();
  }
  function onSettingsScroll(): void {
    // 程序化滚动期间保持点击目标的高亮，动画结束后再统一按位置校准。
    if (jumpRaf || scrollRaf) return;
    scrollRaf = requestAnimationFrame(() => {
      scrollRaf = 0;
      updateActiveGroup();
    });
  }
  /** 左栏内方向键/Home/End 快速移动并跳转；窄屏 Esc 收起分组列表并回焦切换按钮。 */
  function onNavKeydown(e: KeyboardEvent, id: NavGroupId): void {
    if (e.key === 'Escape') {
      if (navCompactOpen) {
        e.preventDefault();
        e.stopPropagation();
        navCompactOpen = false;
        navToggle?.focus();
      }
      return;
    }
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Home' && e.key !== 'End') return;
    const nav = (e.currentTarget as HTMLElement | null)?.closest('.settings-nav');
    if (!nav) return;
    const items = Array.from(nav.querySelectorAll<HTMLButtonElement>('.sn-item:not(:disabled)'));
    const idx = items.findIndex((el) => el.dataset.group === id);
    if (idx < 0 || items.length === 0) return;
    let next = idx;
    if (e.key === 'ArrowDown') next = (idx + 1) % items.length;
    else if (e.key === 'ArrowUp') next = (idx - 1 + items.length) % items.length;
    else if (e.key === 'Home') next = 0;
    else next = items.length - 1;
    e.preventDefault();
    const target = items[next];
    target.focus();
    const nid = target.dataset.group as NavGroupId | undefined;
    if (nid && nid !== id) jumpToGroup(nid);
  }
  /** 手写 rAF 缓动滚动：个别 WebView/自动化环境会忽略 scrollTo({behavior:'smooth'})，直接设 scrollTop 最可靠。 */
  function animateScroll(host: HTMLElement, to: number): void {
    if (jumpRaf) {
      cancelAnimationFrame(jumpRaf);
      jumpRaf = 0;
    }
    const from = host.scrollTop;
    const delta = to - from;
    if (Math.abs(delta) < 2) {
      host.scrollTop = to;
      updateActiveGroup();
      return;
    }
    const reduce =
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ||
      document.documentElement.dataset.motion === 'reduce';
    if (reduce) {
      host.scrollTop = to;
      updateActiveGroup();
      return;
    }
    const started = performance.now();
    const duration = Math.min(260, 140 + Math.abs(delta) / 24);
    const step = (now: number): void => {
      const t = Math.min(1, (now - started) / duration);
      const eased = 1 - Math.pow(1 - t, 3);
      host.scrollTop = from + delta * eased;
      if (t < 1) {
        jumpRaf = requestAnimationFrame(step);
      } else {
        jumpRaf = 0;
        host.scrollTop = to;
        updateActiveGroup();
      }
    };
    jumpRaf = requestAnimationFrame(step);
  }
  function jumpToGroup(id: NavGroupId): void {
    const card = groupCard(id);
    if (!card || card.hasAttribute('data-hide')) return;
    activeGroup = id;
    rememberGroup(id);
    const wasCompactOpen = navCompactOpen;
    navCompactOpen = false;
    // 窄屏下点击分组会隐藏列表：把焦点交还切换按钮，避免落到 body。
    if (wasCompactOpen) requestAnimationFrame(() => navToggle?.focus());
    const host = resolveScrollHost();
    if (host) {
      const top =
        card.getBoundingClientRect().top - host.getBoundingClientRect().top + host.scrollTop - 8;
      animateScroll(host, Math.max(0, top));
    } else {
      card.scrollIntoView({ block: 'start', behavior: 'auto' });
    }
  }
  let hitCount = $state(0);
  let totalCount = $state(0);
  let settingsFile = $state<HTMLInputElement | null>(null);
  let settingsNote = $state('');
  let settingsNoteErr = $state(false);
  /** 导入设置二次确认（U10）：解析校验通过后先落这一格，点「确认导入」才写 store。
      与 resetAll 同一套原地确认口径——不用 window.confirm（QtWebKit 模态会卡消息循环）。 */
  let pendingImport = $state<{ name: string; groups: string[]; payload: DeepPartial<AppSettings>; favorites: unknown[] | null; favoritesInvalid: boolean; playlistLibrary: unknown[] | null; playlistLibraryInvalid: boolean } | null>(null);
  let importConfirmEl = $state<HTMLDivElement | undefined>(undefined);
  let importTrigger: HTMLElement | null = null;

  /** 单个字段是否偏离出厂默认（键形如 `appearance.theme`，由模板 data-key 标注）。 */
  function isChangedKey(key: string): boolean {
    const parts = key.split('.');
    if (parts.length < 2) return false;
    // 支持任意深度（如 `voice.announcements.volume`）：逐段取值后按叶子比较。
    let cur: unknown = $settings;
    let def: unknown = SETTINGS_DEFAULTS;
    for (const p of parts) {
      cur = (cur as Record<string, unknown> | undefined)?.[p];
      def = (def as Record<string, unknown> | undefined)?.[p];
    }
    return cur !== def;
  }

  function applyFilter(): void {
    if (!root) return;
    const needle = query.trim().toLowerCase();
    const changedOnly = onlyChanged;
    const filteringNow = !!needle || changedOnly;
    let hits = 0;
    let total = 0;
    const nextGroupHits: Record<string, number> = {};
    for (const card of Array.from(root.querySelectorAll<HTMLElement>('.settings-cards > .card'))) {
      const gid = (card.getAttribute('aria-labelledby') ?? '').replace(/^grp-/, '');
      const fields = Array.from(card.querySelectorAll<HTMLElement>(':scope > .field'));
      if (fields.length === 0) {
        // 插件卡没有 .field：整卡算一项；它不属于设置组，所以「只看已改」下不显示。
        const okQ = !needle || (card.textContent ?? '').toLowerCase().includes(needle);
        const ok = okQ && !changedOnly;
        card.toggleAttribute('data-hide', !ok);
        total += 1;
        if (ok) {
          hits += 1;
          nextGroupHits[gid] = (nextGroupHits[gid] ?? 0) + 1;
        }
        continue;
      }
      let cardHit = false;
      for (const f of fields) {
        const key = f.dataset.key ?? '';
        const chg = key ? isChangedKey(key) : false;
        f.toggleAttribute('data-chg', chg);
        total += 1;
        const okQ = !needle || (f.textContent ?? '').toLowerCase().includes(needle);
        const ok = okQ && (!changedOnly || chg);
        f.toggleAttribute('data-hide', !ok);
        if (ok) {
          hits += 1;
          cardHit = true;
          nextGroupHits[gid] = (nextGroupHits[gid] ?? 0) + 1;
        }
      }
      card.toggleAttribute('data-hide', !cardHit);
    }
    groupHits = nextGroupHits;
    hitCount = hits;
    totalCount = total;
    // 搜索/只看已改把当前分组隐藏时，高亮回落到第一个可见分组。
    if (filteringNow) {
      const visible = SETTINGS_GROUPS.filter(
        (g) => (g.id !== 'pet' || petKnown) && (nextGroupHits[g.id] ?? 0) > 0,
      ).map((g) => g.id);
      if (visible.length > 0 && !visible.includes(activeGroup)) {
        activeGroup = visible[0];
        rememberGroup(visible[0]);
      }
    }
    // 卡片显隐变了，滚动位置对应的当前分组也可能变；等 DOM 更新后重新校准高亮。
    requestAnimationFrame(() => {
      if (!jumpRaf) updateActiveGroup();
    });
  }

  $effect(() => {
    void query;
    void onlyChanged;
    void $settings;
    applyFilter();
  });

  function clearSearch(): void {
    query = '';
    searchInput?.focus();
  }

  function isRecord(v: unknown): v is Record<string, unknown> {
    return typeof v === 'object' && v !== null && !Array.isArray(v);
  }

  /** 数叶子差异：对象递归，数组/标量按整体比较；与「恢复本组默认」的分支口径一致。 */
  function diffLeaves(cur: unknown, def: unknown): number {
    if (isRecord(def) && isRecord(cur)) {
      return Object.keys(def).reduce((n, k) => n + diffLeaves(cur[k], def[k]), 0);
    }
    return cur === def ? 0 : 1;
  }

  /** 本组相对出厂默认改了几项（用于卡片头的「已改 N 项」与禁用空重置）。
      按 GROUP_DEFAULTS 里的分支统计：translation 组同时含 translation.backend 与 ai.cloudEnabled。 */
  function diffCount(g: Group): number {
    const groups = GROUP_DEFAULTS[g] as unknown as Record<string, unknown>;
    const settingsView = $settings as unknown as Record<string, unknown>;
    return Object.keys(groups).reduce((n, key) => n + diffLeaves(settingsView[key], groups[key]), 0);
  }

  let changedTotal = $derived(
    diffCount('appearance') + diffCount('playback') + diffCount('voice') + diffCount('reader') + diffCount('privacy') + diffCount('translation'),
  );

  function toggleOnlyChanged(): void {
    onlyChanged = !onlyChanged;
    settingsNote = onlyChanged
      ? '只看已改：已隐藏与出厂默认相同的字段（再按 F 或点按钮恢复显示全部）'
      : '已恢复显示全部设置项';
    settingsNoteErr = false;
  }

  /** 导出设置（E）：设置各组 + 收藏一并导出（插件配置仍在「插件」卡单独导出）。
   *  「最近导入」是本机路径（含用户名/目录结构），导出前剥掉，避免随文件外发。 */
  function exportSettings(): void {
    downloadJson('fluxhub-settings.json', buildSettingsBackup($settings, $favorites, __APP_VERSION__, undefined, $playlistLibrary));
    settingsNote = `已导出设置、${$favorites.length} 条收藏与 ${$playlistLibrary.length} 个播放列表来源（保存于 ${$settings.rev === 0 ? '—' : new Date($settings.rev).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })}）→ fluxhub-settings.json`;
    settingsNoteErr = false;
  }

  /** 导入设置：走 setSettings（深合并 + 逐字段校验 + 重打 rev），坏值回默认而不是整份作废；
   *  随文件附带的收藏在确认后独立校验、按 URL 去重合并，坏收藏数据不影响设置导入也不清空现有收藏。 */
  async function pickSettings(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      const sizeErr = settingsBackupSizeError(file.size);
      if (sizeErr) throw new Error(sizeErr);
      const text = await readTextFile(file);
      const parsed = parseSettingsBackup(JSON.parse(text));
      pendingImport = {
        name: file.name,
        groups: parsed.groups.length > 0 ? parsed.groups.map((k) => IMPORT_GROUP_TEXT[k]) : ['设置'],
        payload: parsed.payload,
        favorites: parsed.favorites,
        favoritesInvalid: parsed.favoritesInvalid,
        playlistLibrary: parsed.playlistLibrary,
        playlistLibraryInvalid: parsed.playlistLibraryInvalid,
      };
      settingsNote = '';
      settingsNoteErr = false;
      importTrigger = (document.activeElement as HTMLElement | null) ?? null;
      await tick();
      // 覆盖本机设置不可撤销：首焦点给「取消」，避免 Enter 连拍直接覆盖。
      importConfirmEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus();
    } catch (error) {
      settingsNote = `导入失败：${String((error as Error)?.message ?? error)}`;
      settingsNoteErr = true;
    } finally {
      input.value = '';
    }
  }

  function confirmImport(): void {
    const p = pendingImport;
    if (!p) return;
    pendingImport = null;
    setSettings(p.payload);
    const notes = [`已从 ${p.name} 导入设置：未知字段保留、坏值按校验回默认，并写回内核库`];
    if (p.favorites) {
      try {
        const res = importFavorites(p.favorites);
        const extra = [
          res.duplicate ? `跳过重复 ${res.duplicate}` : '',
          res.invalid ? `跳过无效 ${res.invalid}` : '',
          res.overflow ? `超出上限 ${res.overflow}` : '',
        ].filter(Boolean);
        notes.push(
          res.added > 0
            ? `收藏合并 +${res.added}（现有收藏未清空，共 ${res.total} 条${extra.length ? `；${extra.join(' / ')}` : ''}）`
            : `收藏未新增${extra.length ? `（${extra.join(' / ')}）` : ''}，现有收藏未改动`,
        );
      } catch (error) {
        notes.push(`收藏导入失败：${String((error as Error)?.message ?? error)}（现有收藏未改动）`);
      }
    } else if (p.favoritesInvalid) {
      notes.push('文件中的 favorites 不是数组，已跳过（现有收藏未改动）');
    }
    if (p.playlistLibrary) {
      try {
        const res = importPlaylistLibrary(p.playlistLibrary);
        notes.push(`播放列表库：${libraryImportNote(res)}（现有库未清空）`);
      } catch (error) {
        notes.push(`播放列表库导入失败：${String((error as Error)?.message ?? error)}（现有库未改动）`);
      }
    } else if (p.playlistLibraryInvalid) {
      notes.push('文件中的 playlistLibrary 不是数组，已跳过（现有播放列表库未改动）');
    }
    settingsNote = notes.join('；');
    settingsNoteErr = false;
  }

  function cancelImport(): void {
    const p = pendingImport;
    if (!p) return;
    pendingImport = null;
    settingsNote = `已取消导入 ${p.name}（当前设置未改动）`;
    settingsNoteErr = false;
  }

  /** 确认条消失（确认 / 取消）后把焦点还给「导入设置」按钮，键盘用户不会掉到 body。 */
  $effect(() => {
    if (pendingImport) return;
    const back = importTrigger;
    importTrigger = null;
    if (back?.isConnected && (document.activeElement === document.body || document.activeElement === null)) {
      back.focus();
    }
  });

  /* 视图说明：页头「说明」轻量面板（技术口径集中放这里，不占页面行高）。 */
  let showSettingsInfo = $state(false);

  function onKey(event: KeyboardEvent): void {
    if (event.key === 'Escape' && showSettingsInfo) {
      showSettingsInfo = false;
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      searchInput?.focus();
      searchInput?.select();
      return;
    }
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select, [contenteditable="true"]')) {
      if (event.key === 'Escape' && el === searchInput) {
        query = '';
        searchInput?.blur();
      }
      return;
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const k = event.key.toLowerCase();
    if (k === 'e') {
      event.preventDefault();
      exportSettings();
    } else if (k === 'r') {
      event.preventDefault();
      resetAll();
    } else if (k === 'f') {
      event.preventDefault();
      toggleOnlyChanged();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<section class="settings" bind:this={root}>
  <div class="vhead settings-head">
    <div class="v-title">
      <h3>设置</h3>
      <p class="v-sub">外观、播放、翻译与插件配置</p>
    </div>
    <button class="ghost settings-help" aria-expanded={showSettingsInfo} aria-controls="settings-info" onclick={() => (showSettingsInfo = !showSettingsInfo)} use:tip={{ text: '设置口径 · 快捷键 · 技术说明', placement: 'bottom' }}><UiIcon name="info" size={14} /> 说明</button>
    {#if showSettingsInfo}
      <div class="info-backdrop" onclick={() => (showSettingsInfo = false)} role="presentation"></div>
      <div class="settings-info" id="settings-info" role="dialog" aria-label="设置说明">
        <header class="info-head">
          <div><strong>关于设置</strong><span>真值口径、快捷键与技术说明</span></div>
          <button class="help-x" onclick={() => (showSettingsInfo = false)} aria-label="关闭说明" use:tip={{ text: '关闭说明', key: 'Esc', placement: 'bottom' }}><UiIcon name="close" size={14} /></button>
        </header>
        <p>设置只写一份、即时生效、换壳可带走；各组可单独恢复默认。技术口径默认收在这里，需要时再展开。</p>
        <dl>
          <dt>快捷键</dt><dd>Ctrl+K 搜索设置项（如 主题 / 音量 / 日志）、F 只看已改、E 导出设置、R 恢复全部默认。全局：Ctrl+1…9 / Ctrl+Shift+1…4 切换视图、Ctrl+, 打开设置、Ctrl+Shift+T 循环主题、? 打开快捷键面板。</dd>
          <dt>导入导出</dt><dd>导出各组设置与收藏到 fluxhub-settings.json；导入时同名设置整份覆盖，收藏按 URL 去重合并（不覆盖现有收藏）。</dd>
          <dt>字号</dt><dd>只放大文字，按钮与页签命中尺寸不变——44 / 48 是手指与遥控的下限。</dd>
          <dt>设置真值</dt><dd>一份真值、一处写入；壳启动时注入库里的设置，浏览器预览读本地默认。</dd>
          <dt>插件与配置</dt><dd>启停改的是宿主进程级启用集，停用名单落到 app.plugins；config.json 导出全部插件配置（含原始时间），导入整份覆盖同名插件，未装载插件默认拒绝；「清空」不可撤销。</dd>
          <dt>诊断信息</dt><dd>平台、宿主与首帧来源在「存储与诊断」折叠区；当前设置只读 JSON 在页尾。</dd>
        </dl>
        <div class="info-acts"><button class="ghost" onclick={() => (showSettingsInfo = false)}>知道了</button></div>
      </div>
    {/if}
  </div>

  <div class="v-toolbar settings-bar">
    <div class="search-box v-field">
      <UiIcon name="search" size={14} />
      <input
        class="search"
        bind:this={searchInput}
        bind:value={query}
        placeholder="搜索设置项（Ctrl+K）"
        aria-label="搜索设置项"
      />
      {#if query}<button class="qclear" onclick={clearSearch} aria-label="清除搜索" use:tip={{ text: '清除搜索', key: 'Esc', placement: 'bottom' }}><UiIcon name="close" size={12} /></button>{/if}
    </div>
    <span class="hit">{query.trim() || onlyChanged ? `命中 ${hitCount} / ${totalCount} 项` : `共 ${totalCount} 项设置`}{onlyChanged ? ' · 只看已改' : ''}</span>
    <div class="bar-status" aria-label="设置存储状态">
      <span class="v-pill" class:ok={$storageInfo.storage === 'persistent'} class:warn={$storageInfo.storage !== 'persistent'}>存储 {storageText}</span>
      <span class="v-pill" title={$settings.rev ? new Date($settings.rev).toLocaleString() : ''}>保存于 {$settings.rev === 0 ? '—' : new Date($settings.rev).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })}</span>
    </div>
    <span class="bar-acts">
      <button class="ghost" class:on={onlyChanged} aria-pressed={onlyChanged} onclick={toggleOnlyChanged} use:tip={{ text: '只显示与出厂默认不同的字段', key: 'F', placement: 'bottom' }}><UiIcon name="filter" size={13} /> 只看已改{changedTotal > 0 ? ` ${changedTotal}` : ''} <kbd>F</kbd></button>
      <button class="ghost" onclick={exportSettings} use:tip={{ text: '导出各组设置、收藏与播放列表来源到 fluxhub-settings.json', key: 'E', placement: 'bottom' }}><UiIcon name="download" size={13} /> 导出设置 <kbd>E</kbd></button>
      <button class="ghost" onclick={() => settingsFile?.click()} use:tip={{ text: '导入 fluxhub-settings.json（整份覆盖同名组；收藏与播放列表来源按来源去重合并）', placement: 'bottom' }}><UiIcon name="upload" size={13} /> 导入设置</button>
      <input bind:this={settingsFile} type="file" accept=".json,application/json" onchange={(e) => void pickSettings(e)} hidden />
    </span>
  </div>

  {#if (query.trim() || onlyChanged) && hitCount === 0}
    <p class="v-banner" role="status">
      {query.trim()
        ? '没有匹配的设置项：试试「主题」「音量」「日志」「字号」，或点 × 清空搜索。'
        : '没有已改的设置项：各组设置都还是出厂默认，按 F 可恢复显示全部字段。'}
    </p>
  {/if}
  {#if pendingImport}
    <div class="v-banner confirm-import" role="alertdialog" aria-label="确认导入设置" bind:this={importConfirmEl}>
      <span>
        「{pendingImport.name}」含 {pendingImport.groups.length} 组设置（{pendingImport.groups.join('、')}）{#if pendingImport.favorites}，附带 {pendingImport.favorites.length} 条收藏（按 URL 去重合并，不覆盖现有收藏）{:else if pendingImport.favoritesInvalid}，收藏字段格式无效将被跳过（不覆盖现有收藏）{/if}{#if pendingImport.playlistLibrary}，附带 {pendingImport.playlistLibrary.length} 个播放列表来源（按来源去重合并，不覆盖现有库）{:else if pendingImport.playlistLibraryInvalid}，播放列表库字段格式无效将被跳过（不覆盖现有库）{/if}：
        确认后覆盖本机同名组并写回内核库，不可撤销。
      </span>
      <button class="ghost" onclick={confirmImport}>确认导入</button>
      <button class="ghost" data-confirm-cancel onclick={cancelImport}>取消</button>
    </div>
  {/if}
  {#if settingsNote}
    <p class="op-note" class:errline={settingsNoteErr} role="status">{settingsNote}</p>
  {/if}

  <div class="settings-layout">
    <div class="settings-nav-wrap">
      <button
        class="settings-nav-toggle focus-corner"
        type="button"
        bind:this={navToggle}
        aria-expanded={navCompactOpen}
        aria-controls="settings-nav-list"
        aria-label={`分组导航，当前 ${activeNavLabel}`}
        onclick={() => (navCompactOpen = !navCompactOpen)}
      >分组导航 · {activeNavLabel} <span class="sn-caret" aria-hidden="true">{navCompactOpen ? '▴' : '▾'}</span></button>
      <nav id="settings-nav-list" class="settings-nav" class:open={navCompactOpen} aria-label="设置分组">
        <p class="sn-title" aria-hidden="true">设置分组</p>
        {#each SETTINGS_GROUPS as g (g.id)}
          {#if g.id !== 'pet' || petKnown}
            {@const hits = groupHits[g.id] ?? 0}
            {@const changed = navChanged(g.id)}
            {@const dim = filtering && hits === 0}
            <button
              class="sn-item focus-corner"
              class:on={activeGroup === g.id}
              type="button"
              disabled={dim}
              data-group={g.id}
              aria-current={activeGroup === g.id ? 'location' : undefined}
              aria-label={filtering
                ? `${g.label}，命中 ${hits} 项`
                : changed > 0 ? `${g.label}，已改 ${changed} 项` : g.label}
              onclick={() => jumpToGroup(g.id)}
              onkeydown={(e) => onNavKeydown(e, g.id)}
              title={filtering
                ? `${g.label} · 命中 ${hits} 项`
                : changed > 0 ? `${g.label} · 已改 ${changed} 项` : g.label}
            >
              <span class="sn-name">{g.label}</span>
              {#if filtering}
                {#if hits > 0}<span class="sn-count num">{hits}</span>{/if}
              {:else if changed > 0}
                <span class="sn-count num" title={`已改 ${changed} 项`}>{changed}</span>
              {/if}
            </button>
          {/if}
        {/each}
      </nav>
    </div>
    <div class="settings-main">
      <div class="settings-cards">
  <!-- ── 外观 ─────────────────────────────────────────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-appearance">
    <header class="card-head">
      <h4 id="grp-appearance">外观</h4>
      <div class="head-acts">
        <span class="badge v-tag pill num warn" class:zero={diffCount('appearance') === 0}>已改 {diffCount('appearance')} 项</span>
        <button class="ghost" onclick={() => resetGroup('appearance')} disabled={diffCount('appearance') === 0}>恢复本组默认</button>
      </div>
    </header>

    <div class="field" data-key="appearance.theme">
      <span class="label" id="lbl-theme">主题</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-theme">
        {#each THEMES as t (t.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.appearance.theme === t.v}
            tabindex={$settings.appearance.theme === t.v ? 0 : -1}
            class:on={$settings.appearance.theme === t.v}
            onclick={() => setSettings({ appearance: { theme: t.v } })}
            onkeydown={(e) => rove(e, THEMES.map((x) => x.v), $settings.appearance.theme, (v) => setSettings({ appearance: { theme: v } }))}
          >{t.label}</button>
        {/each}
      </div>
    </div>

    <div class="field" data-key="appearance.density">
      <span class="label" id="lbl-density">密度</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-density" aria-describedby="density-note">
        {#each DENSITIES as d (d.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.appearance.density === d.v}
            tabindex={$settings.appearance.density === d.v ? 0 : -1}
            class:on={$settings.appearance.density === d.v}
            onclick={() => setSettings({ appearance: { density: d.v } })}
            onkeydown={(e) => rove(e, DENSITIES.map((x) => x.v), $settings.appearance.density, (v) => setSettings({ appearance: { density: v } }))}
          >{d.label}<em>{d.hint}</em></button>
        {/each}
      </div>
      <p class="note" id="density-note">单档 = 标准周密度（图标 32 / 卡高 112 / 间距 16）；紧凑档按 0.8 收紧：视图留白、卡片内距与网格间距、桌面左栏行高同步收紧（图标 26 / 卡高 90 / 间距 12），节目单网格行高 62 → 56、播放列表行高 52 → 46。三形态的触控目标 44 / 48 不回退。</p>
    </div>

    <div class="field" data-key="appearance.motion">
      <span class="label" id="lbl-motion">动效</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-motion">
        {#each MOTIONS as m (m.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.appearance.motion === m.v}
            tabindex={$settings.appearance.motion === m.v ? 0 : -1}
            class:on={$settings.appearance.motion === m.v}
            onclick={() => setSettings({ appearance: { motion: m.v } })}
            onkeydown={(e) => rove(e, MOTIONS.map((x) => x.v), $settings.appearance.motion, (v) => setSettings({ appearance: { motion: v } }))}
          >{m.label}</button>
        {/each}
      </div>
    </div>

    <div class="field" data-key="appearance.textScale">
      <span class="label" id="lbl-textscale">字号</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-textscale">
        {#each TEXT_SCALES as t (t.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.appearance.textScale === t.v}
            tabindex={$settings.appearance.textScale === t.v ? 0 : -1}
            class:on={$settings.appearance.textScale === t.v}
            onclick={() => setSettings({ appearance: { textScale: t.v } })}
            onkeydown={(e) => rove(e, TEXT_SCALES.map((x) => x.v), $settings.appearance.textScale, (v) => setSettings({ appearance: { textScale: v } }))}
          >{t.label}<em>{t.hint}</em></button>
        {/each}
      </div>
    </div>
  </section>

  <!-- ── 播放 ─────────────────────────────────────────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-playback">
    <header class="card-head">
      <h4 id="grp-playback">播放</h4>
      <div class="head-acts">
        <span class="badge v-tag pill num warn" class:zero={diffCount('playback') === 0}>已改 {diffCount('playback')} 项</span>
        <button class="ghost" onclick={() => resetGroup('playback')} disabled={diffCount('playback') === 0}>恢复本组默认</button>
      </div>
    </header>

    <div class="field" data-key="playback.mode">
      <span class="label" id="lbl-mode">默认形态</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-mode">
        {#each MODES as m (m.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.playback.mode === m.v}
            tabindex={$settings.playback.mode === m.v ? 0 : -1}
            class:on={$settings.playback.mode === m.v}
            onclick={() => setSettings({ playback: { mode: m.v } })}
            onkeydown={(e) => rove(e, MODES.map((x) => x.v), $settings.playback.mode, (v) => setSettings({ playback: { mode: v } }))}
          >{m.label}</button>
        {/each}
      </div>
      <p class="note">这里是<b>默认</b>；播放列表页的「本次播放」只影响当次，不写这里。</p>
    </div>

    <div class="field" data-key="playback.hwdec">
      <span class="label" id="lbl-hwdec">硬解</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-hwdec">
        {#each HWDEC as h (h.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.playback.hwdec === h.v}
            tabindex={$settings.playback.hwdec === h.v ? 0 : -1}
            class:on={$settings.playback.hwdec === h.v}
            onclick={() => setSettings({ playback: { hwdec: h.v } })}
            onkeydown={(e) => rove(e, HWDEC.map((x) => x.v), $settings.playback.hwdec, (v) => setSettings({ playback: { hwdec: v } }))}
          >{h.label}</button>
        {/each}
      </div>
    </div>

    <div class="field row" data-key="playback.resume">
      <div>
        <span class="label" id="lbl-resume">续播</span>
        <p class="note">下次打开同一部片时回到上次位置。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.playback.resume}
        aria-labelledby="lbl-resume"
        class:on={$settings.playback.resume}
        onclick={() => setSettings({ playback: { resume: !$settings.playback.resume } })}
      ><i aria-hidden="true"></i>{$settings.playback.resume ? '开' : '关'}</button>
    </div>

    <div
      class="field row"
      data-key="playback.relay"
      title="同一播放会话内，下一集沿用起播时的选择；重新起播后才会按新开关执行。"
    >
      <div>
        <span class="label" id="lbl-relay">直播中继</span>
        <p class="note" id="note-relay">让卡顿/花屏的网络直播先经本机中继转发（重封装、不重编码、画质无损）。重新起播后生效；仅对网络地址（http/https）生效，本地文件不走；失败自动回退直连。</p>
        <!-- 单槽固定高度：状态 chip 常驻（不随开关增删行，下方「音量」不跳位）。 -->
        <p class="relay-probe" id="relay-status" role="status" aria-live="polite" title={relayLastError ? `上次中继未生效：${relayLastError}` : undefined}>
          {#if relayFfmpeg === 'checking'}
            <span class="v-pill">正在检查 FFmpeg…</span>
          {:else if relayFfmpeg === 'ready'}
            <span class="v-pill ok">FFmpeg 已就绪</span>
          {:else if relayFfmpeg === 'missing'}
            <span class="v-pill warn">未检测到 FFmpeg · 开启后仍走直连</span>
            <button class="link-btn" onclick={() => void refreshRelayProbe()}>重新检测</button>
          {:else if relayFfmpeg === 'failed'}
            <span class="v-pill warn">FFmpeg 检测失败</span>
            <button class="link-btn" onclick={() => void refreshRelayProbe()}>重试</button>
          {:else}
            <span class="v-pill">此版本不支持中继检测</span>
          {/if}
        </p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.playback.relay}
        aria-labelledby="lbl-relay"
        aria-describedby="note-relay relay-status"
        disabled={relayFfmpeg === 'unsupported'}
        title={relayFfmpeg === 'unsupported' ? '当前宿主不支持直播中继' : undefined}
        class:on={$settings.playback.relay}
        onclick={() => setSettings({ playback: { relay: !$settings.playback.relay } })}
      ><i aria-hidden="true"></i>{$settings.playback.relay ? '开' : '关'}</button>
    </div>

    <div class="field" data-key="playback.volume">
      <label class="label" for="vol">音量 <em class="num">{$settings.playback.volume}</em></label>
      <!-- 提交放在 change（松手）而不是 input：拖动时写 60 次 localStorage 没必要。 -->
      <input
        id="vol"
        type="range"
        min="0"
        max="100"
        step="1"
        value={$settings.playback.volume}
        onchange={(e) => setSettings({ playback: { volume: Number(e.currentTarget.value) } })}
        onkeydown={(e) => {
          if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
        }}
      />
    </div>
  </section>

  <!-- ── 语音播报（P0-C：voice.announcements 设置迁移 / 试听 / 熔断） ── -->
  <section class="card" data-focus-group aria-labelledby="grp-voice">
    <header class="card-head">
      <h4 id="grp-voice">语音播报</h4>
      <div class="head-acts">
        <span class="badge v-tag pill num warn" class:live={$settings.voice.announcements.enabled} class:zero={!$settings.voice.announcements.enabled}>{voiceSummary}</span>
        <span class="badge v-tag pill num warn" class:zero={diffCount('voice') === 0}>已改 {diffCount('voice')} 项</span>
        <button class="ghost" onclick={() => resetGroup('voice')} disabled={diffCount('voice') === 0}>恢复本组默认</button>
      </div>
    </header>

    <div class="field row" data-key="voice.announcements.enabled">
      <div>
        <span class="label" id="lbl-va-enabled">启用播报</span>
        <p class="note">默认关闭：不新增任何自动播报；试听不受此开关限制。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.voice.announcements.enabled}
        aria-labelledby="lbl-va-enabled"
        class:on={$settings.voice.announcements.enabled}
        onclick={() => setSettings({ voice: { announcements: { enabled: !$settings.voice.announcements.enabled } } })}
      ><i aria-hidden="true"></i>{$settings.voice.announcements.enabled ? '开' : '关'}</button>
    </div>

    <!-- R45：喊「果果」唤醒（常听一句 → 命中才应答；与按住说话共用 ASR 会话） -->
    <div class="field row" data-key="voice.wake.enabled">
      <div>
        <span class="label" id="lbl-va-wake">喊「{$settings.voice.wake.word}」唤醒</span>
        <p class="note">默认关闭：打开后后台会一直占着麦克风听一句，听见唤醒词才应答并自动接一轮对话；桌宠隐藏时不听，按住果果说话时自动让路。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.voice.wake.enabled}
        aria-labelledby="lbl-va-wake"
        class:on={$settings.voice.wake.enabled}
        onclick={() => setSettings({ voice: { wake: { enabled: !$settings.voice.wake.enabled } } })}
      ><i aria-hidden="true"></i>{$settings.voice.wake.enabled ? '开' : '关'}</button>
    </div>

    <div class="field" data-key="voice.wake.word">
      <label class="label" for="va-wake-word">唤醒词 <em class="num">{$settings.voice.wake.word.length} 字</em></label>
      <div class="search-box v-field">
        <input
          id="va-wake-word"
          class="search"
          type="text"
          maxlength="6"
          placeholder="果果"
          aria-label="唤醒词（1–6 个字）"
          value={$settings.voice.wake.word}
          onchange={(e) => setSettings({ voice: { wake: { word: e.currentTarget.value || '果果' } } })}
        />
      </div>
      <p class="note">1–6 个字，默认「果果」；识别结果里出现这个词就算唤醒，「果果，今天天气怎么样」这种一口气说完的也会直接回答。</p>
    </div>

    <div class="field" data-key="voice.announcements.preset">
      <span class="label" id="lbl-va-preset">播报预设</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-va-preset">
        {#each VOICE_PRESETS as p (p.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.voice.announcements.preset === p.v}
            tabindex={$settings.voice.announcements.preset === p.v ? 0 : -1}
            class:on={$settings.voice.announcements.preset === p.v}
            onclick={() => setSettings({ voice: { announcements: { preset: p.v } } })}
            onkeydown={(e) => rove(e, VOICE_PRESETS.map((x) => x.v), $settings.voice.announcements.preset, (v) => setSettings({ voice: { announcements: { preset: v } } }))}
          >{p.label}</button>
        {/each}
      </div>
      <p class="note">仅严重 / 重要 / 全部；首期不抢占正在播放的朗读或译文（D09）。</p>
    </div>

    <div class="field" data-key="voice.announcements.scenes">
      <span class="label" id="lbl-va-scenes">播报场景</span>
      <div class="scene-grid" role="group" aria-labelledby="lbl-va-scenes">
        {#each VOICE_SCENES as sc (sc.v)}
          <div class="scene-row">
            <span class="scene-name">{sc.label}<em>{sc.desc}</em></span>
            <button
              class="switch focus-corner"
              role="switch"
              aria-checked={$settings.voice.announcements.scenes[sc.v]}
              aria-label={`${sc.label}场景播报`}
              class:on={$settings.voice.announcements.scenes[sc.v]}
              onclick={() => setVoiceScene(sc.v, !$settings.voice.announcements.scenes[sc.v])}
            ><i aria-hidden="true"></i>{$settings.voice.announcements.scenes[sc.v] ? '开' : '关'}</button>
          </div>
        {/each}
      </div>
      <p class="note">按业务来源过滤自动播报；关闭某一场景后该类通知静默丢弃（不占队列）。严重提醒（P0）不受场景开关限制，试听也不受影响。</p>
    </div>

    <div class="field row" data-key="voice.announcements.quietHours.enabled">
      <div>
        <span class="label" id="lbl-va-quiet">夜间免打扰</span>
        <p class="note">时段内只保留严重提醒（P0，仍附视觉提示）；重要与普通通知静默丢弃。支持跨零点（如 22:00 至 07:00）。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.voice.announcements.quietHours.enabled}
        aria-labelledby="lbl-va-quiet"
        class:on={$settings.voice.announcements.quietHours.enabled}
        onclick={() => setQuietHours({ enabled: !$settings.voice.announcements.quietHours.enabled })}
      ><i aria-hidden="true"></i>{$settings.voice.announcements.quietHours.enabled ? '开' : '关'}</button>
    </div>

    <div class="field" data-key="voice.announcements.quietHours.range">
      <label class="label" for="va-quiet-start">免打扰时段</label>
      <div class="quiet-row">
        <input
          id="va-quiet-start"
          type="time"
          step="60"
          aria-label="免打扰开始时间"
          value={$settings.voice.announcements.quietHours.start}
          onchange={(e) => setQuietHours({ start: e.currentTarget.value })}
        />
        <span class="quiet-sep">至</span>
        <input
          id="va-quiet-end"
          type="time"
          step="60"
          aria-label="免打扰结束时间"
          value={$settings.voice.announcements.quietHours.end}
          onchange={(e) => setQuietHours({ end: e.currentTarget.value })}
        />
        {#if voiceProbe && $settings.voice.announcements.quietHours.enabled}
          <span class="v-pill" class:warn={voiceProbe.quietActive} class:ok={!voiceProbe.quietActive}>
            {voiceProbe.quietActive ? '当前处于免打扰时段' : '当前不在免打扰时段'}
          </span>
        {/if}
      </div>
      <p class="note">按本机本地时间判定；起止时间相同视为未启用。试听不受免打扰限制。</p>
    </div>

    <div class="field" data-key="voice.announcements.voice">
      <label class="label" for="va-voice">播报音色</label>
      <div class="probe-row">
        <select
          id="va-voice"
          value={$settings.voice.announcements.voice}
          onchange={(e) => setSettings({ voice: { announcements: { voice: e.currentTarget.value } } })}
        >
          <option value="default">系统默认（SAPI）</option>
          {#each NEURAL_VOICES as nv (nv.v)}
            <option value={nv.v}>{nv.label}（更自然）</option>
          {/each}
          {#if $settings.voice.announcements.voice !== 'default' && !NEURAL_VOICES.some((nv) => nv.v === $settings.voice.announcements.voice) && !announceVoices.some((v) => v.name === $settings.voice.announcements.voice)}
            <option value={$settings.voice.announcements.voice}>{$settings.voice.announcements.voice}（当前）</option>
          {/if}
          {#each announceVoices as v (v.name)}
            <option value={v.name}>{v.name}{v.culture ? ` · ${v.culture}` : ''}</option>
          {/each}
        </select>
        <button class="link-btn" onclick={() => void loadAnnounceVoices()} disabled={!announceVoicesReady}>
          刷新音色列表
        </button>
        {#if announceVoicesReady}
          <span class="hit">已读取 {announceVoices.length} 个系统音色{announceNeuralReady === true ? ' · 离线神经可用' : ''}</span>
        {/if}
      </div>
      {#if announceNeuralReady === false}
        <p class="note" role="status">未找到离线神经模型（tools/pet-tts）：选择离线神经音色会自动回退系统默认语音，补齐模型后点「刷新音色列表」恢复。</p>
      {/if}
      <p class="note">
        离线神经语音使用 VITS aishell3 多说话人模型，音色更自然，适合短通知；超过 400 字、模型缺失或合成失败时自动回退系统语音。其余音色来自本机 SAPI。
      </p>
    </div>

    <div class="field" data-key="voice.announcements.rate">
      <span class="label" id="lbl-va-rate">播报语速</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-va-rate">
        {#each VOICE_RATES as r (r.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={Math.abs($settings.voice.announcements.rate - r.v) < 0.005}
            tabindex={Math.abs($settings.voice.announcements.rate - r.v) < 0.005 ? 0 : -1}
            class:on={Math.abs($settings.voice.announcements.rate - r.v) < 0.005}
            onclick={() => setSettings({ voice: { announcements: { rate: r.v } } })}
            onkeydown={(e) => rove(e, VOICE_RATES.map((x) => x.v as number), $settings.voice.announcements.rate, (v) => setSettings({ voice: { announcements: { rate: v } } }))}
          >{r.label}</button>
        {/each}
      </div>
      <p class="note">1.0× 为原速；0.5–2.0× 对 SAPI 按对数映射 Rate，对离线神经按等比伸缩语速；慢速适合听清长通知，快速适合短提醒。</p>
    </div>

    <div class="field" data-key="voice.announcements.volume">
      <label class="label" for="va-vol">播报音量 <em class="num">{$settings.voice.announcements.volume}</em></label>
      <p class="note">系统语音实例音量（0–100），与播放器压低比例分开，互不覆盖（D12）。</p>
      {#if $settings.voice.announcements.volume === 0}
        <p class="note">音量为 0 时播报不会出声（视觉提示仍在），试听同样无声。</p>
      {/if}
      <input
        id="va-vol"
        type="range"
        min="0"
        max="100"
        step="1"
        value={$settings.voice.announcements.volume}
        oninput={(e) => setSettings({ voice: { announcements: { volume: Number(e.currentTarget.value) } } })}
        onkeydown={(e) => {
          if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
        }}
      />
    </div>

    <div class="field row" data-key="voice.announcements.duckPlayback">
      <div>
        <span class="label" id="lbl-va-duck">播报时压低播放</span>
        <p class="note">播报期间临时压低内嵌播放页音量，结束后按音量版本令牌恢复；用户手动改音量后旧恢复自动失效。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.voice.announcements.duckPlayback}
        aria-labelledby="lbl-va-duck"
        class:on={$settings.voice.announcements.duckPlayback}
        onclick={() => setSettings({ voice: { announcements: { duckPlayback: !$settings.voice.announcements.duckPlayback } } })}
      ><i aria-hidden="true"></i>{$settings.voice.announcements.duckPlayback ? '开' : '关'}</button>
    </div>

    <div class="field" data-key="voice.announcements.duckPercent">
      <label class="label" for="va-duck">压低时保留 <em class="num">{$settings.voice.announcements.duckPercent}%</em></label>
      <input
        id="va-duck"
        type="range"
        min="10"
        max="80"
        step="5"
        disabled={!$settings.voice.announcements.duckPlayback}
        value={$settings.voice.announcements.duckPercent}
        oninput={(e) => setSettings({ voice: { announcements: { duckPercent: Number(e.currentTarget.value) } } })}
        onkeydown={(e) => {
          if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
        }}
      />
    </div>

    <div class="field" data-key="voice.announcements.trial">
      <span class="label">试听与熔断</span>
      <p class="relay-probe" role="status" aria-live="polite">
        {#if voiceProbe === null}
          <span class="v-pill">此版本不支持播报状态</span>
        {:else if voiceProbe.active}
          <span class="v-pill warn">熔断中 · 连续失败 {voiceProbe.consecutiveFailures} 次</span>
        {:else if voiceProbe.available}
          <span class="v-pill ok">TTS 可用{voiceProbe.lastOutcome !== 'idle' ? ` · 最近 ${voiceProbe.lastOutcome}` : ''}</span>
        {:else}
          <span class="v-pill warn">TTS 不可用{voiceProbe.unavailableReason ? ` · ${voiceProbe.unavailableReason}` : ''}</span>
        {/if}
        {#if voiceProbe}
          <span class="v-pill" class:warn={voiceProbe.state !== 'idle' || voiceProbe.queueLen > 0} class:ok={voiceProbe.state === 'idle' && voiceProbe.queueLen === 0}>
            {voiceProbe.state === 'speaking' ? '播报中' : voiceProbe.queueLen > 0 ? `排队 ${voiceProbe.queueLen} 条` : '空闲'}
          </span>
        {/if}
        {#if voiceProbe && (voiceProbe.state !== 'idle' || voiceProbe.queueLen > 0)}
          <button class="link-btn" onclick={() => void stopVoiceTrial()}>停止播报</button>
        {/if}
        <button class="link-btn" onclick={() => void refreshVoiceProbe()}>刷新</button>
      </p>
      {#if voiceProbe && voiceProbe.recentErrors.length > 0}
        <p class="note" role="status">最近未播原因：{voiceProbe.recentErrors.join('；')}</p>
      {/if}
      <div class="probe-row">
        <div class="search-box v-field">
          <input
            class="search"
            type="text"
            aria-label="试听文案"
            placeholder="试听文案，默认：语音播报测试"
            maxlength="160"
            bind:value={voiceTrialText}
          />
        </div>
        <button class="ghost" onclick={() => void trialVoice()} disabled={voiceTrial === 'testing'}>
          {voiceTrial === 'testing' ? '试听中…' : '试听（重置熔断并探测）'}
        </button>
      </div>
      {#if voiceTrialMsg}
        <p class="note" role="status">{voiceTrialMsg}</p>
      {/if}
      <p class="note">连续失败 3 次熔断 30 秒；试听会先重置熔断重新探测系统语音，并按当前音色、语速与音量念一句。</p>
    </div>
  </section>

  <!-- ── 桌宠（P2：一键显隐 + 记住上次状态；托盘菜单同源） ── -->
  {#if petKnown}
    <section class="card" data-focus-group aria-labelledby="grp-pet">
      <header class="card-head">
        <h4 id="grp-pet">桌宠</h4>
        <div class="head-acts">
          <span class="badge v-tag pill num warn" class:live={petVisible && petInstalled} class:zero={!petVisible || !petInstalled}>{petSummary}</span>
        </div>
      </header>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-visible">显示桌面宠物「果果」</span>
          <p class="note">
            {#if !petInstalled}
              未找到桌宠组件 fluxhub-pet.exe（重新安装 FluxHub 可恢复）。
            {:else}
              随 FluxHub 启动和关闭：主程序运行时桌宠在桌面，退出主程序桌宠一并退出。关闭桌宠后托盘保留图标，右键菜单「显示桌宠」或双击托盘图标可随时唤回；全局快捷键（任意软件前台都生效）：Ctrl+Alt+H 隐藏 / 显示桌宠、Ctrl+Alt+M 显示主界面、Ctrl+Alt+L 锁定位置、Ctrl+Alt+V 语音提示、Ctrl+Alt+B 气泡提示、Ctrl+Alt+S 切换大小、Ctrl+Alt+W 桌面漫步；状态记在 pet.json，重启保持上次选择。
            {/if}
            {#if petNote} {petNote}{/if}
          </p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={petVisible}
          aria-labelledby="lbl-pet-visible"
          class:on={petVisible}
          aria-busy={petBusy}
          disabled={!petInstalled || petBusy}
          onclick={() => void togglePet()}
        ><i aria-hidden="true"></i>{petVisible ? '开' : '关'}</button>
      </div>

      <div class="field" data-key="pet.size">
        <span class="label" id="lbl-pet-size">桌宠大小</span>
        <div class="seg" role="radiogroup" aria-labelledby="lbl-pet-size" aria-describedby="pet-size-note">
          {#each PET_SIZES as s (s.v)}
            <button
              class="focus-corner v-chip"
              role="radio"
              aria-checked={petSize === s.v}
              tabindex={petSize === s.v ? 0 : -1}
              class:on={petSize === s.v}
              disabled={!petInstalled || petBusy}
              onclick={() => void setPetField({ size: s.v }, `桌宠大小已切到「${s.label}」（${s.hint} 逻辑宽）。`)}
              onkeydown={(e) => rove(e, PET_SIZES.map((x) => x.v), petSize, (v) => void setPetField({ size: v }, `桌宠大小已切到「${v}」。`))}
            >{s.label}<em>{s.hint}</em></button>
          {/each}
        </div>
        <p class="note" id="pet-size-note">小 96 / 中 128 / 大 160（逻辑宽，默认大）。窗口始终 300×340 透明贴图，仅缩放形象；气泡与右键菜单跟随大小自动让位。</p>
      </div>

      <div class="field" data-key="pet.skin">
        <span class="label" id="lbl-pet-skin">桌宠皮肤</span>
        <div class="seg" role="radiogroup" aria-labelledby="lbl-pet-skin" aria-describedby="pet-skin-note">
          {#each PET_SKINS as s (s.v)}
            <button
              class="focus-corner v-chip"
              role="radio"
              aria-checked={petSkin === s.v}
              tabindex={petSkin === s.v ? 0 : -1}
              class:on={petSkin === s.v}
              disabled={!petInstalled || petBusy}
              onclick={() => void setPetField({ skin: s.v }, `桌宠皮肤已换成「${s.label}」。`)}
              onkeydown={(e) => rove(e, PET_SKINS.map((x) => x.v), petSkin, (v) => void setPetField({ skin: v }, `桌宠皮肤已换成「${v}」。`))}
            >{s.label}</button>
          {/each}
        </div>
        <p class="note" id="pet-skin-note">只换配色、不改形象：经典（青绿）/ 蜜桃 / 葡萄 / 海蓝，默认经典；右键菜单点「皮肤」同源轮换，选择记在 pet.json，重启保持。</p>
      </div>

      <div class="field" data-key="pet.accessory">
        <span class="label" id="lbl-pet-accessory">桌宠配饰</span>
        <div class="seg" role="radiogroup" aria-labelledby="lbl-pet-accessory" aria-describedby="pet-accessory-note">
          {#each PET_ACCESSORIES as a (a.v)}
            <button
              class="focus-corner v-chip"
              role="radio"
              aria-checked={petAccessory === a.v}
              tabindex={petAccessory === a.v ? 0 : -1}
              class:on={petAccessory === a.v}
              disabled={!petInstalled || petBusy}
              onclick={() => void setPetField({ accessory: a.v }, a.v === 'none' ? '已取下桌宠配饰。' : `桌宠配饰已换成「${a.label}」。`)}
              onkeydown={(e) => rove(e, PET_ACCESSORIES.map((x) => x.v), petAccessory, (v) => void setPetField({ accessory: v }, v === 'none' ? '已取下桌宠配饰。' : `桌宠配饰已换成「${v}」。`))}
            >{a.label}</button>
          {/each}
        </div>
        <p class="note" id="pet-accessory-note">可选无 / 蝴蝶结 / 小皇冠 / 围巾 / 小披风，默认无；只戴装饰，不改配色与表情，四套皮肤都能戴。右键菜单点「配饰」同源轮换，选择记在 pet.json，重启保持。</p>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-bubble">气泡提示</span>
          <p class="note">关闭后只做表情不出气泡（P0 仅视觉提醒也不弹）。同一时刻最多 1 个气泡 + 1 个排队位；主窗口在前台时普通提示只做表情，critical 仍出；同事件 2s 内合并。</p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={petBubble}
          aria-labelledby="lbl-pet-bubble"
          class:on={petBubble}
          disabled={!petInstalled || petBusy}
          onclick={() => void setPetField({ bubble: !petBubble }, petBubble ? '已关闭桌宠气泡（只留表情）。' : '已开启桌宠气泡。')}
        ><i aria-hidden="true"></i>{petBubble ? '开' : '关'}</button>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-voice">语音提示</span>
          <p class="note">桌宠念自己的短提示（任务完成 / 失败提醒 / 安排到期 / 按住对话回复），以及 FluxHub 启动问候与退出告别：常见短句播预录语音包，动态内容走离线 VITS fanchen-C 16kHz 神经语音，失败再回落本机系统语音。关闭后立即静音，启动与退出也不再发声。</p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={petVoice}
          aria-labelledby="lbl-pet-voice"
          class:on={petVoice}
          disabled={!petInstalled || petBusy}
          onclick={() => void setPetField({ voice: !petVoice }, petVoice ? '已关闭桌宠语音提示。' : '已开启桌宠语音提示。')}
        ><i aria-hidden="true"></i>{petVoice ? '开' : '关'}</button>
      </div>

      <div class="field" data-key="pet.voiceTone">
        <span class="label" id="lbl-pet-voicetone">桌宠音色</span>
        <div class="probe-row">
          <div class="seg" role="radiogroup" aria-labelledby="lbl-pet-voicetone" aria-describedby="pet-voicetone-note">
            {#each PET_VOICE_TONES as t (t.v)}
              <button
                class="focus-corner v-chip"
                role="radio"
                aria-checked={petVoiceTone === t.v}
                tabindex={petVoiceTone === t.v ? 0 : -1}
                class:on={petVoiceTone === t.v}
                disabled={!petInstalled || petBusy}
                onclick={() => void setPetField({ voiceTone: t.v }, `桌宠音色已切到「${t.label}」。`)}
                onkeydown={(e) => rove(e, PET_VOICE_TONES.map((x) => x.v), petVoiceTone, (v) => void setPetField({ voiceTone: v }, `桌宠音色已切到「${v}」。`))}
              >{t.label}</button>
            {/each}
          </div>
          <button
            class="ghost focus-corner"
            disabled={!petInstalled || petBusy || !petVoice || !petVisible}
            onclick={() => void previewPetTone()}
          >试听</button>
        </div>
        <p class="note" id="pet-voicetone-note">柔和（默认）温柔耐听，播音是电视播音员般纯正普通话、吐字清晰铿锵有力，儿童是清亮童声。固定短句用预录语音包（播音档含唤醒应答，零等待），动态文案走离线 VITS fanchen-C 16kHz 神经语音合成，模型不可用时回落本机系统语音；各档音色换不同说话人与语速。试听需先显示桌宠并开启语音提示；选择记在 pet.json 的 voiceTone，重启保持。</p>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-pass">锁定位置（点击穿透）</span>
          <p class="note">开启后鼠标点击穿过桌宠落到下层窗口；经托盘「解除位置锁定」或关闭本开关恢复。</p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={petPassThrough}
          aria-labelledby="lbl-pet-pass"
          class:on={petPassThrough}
          disabled={!petInstalled || petBusy}
          onclick={() => void setPetField({ passThrough: !petPassThrough }, petPassThrough ? '已解除位置锁定。' : '已锁定位置：点击穿过桌宠。')}
        ><i aria-hidden="true"></i>{petPassThrough ? '开' : '关'}</button>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-walk">桌面漫步</span>
          <p class="note">默认关闭。开启后「果果」沿当前显示器工作区底边左右慢慢走、到边折返并转身；按住拖动、锁定位置、隐藏桌宠或全屏播放时自动暂停，关闭后记住停下的位置。也可用右键菜单、托盘「桌面漫步」或 Ctrl+Alt+W 开关。</p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={petWalk}
          aria-labelledby="lbl-pet-walk"
          class:on={petWalk}
          disabled={!petInstalled || petBusy}
          onclick={() => void setPetField({ walk: !petWalk }, petWalk ? '已关闭桌面漫步。' : '已开启桌面漫步：果果开始左右散步。')}
        ><i aria-hidden="true"></i>{petWalk ? '开' : '关'}</button>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-position">位置记忆（多显示器）</span>
          <p class="note">
            拖动松手会记住显示器设备名与屏内归一化坐标，下次启动回到原屏原位；该显示器已断开则回主显示器右下角。当前记忆：{petMonitor || '主显示器默认位'}。
          </p>
        </div>
        <button class="ghost focus-corner" onclick={() => void resetPetPosition()} disabled={!petInstalled || petBusy}>归位</button>
      </div>

      <div class="field row">
        <div>
          <span class="label" id="lbl-pet-follow">随 FluxHub 启动和关闭</span>
          <p class="note">固定开启（v0.6 定案）：主程序启动即拉起桌宠、退出即关闭桌宠（崩溃由 Job 兜底）；桌宠单独退出不影响主程序。</p>
        </div>
        <button
          class="switch focus-corner"
          role="switch"
          aria-checked={true}
          aria-labelledby="lbl-pet-follow"
          class:on={true}
          disabled
        ><i aria-hidden="true"></i>开</button>
      </div>
    </section>
  {/if}

  <!-- ── 阅读 ─────────────────────────────────────────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-reader">
    <header class="card-head">
      <h4 id="grp-reader">阅读</h4>
      <div class="head-acts">
        <span class="badge v-tag pill num warn" class:zero={diffCount('reader') === 0}>已改 {diffCount('reader')} 项</span>
        <button class="ghost" onclick={() => resetGroup('reader')} disabled={diffCount('reader') === 0}>恢复本组默认</button>
      </div>
    </header>

    <div class="field" data-key="reader.theme">
      <span class="label" id="lbl-rtheme">阅读底色</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-rtheme">
        {#each READER_THEMES as r (r.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.reader.theme === r.v}
            tabindex={$settings.reader.theme === r.v ? 0 : -1}
            class:on={$settings.reader.theme === r.v}
            onclick={() => setSettings({ reader: { theme: r.v } })}
            onkeydown={(e) => rove(e, READER_THEMES.map((x) => x.v), $settings.reader.theme, (v) => setSettings({ reader: { theme: v } }))}
          >{r.label}</button>
        {/each}
      </div>
      <p class="note">与播放主题分开记：看书用暖色，观影用纯黑，互不覆盖。</p>
    </div>

    <div class="field" data-key="reader.fontScale">
      <label class="label" for="fscale">正文字号 <em class="num">{$settings.reader.fontScale.toFixed(2)}×</em></label>
      <input
        id="fscale"
        type="range"
        min="0.8"
        max="1.6"
        step="0.05"
        value={$settings.reader.fontScale}
        onchange={(e) => setSettings({ reader: { fontScale: Number(e.currentTarget.value) } })}
        onkeydown={(e) => {
          if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
        }}
      />
    </div>
  </section>

  <!-- ── 翻译与 AI（§9.4 后端选择 / 候选 B ai_status）────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-translation">
    <header class="card-head">
      <h4 id="grp-translation">翻译与 AI</h4>
      <div class="head-acts">
        <span class="badge v-tag pill num warn" class:zero={diffCount('translation') === 0}>已改 {diffCount('translation')} 项</span>
        <button class="ghost" onclick={() => resetGroup('translation')} disabled={diffCount('translation') === 0}>恢复本组默认</button>
      </div>
    </header>

    <div class="field row" data-key="ai.cloudEnabled">
      <div>
        <span class="label" id="lbl-cloud-ai">云端 AI</span>
        <p class="note" id="note-cloud-ai">默认关闭。关闭时全部云端 AI 降级为本地，本地模型与回环地址不受影响；仅限制 AI 外发，不影响 EPG、直播源与下载联网。</p>
        <!-- 单槽固定高度：状态 chip 常驻，开关切换不推走下方「翻译后端」。 -->
        <p class="relay-probe" id="cloud-ai-status" role="status" aria-live="polite">
          {#if $settings.ai.cloudEnabled}
            <span class="v-pill ok">已开启 · 允许云端外发</span>
          {:else}
            <span class="v-pill warn">已关闭 · 仅本地</span>
          {/if}
        </p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.ai.cloudEnabled}
        aria-labelledby="lbl-cloud-ai"
        aria-describedby="note-cloud-ai cloud-ai-status"
        disabled={!cloudAiSupported}
        title={!cloudAiSupported ? '当前宿主不支持，按关闭处理' : undefined}
        class:on={$settings.ai.cloudEnabled}
        onclick={() => {
          setSettings({ ai: { cloudEnabled: !$settings.ai.cloudEnabled } });
          void refreshAiUsage();
        }}
      ><i aria-hidden="true"></i>{$settings.ai.cloudEnabled ? '开' : '关'}</button>
    </div>

    <div class="field" data-key="translation.backend">
      <span class="label" id="lbl-backend">翻译后端</span>
      <div class="seg" role="radiogroup" aria-labelledby="lbl-backend">
        {#each BACKENDS as b (b.v)}
          <button
            class="focus-corner v-chip"
            role="radio"
            aria-checked={$settings.translation.backend === b.v}
            tabindex={$settings.translation.backend === b.v ? 0 : -1}
            class:on={$settings.translation.backend === b.v}
            onclick={() => setSettings({ translation: { backend: b.v } })}
            onkeydown={(e) => rove(e, BACKENDS.map((x) => x.v), $settings.translation.backend, (v) => setSettings({ translation: { backend: v } }))}
          >{b.label}</button>
        {/each}
      </div>
      <p class="note">自动：直播本地优先、电影在线优先，失败互为兜底；仅本地 / 仅在线为强制通道，失败降级保留原文。切换后端即换缓存键，不串译文。</p>
    </div>

    <div class="field row" data-key="translation.liveFrom">
      <div>
        <span class="label" id="lbl-live-from">直播双轨源语种</span>
        <p class="note">自动检测：按每批语音识别出的语种决定源语言（缺标签回退英语）；也可手动指定英语 / 日语 / 韩语等。源语种与目标语种相同时自动跳过翻译，不重复上屏。</p>
      </div>
      <select
        aria-labelledby="lbl-live-from"
        value={$settings.translation.liveFrom}
        onchange={(e) => setSettings({ translation: { liveFrom: e.currentTarget.value as AppSettings['translation']['liveFrom'] } })}
      >
        {#each LIVE_FROM_OPTIONS as l (l.v)}
          <option value={l.v}>{l.label}</option>
        {/each}
      </select>
    </div>

    <div class="field row" data-key="translation.liveTo">
      <div>
        <span class="label" id="lbl-live-to">直播双轨目标语种</span>
        <p class="note">直播双轨与声音翻译的目标语言；本地 8080 Qwen3-4B 与在线翻译通道共用同一套语种提示词，切换后新开的双轨生效。</p>
      </div>
      <select
        aria-labelledby="lbl-live-to"
        value={$settings.translation.liveTo}
        onchange={(e) => setSettings({ translation: { liveTo: e.currentTarget.value as AppSettings['translation']['liveTo'] } })}
      >
        {#each LIVE_TO_OPTIONS as l (l.v)}
          <option value={l.v}>{l.label}</option>
        {/each}
      </select>
    </div>

    <div class="field">
      <span class="label" id="lbl-probe">试译（translation_route）</span>
      <div class="probe-row">
        <div class="search-box v-field">
          <input
            class="search"
            bind:value={probeText}
            placeholder="输入一句英文试译"
            aria-label="试译文本"
            onkeydown={(e) => {
              if (e.key === 'Enter') void runTranslationProbe();
              if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') e.stopPropagation();
            }}
          />
        </div>
        <button class="ghost" onclick={() => void runTranslationProbe()} disabled={probeBusy || !probeText.trim()}>{probeBusy ? '翻译中…' : '试译'}</button>
      </div>
      {#if probeResult}<p class="note" role="status">{probeResult}</p>{/if}
      {#if probeErr}<p class="note errline" role="status">{probeErr}</p>{/if}
    </div>

    <div class="field" data-key="translation.backend.online">
      <span class="label" id="lbl-online">在线模型配置（硅基流动 Hunyuan-MT-7B / OpenAI 兼容）</span>
      <div class="online-rows">
        <div class="probe-row">
          <div class="search-box v-field">
            <input
              class="search"
              aria-label="在线接口地址"
              placeholder="endpoint：https://api.siliconflow.cn/v1/chat/completions"
              spellcheck="false"
              bind:value={onlineDraft.endpoint}
              onkeydown={fieldKeys}
            />
          </div>
          <button class="ghost" onclick={fillOnlinePreset} disabled={onlineBusy}>填入硅基流动预设</button>
        </div>
        <div class="probe-row">
          <div class="search-box v-field">
            <input
              class="search"
              aria-label="在线模型名"
              placeholder="model：tencent/Hunyuan-MT-7B"
              spellcheck="false"
              bind:value={onlineDraft.model}
              onkeydown={fieldKeys}
            />
          </div>
        </div>
        <div class="probe-row">
          <div class="search-box v-field">
            <input
              class="search"
              type="password"
              autocomplete="off"
              aria-label="在线 API 密钥"
              placeholder={onlineCfg?.apiKeySet ? `密钥已保存（${onlineCfg.apiKeyMasked || '••••'}），留空保持不变` : 'API Key：sk-…'}
              bind:value={onlineDraft.apiKey}
              onkeydown={fieldKeys}
            />
          </div>
          <button class="ghost primary" onclick={() => void saveOnlineCfg(false)} disabled={onlineBusy}>{onlineBusy ? '保存中…' : '保存在线配置'}</button>
          <button class="ghost" onclick={() => void saveOnlineCfg(true)} disabled={onlineBusy || !onlineCfg?.apiKeySet}>清除密钥</button>
          <button class="ghost" onclick={() => void probeOnline()} disabled={onlineProbeBusy || !probeText.trim()}>{onlineProbeBusy ? '在线试译中…' : '在线试译（用上方文本）'}</button>
        </div>
      </div>
      <p class="note" role="status">{onlineSummary}</p>
      <p class="note">Key 只保存在本机插件配置（com.acme.translate），保存后即时生效、不回显原文；硅基流动免费 Key 需实名后在控制台申请。</p>
      {#if onlineMsg}<p class="note" role="status">{onlineMsg}</p>{/if}
      {#if onlineErr}<p class="note errline" role="status">{onlineErr}</p>{/if}
    </div>

    <div class="field">
      <span class="label" id="lbl-ai">AI 状态（ai_status）</span>
      <div class="probe-row">
        <button class="ghost" onclick={() => void runAiAction('refresh')} disabled={aiActBusy}>刷新</button>
        <button class="ghost" onclick={() => void runAiAction('clear')} disabled={aiActBusy}>清缓存</button>
        <button class="ghost" onclick={() => void runAiAction('reset')} disabled={aiActBusy}>复位熔断</button>
      </div>
      {#if aiSnap}
        <p class="note" role="status">代次 {aiSnap.gen ?? 0} · 在途 mt {aiSnap.translation?.inflightByTask?.mt ?? 0}/{aiSnap.translation?.inflightMaxByTask?.mt ?? 8}、ai_aux {aiSnap.translation?.inflightByTask?.ai_aux ?? 0}/{aiSnap.translation?.inflightMaxByTask?.ai_aux ?? 2} · 缓存 {aiSnap.translation?.cache ?? 0}{aiSnap.translation?.persisted ? '（已落盘）' : '（未挂载落盘）'} · 段通道 {aiSnap.live?.segmentLen ?? 0}/{aiSnap.live?.segmentCap ?? 64} · 声音 {aiSnap.voice?.phase ?? 'idle'}</p>
        <p class="note" role="status">派生域：看点 {aiSnap.epg?.items?.length ?? 0} 条 · 摘要缓冲 {aiSnap.summary?.buffered ?? 0}/4 句{aiSnap.summary?.last?.text ? ` · 最近摘要「${aiSnap.summary.last.text}」` : ''}{aiSnap.summary?.lastMs ? `（${aiSnap.summary.lastMs} ms）` : ''} · 平均耗时 {aiSnap.derived?.avgLatencyMs ?? 0} ms · 过期 {aiSnap.derived?.expired ?? 0} · 源写入 {aiSnap.derived?.sourceWrites ?? 0}</p>
        <p class="note" role="status">语音语义兜底：采纳 {aiSnap.voiceIntent?.accepted ?? 0} · 降级 {aiSnap.voiceIntent?.degraded ?? 0} · 规则命中 {aiSnap.voiceIntent?.ruleHits ?? 0}{aiSnap.voiceIntent?.last?.actionId ? ` · 最近 ${aiSnap.voiceIntent.last.actionId}「${aiSnap.voiceIntent.last.text ?? ''}」` : ''}{aiSnap.voiceIntent?.lastDegraded?.reason ? ` · 最近降级 ${aiSnap.voiceIntent.lastDegraded.reason}` : ''}</p>
        <p class="note" role="status">ASR 候选仲裁：双引擎 {aiSnap.asrArbitrate?.dual ?? 0} · 快通 {aiSnap.asrArbitrate?.fastAccepted ?? 0} · SenseVoice 胜 {aiSnap.asrArbitrate?.sensevoiceWins ?? 0} · Nano 胜 {aiSnap.asrArbitrate?.nanoWins ?? 0} · 换台丢弃 {aiSnap.asrArbitrate?.staleDiscarded ?? 0} · 失败 {aiSnap.asrArbitrate?.failed ?? 0}{aiSnap.asrArbitrate?.last?.engine ? ` · 最近 ${aiSnap.asrArbitrate.last.engine}（${aiSnap.asrArbitrate.last.confidence ?? 0}）` : ''}</p>
      {/if}
      {#if aiErr}<p class="note errline" role="status">{aiErr}</p>{/if}
    </div>

    <div class="field" data-key="ai.usage">
      <span class="label" id="lbl-ai-usage">今日云端 AI 用量（只读）</span>
      {#if aiUsageUnsupported}
        <p class="relay-probe" role="status" aria-live="polite">
          <span class="v-pill warn">当前宿主不支持云端 AI 用量统计，按关闭处理</span>
        </p>
      {:else if aiUsageErr}
        <p class="relay-probe" role="status" aria-live="polite">
          <span class="v-pill err">用量读取失败</span>
          <button class="link-btn" onclick={() => void refreshAiUsage()}>重试</button>
        </p>
        <p class="note errline" role="status">{aiUsageErr}</p>
      {:else if aiUsage}
        <dl class="kv">
          <dt>今日请求</dt>
          <dd class="mono">
            <span>{aiUsage.requests ?? 0} / {aiUsage.cap ?? 100} 次</span>
            {#if (aiUsage.requests ?? 0) >= (aiUsage.cap ?? 100)}
              <span class="v-pill warn">今日已达上限 {aiUsage.cap ?? 100} 次</span>
            {/if}
          </dd>
          <dt>今日拦截</dt>
          <dd class="mono">{aiUsage.blocked ?? 0} 次</dd>
          <dt>统计口径</dt>
          <dd>本地自然日实际非回环外发请求次数；缓存命中、拒绝与失败不计；非金额/token，重启不重置。</dd>
          <dt>超限后</dt>
          <dd>停止新外发并自动降级本地，次日本地 00:00 恢复。</dd>
        </dl>
      {:else}
        <p class="relay-probe" role="status" aria-live="polite"><span class="v-pill">正在读取用量…</span></p>
      {/if}
    </div>
  </section>

  <!-- ── 插件 ─────────────────────────────────────────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-plugin">
    <header class="card-head">
      <h4 id="grp-plugin">插件</h4>
      <div class="card-actions">
        <button class="ghost" onclick={() => void downloadBackup()} disabled={!$bridgeStore.ready}>导出 config.json</button>
        <button class="ghost" onclick={() => fileInput?.click()} disabled={!$bridgeStore.ready}>导入 config.json</button>
        <button class="ghost" onclick={() => void scanPlugins()} disabled={!$bridgeStore.ready}>重新扫描</button>
        <input bind:this={fileInput} type="file" accept=".json,application/json" onchange={(e) => void pickBackup(e)} hidden />
      </div>
    </header>
    {#if $pluginError}<p class="err">{$pluginError}</p>{/if}
    {#if $pluginConfigError}<p class="err">{$pluginConfigError}</p>{/if}
    {#if remoteState}
      <p class="why remote" aria-live="polite">
        遥控：模式 {remoteState.mode} · 键表
        {#if remoteState.profiles.length > 0}
          {remoteState.profiles.map((p) => p.model || p.plugin).join('、')}
        {:else}
          无（只剩键盘快捷键与核心键表兜底）
        {/if}
        · 核心键表 {remoteState.keyboard ? '启用' : '已停用（遥控映射一并失效）'}
        {#if remoteState.pending}· 输入中 {remoteState.pending}{/if}
      </p>
    {/if}
    <ul class="plugins">
      {#each $pluginStore as p (p.id)}
        <li>
          <div class="prow">
            <span class="pname">{p.name}</span>
            {#if p.playDriver}
              <span class="pill driver" title="贡献 play_engine seam：停用后所有播放都会被程序拒绝">播放驱动</span>
            {/if}
            <code>{p.id}</code>
            {#if $pluginConfigs[p.id]}
              <span
                class="pill cfg"
                title={`${fmtBytes($pluginConfigs[p.id].bytes)} · 更新于 ${new Date($pluginConfigs[p.id].updatedAt).toLocaleString()}`}
              >已存配置 {fmtBytes($pluginConfigs[p.id].bytes)}</span>
              <button
                class="ghost"
                onclick={() => void clearPluginConfigOne(p)}
                disabled={!!pluginBusy || !$bridgeStore.ready}
                title="清空这个插件的已存配置（plugin_config_delete）"
              >清空</button>
            {/if}
            {#if p.configSchema && Object.keys(p.configSchema.properties ?? {}).length > 0}
              <button class="ghost" onclick={() => void toggleConfig(p)}>{expanded === p.id ? '收起' : '配置'}</button>
            {/if}
            <button
              class="switch"
              class:on={p.enabled}
              class:confirming={pluginConfirm === p.id}
              role="switch"
              aria-checked={p.enabled}
              aria-label={`${p.name} 启用状态`}
              aria-busy={pluginBusy === p.id}
              onclick={() => void togglePlugin(p)}
              disabled={!$bridgeStore.ready || !!pluginBusy}
              title={p.enabled
                ? (p.playDriver
                  ? (pluginConfirm === p.id
                    ? '再点一次确认停用播放驱动（停用后所有节目都将无法播放）'
                    : '点击停用播放驱动：停用后所有播放都会被拒绝，需再点一次确认')
                  : '点击停用：它的插槽贡献将不再下发给界面')
                : '点击启用'}
            ><i aria-hidden="true"></i>{p.enabled ? '启用' : '停用'}</button>
            {#if pluginConfirm === p.id}
              <span class="why warn" role="alert">「{p.name}」是当前播放驱动：再点一次确认停用（所有播放将被拒绝；可在本页重新启用恢复）</span>
            {/if}
          </div>

          {#if expanded === p.id && p.configSchema}
            <div class="editor">
              {#each Object.entries(p.configSchema.properties ?? {}) as [key, spec] (key)}
                <div class="editor-row">
                  <label for={`cfg-${p.id}-${key}`}>
                    {spec.title ?? key}
                    {#if (p.configSchema.required ?? []).includes(key)}<em>必填</em>{/if}
                    {#if spec.description}<small>{spec.description}</small>{/if}
                  </label>
                  {#if spec.type === 'boolean'}
                    <button
                      type="button"
                      class="switch"
                      role="switch"
                      aria-checked={!!draft[key]}
                      aria-label={`${spec.title ?? key} 的值`}
                      class:on={!!draft[key]}
                      onclick={() => setDraft(key, !draft[key])}
                    ><i aria-hidden="true"></i>{draft[key] ? '开' : '关'}</button>
                  {:else if spec.type === 'enum'}
                    <select
                      class="v-select"
                      id={`cfg-${p.id}-${key}`}
                      value={String(draft[key] ?? '')}
                      onchange={(e) => setDraft(key, e.currentTarget.value)}
                    >
                      {#if draft[key] === undefined || draft[key] === ''}<option value="">请选择</option>{/if}
                      {#each spec.enum ?? [] as opt (opt)}<option value={opt}>{opt}</option>{/each}
                    </select>
                  {:else if spec.type === 'number'}
                    <input
                      class="v-input"
                      id={`cfg-${p.id}-${key}`}
                      type="number"
                      min={spec.minimum}
                      max={spec.maximum}
                      value={draft[key] ?? ''}
                      oninput={(e) => setDraft(key, e.currentTarget.value === '' ? '' : Number(e.currentTarget.value))}
                    />
                  {:else if spec.type === 'array'}
                    <textarea
                      class="v-input area"
                      id={`cfg-${p.id}-${key}`}
                      rows="2"
                      value={Array.isArray(draft[key]) ? (draft[key] as unknown[]).join('\n') : ''}
                      oninput={(e) => setDraft(key, e.currentTarget.value.split('\n').filter((line) => line.trim() !== ''))}
                    ></textarea>
                  {:else}
                    <input
                      class="v-input"
                      id={`cfg-${p.id}-${key}`}
                      type="text"
                      value={String(draft[key] ?? '')}
                      oninput={(e) => setDraft(key, e.currentTarget.value)}
                    />
                  {/if}
                </div>
              {/each}
              <div class="editor-actions">
                <button class="ghost primary" onclick={() => void saveDraft(p)} disabled={draftBusy}>{draftBusy ? '保存中…' : '保存配置'}</button>
                <button class="ghost" onclick={() => { expanded = null; }}>取消</button>
                <span class="why">保存即整份覆盖；字段由插件 manifest 声明，宿主不猜含义。</span>
              </div>
            </div>
          {/if}
        </li>
      {:else}
        <li class="v-empty-inline">没有装载插件，或宿主尚未返回清单。</li>
      {/each}
    </ul>
    {#if $pluginStateStorage === 'ephemeral'}
      <p class="warn">启停本次不落盘：宿主没打开持久库，重启后回到默认（全部启用）。</p>
    {/if}
    {#if backupNote}<p class="note">{backupNote}</p>{/if}
    <details class="json">
      <summary>插件启停与配置口径</summary>
      <p class="note">
        启停改的是宿主进程级注册表里的启用集，并把停用名单落到 `app.plugins`（不是本地状态）——
        停用后它的插槽贡献不再下发，声明仍保留，重新启用即可恢复。
        有 config_schema 的插件点「配置」展开表单；「清空」不可撤销，卸载也会连配置一起删。
        config.json 导出的是全部插件配置（含原始时间），导入会整份覆盖同名插件——
        备份里当前未装载的插件默认拒绝，以防把垃圾配置写回库。
      </p>
    </details>
  </section>

  <!-- ── 存储与诊断 ───────────────────────────────────────── -->
  <section class="card" data-focus-group aria-labelledby="grp-storage">
    <header class="card-head">
      <h4 id="grp-storage">存储与诊断</h4>
      <div class="head-acts">
        <button class="ghost" onclick={() => void reconcileNow()}>重新对账</button>
      </div>
    </header>

    <p class="env-line" role="status">
      <span class="pill" class:off={$storageInfo.storage !== 'persistent'}>{storageText}</span>
      <span class="why">{$storageInfo.reason}</span>
    </p>
    <details class="json">
      <summary>环境与技术信息 · {$bridgeStore.platform || 'browser'} · v{$bridgeStore.version || __APP_VERSION__}</summary>
      <dl class="kv">
        <dt>设置落点</dt>
        <dd>
          <span class="pill" class:off={$storageInfo.storage !== 'persistent'}>{storageText}</span>
          <span class="why">{$storageInfo.reason}</span>
        </dd>
        <dt>数据目录</dt>
        <dd class="mono">{$storageInfo.path ?? '—'}</dd>
        <dt>平台</dt>
        <dd class="mono">{$bridgeStore.platform || 'browser'} · v{$bridgeStore.version || __APP_VERSION__}</dd>
        <dt>宿主</dt>
        <dd>{$bridgeStore.ready ? '已连接' : '未连接'}</dd>
        <dt>首帧来源</dt>
        <dd>
          <span class="pill" class:off={originText === '出厂默认'}>{originText}</span>
          <span class="why">{booted ? '壳已注入库里的设置' : '壳未注入（浏览器或旧壳）'}</span>
        </dd>
      </dl>
    </details>

    <div class="field row" data-key="privacy.logLevel">
      <div>
        <span class="label" id="lbl-log">日志级别</span>
        <p class="note">只影响本机日志详尽程度，不改变已写入的内容。</p>
      </div>
      <select
        aria-labelledby="lbl-log"
        value={$settings.privacy.logLevel}
        onchange={(e) => setSettings({ privacy: { logLevel: e.currentTarget.value as AppSettings['privacy']['logLevel'] } })}
      >
        {#each LOG_LEVELS as l (l.v)}
          <option value={l.v}>{l.label}</option>
        {/each}
      </select>
    </div>

    <div class="field row" data-key="privacy.telemetry">
      <div>
        <span class="label" id="lbl-tel">使用统计</span>
        <p class="note">默认关闭；开了也只记功能使用次数，不含片源与搜索词。</p>
      </div>
      <button
        class="switch focus-corner"
        role="switch"
        aria-checked={$settings.privacy.telemetry}
        aria-labelledby="lbl-tel"
        class:on={$settings.privacy.telemetry}
        onclick={() => setSettings({ privacy: { telemetry: !$settings.privacy.telemetry } })}
      ><i aria-hidden="true"></i>{$settings.privacy.telemetry ? '开' : '关'}</button>
    </div>

    <details class="json">
      <summary>当前设置（只读 JSON，反馈问题时贴这段）</summary>
      <pre>{JSON.stringify($settings, null, 2)}</pre>
    </details>
  </section>

  <div class="foot">
    <button class="danger focus-corner" onclick={resetAll} class:confirming={confirming}>
      {confirming ? '再点一次确认恢复全部' : '恢复全部默认'}
    </button>
    <p class="note">只重置各组设置；插件配置、播放记录、节目单数据都不动。</p>
  </div>
      </div>
    </div>
  </div>
</section>

<style>
  .settings { margin-top: 4px; max-width: 1018px; }
  /* 搜索过滤用属性切换可见性；.field.row 的 display:flex 优先级高于 UA 的 [hidden]，所以用 !important。
     属性名是运行时由 applyFilter 挂的，不是写在模板里，故走 :global。 */
  .settings :global([data-hide]) { display: none !important; }

  /* 左栏分组导航：桌面 176px 常驻目录（吸顶跟随滚动），内容列保持 820px 阅读宽度。 */
  .settings-layout {
    display: grid;
    grid-template-columns: 176px minmax(0, 1fr);
    gap: 4px 18px;
    align-items: start;
  }
  .settings-nav-wrap { position: sticky; top: 0; align-self: start; min-width: 0; }
  .settings-nav-toggle {
    display: none; align-items: center; gap: 6px; width: 100%;
    min-height: 32px; padding: 0 10px;
    border: 1px solid var(--btn-border); border-radius: 8px;
    background: var(--btn-bg); color: var(--text-1); font: inherit; font-size: var(--fs-12);
    cursor: pointer; text-align: left;
  }
  .settings-nav-toggle:hover { border-color: var(--accent); }
  .sn-caret { margin-left: auto; color: var(--text-2); font-size: var(--fs-11); }
  .settings-nav {
    display: flex; flex-direction: column; gap: 2px; padding: 8px;
    border: 1px solid var(--card-border); border-radius: 12px; background: var(--card-bg);
  }
  .sn-title {
    margin: 2px 8px 4px; color: var(--text-2);
    font-size: var(--fs-11); font-weight: 600; letter-spacing: .06em;
  }
  .sn-item {
    display: flex; align-items: center; gap: 8px; width: 100%; min-height: 32px; padding: 0 8px;
    border: 0; border-left: 2px solid transparent; border-radius: 7px;
    background: transparent; color: var(--text-2); font: inherit; font-size: var(--fs-12);
    text-align: left; cursor: pointer;
    transition: background-color 120ms var(--ease), color 120ms var(--ease), border-color 120ms var(--ease);
  }
  .sn-item:hover:not(:disabled) { background: var(--surface-1); color: var(--text-1); }
  .sn-item.on {
    background: var(--accent-soft); border-left-color: var(--accent);
    color: var(--text-1); font-weight: 600;
  }
  .sn-item:disabled { opacity: .45; cursor: not-allowed; }
  .sn-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sn-count {
    flex: none; margin-left: auto; min-width: 16px; padding: 0 4px; border-radius: 999px;
    background: var(--chip-bg); color: var(--text-2);
    font-size: var(--fs-11); line-height: 1.5; text-align: center; font-variant-numeric: tabular-nums;
  }
  .sn-item.on .sn-count { background: var(--surface-1); color: var(--text-1); }
  .settings-main { min-width: 0; max-width: 820px; }
  .settings-cards { min-width: 0; }
  @media (max-width: 1279px) {
    .settings-layout { grid-template-columns: minmax(0, 1fr); gap: 0; }
    .settings-nav-wrap { position: sticky; top: 0; z-index: 6; padding: 4px 0; background: var(--bg-app); }
    .settings-nav-toggle { display: inline-flex; }
    .settings-nav { display: none; margin-top: 6px; }
    .settings-nav.open { display: flex; }
    .settings-main { max-width: none; }
    .sn-item, .settings-nav-toggle { min-height: var(--ctl-h); }
    .sn-title { display: none; }
  }

  /* 页头减层：标题 + 一句摘要 + 说明气泡；技术口径集中放进轻量面板。 */
  .settings-head { position: relative; align-items: center; margin-bottom: 8px; }
  .settings .v-sub { margin: 4px 0 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.5; }
  .settings-help { flex: none; min-height: 32px; padding-inline: 12px; margin-left: auto; }
  .info-backdrop { position: fixed; inset: 0; z-index: 20; background: transparent; }
  .settings-info {
    position: absolute; right: 0; top: calc(100% + 8px); z-index: 21;
    width: min(420px, calc(100vw - 40px)); display: grid; gap: 14px; padding: 20px;
    border: 1px solid var(--card-border-strong); border-radius: 14px; background: var(--card-bg); color: var(--text-1);
  }
  .info-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .info-head > div { display: grid; gap: 3px; }
  .info-head strong { font-size: var(--fs-14); font-weight: 600; }
  .info-head span { font-size: var(--fs-11); color: var(--text-2); }
  .settings-info > p { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.65; }
  .settings-info dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 7px 12px; margin: 0; font-size: var(--fs-11); line-height: 1.55; }
  .settings-info dt { color: var(--text-2); }
  .settings-info dd { margin: 0; color: var(--text-1); }
  .help-x { flex: none; display: grid; place-items: center; width: 26px; height: 26px; padding: 0; border: 1px solid var(--btn-border); border-radius: 8px; background: var(--btn-bg); color: var(--text-2); cursor: pointer; }
  .info-acts { display: flex; justify-content: flex-end; }
  .bar-status { display: inline-flex; align-items: center; gap: 6px; margin-left: auto; flex-wrap: wrap; }
  .bar-status .v-pill { height: 24px; padding: 0 8px; }
  .env-line { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin: 8px 0 4px; }
  .settings details.json > .note { margin: 8px 0 2px; }

  .settings-bar { display: flex; align-items: center; gap: 8px 10px; flex-wrap: wrap; margin: 4px 0 10px; }
  .settings-bar .search-box { width: 240px; }
  /* 搜索框描边/底/焦点环走 shell 的 .v-field，这里只留尺寸。 */
  .search-box { height: 34px; width: 320px; max-width: 100%; }
  .search {
    flex: 1; min-width: 0;
  }
  .search::placeholder { color: var(--fg-2); opacity: .75; }
  /* 翻译试译 / AI 状态操作行：复用上面已有控件样式，不另起一套色板或字号。 */
  .probe-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .probe-row .search-box { flex: 1 1 260px; width: auto; }
  .online-rows { display: flex; flex-direction: column; gap: 8px; }
  .qclear {
    flex: none; display: grid; place-items: center; width: 18px; height: 18px; padding: 0; border: 0; border-radius: 50%;
    background: var(--chip-bg); color: var(--fg-2); font: inherit; font-size: var(--fs-12); line-height: 1; cursor: pointer;
  }
  .qclear:hover { background: var(--surface-3); color: var(--fg-1); }
  .hit { color: var(--fg-2); font-size: var(--fs-11); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  /* 选中：软底 + accent 边 + text-1 字（ghost 自带 1px 边，只改边色）。 */
  .ghost.on { border-color: var(--accent-edge); background: var(--accent-soft); color: var(--text-1); font-weight: 600; }
  /* 与出厂默认不同的字段：左侧强调竖条 + 标签后「已改」小标（属性由 applyFilter 运行时挂） */
  .settings :global(.field[data-chg]) { box-shadow: inset 3px 0 0 var(--accent); }
  .settings :global(.field[data-chg] .label::after) {
    content: '已改'; margin-left: 6px; padding: 0 6px; border-radius: 999px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-edge);
    color: var(--text-1);
    font-size: var(--fs-11); font-weight: 400;
  }
  .bar-acts { display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .bar-acts kbd, .ghost kbd {
    margin-left: 4px; padding: 0 4px; border: 1px solid currentColor; border-radius: 4px; opacity: .6;
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .op-note {
    margin: 0 0 10px; padding: 7px 10px; border-radius: 8px;
    background: var(--ok-soft); color: var(--ok-fg); font-size: var(--fs-11); line-height: 1.5;
  }
  .op-note.errline { background: var(--err-soft); color: var(--err-fg); }
  /* 导入二次确认条：复用 .v-banner 的 card 底 + 12px 行高，只补横排。 */
  .confirm-import { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .confirm-import span { flex: 1; min-width: 0; }

  .card-head { flex-wrap: wrap; }
  .head-acts { display: inline-flex; align-items: center; gap: 8px; }
  /* 计数徽标：形状/字号/语义走 shell 的 .v-tag.pill.num.warn，这里只留两种状态覆盖。 */
  .badge.zero { background: var(--chip-bg); color: var(--fg-2); }
  .badge.live { background: var(--ok-soft); color: var(--ok-fg); }

  .card {
    background: var(--card-bg);
    border: 1px solid var(--card-border);
    border-radius: 12px;
    padding: 14px var(--density-space-3) var(--density-space-3);
    margin-bottom: var(--density-space-2);
  }
  .card-head {
    display: flex; align-items: center; justify-content: space-between; gap: 12px;
    padding-bottom: 10px; margin-bottom: 4px; border-bottom: 1px solid var(--divider);
  }
  .card-head h4 { margin: 0; font-size: var(--fs-14); font-weight: 600; color: var(--fg-1); }

  .field { padding: var(--density-field-pad) 0; }
  .field + .field { border-top: 1px dotted var(--divider); }
  .field.row { display: flex; align-items: center; justify-content: space-between; gap: var(--density-space-3); }
  .label { display: block; font-size: var(--fs-12); color: var(--fg-1); margin-bottom: 7px; }
  .label em { color: var(--fg-2); font-style: normal; margin-left: 6px; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  /* 不设 max-width：卡片本身已限制在 820px，再叠一层 ch 上限会让末行只剩两个字。 */
  .note { margin: 6px 0 0; font-size: var(--fs-11); line-height: 1.6; color: var(--fg-2); }
  /* 中继探测结论单槽：高度固定，状态切换不把下方「音量」行推走。检测失败/未找到时
     只给一只可点的重试文字链，不再叠加第二段 note。 */
  .relay-probe {
    display: flex; align-items: center; gap: 8px; flex-wrap: wrap;
    min-height: 24px; margin: 6px 0 0;
  }
  .relay-probe .v-pill { height: 22px; padding: 0 8px; }
  .link-btn {
    padding: 0; border: 0; background: none; color: var(--accent);
    font: inherit; font-size: var(--fs-11); cursor: pointer;
    text-decoration: underline; text-underline-offset: 2px;
  }
  .link-btn:hover { color: var(--accent-hover, var(--accent)); }

  /* 选项组容器只负责换行布局；按钮本身的描边/底色/悬停/选中态走 shell 的 .v-chip。 */
  .seg { display: flex; gap: 6px; flex-wrap: wrap; }
  /* 选项里的括号提示（密度「32 / 112 / 16」等）：比主标签低一档，选中后仍可读。 */
  .v-chip em { color: var(--fg-2); font-style: normal; font-size: var(--fs-11); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  .v-chip.on em { color: var(--text-2); opacity: 1; }

  .switch {
    display: inline-flex; align-items: center; gap: 8px; min-height: var(--ctl-h); padding: 4px 12px 4px 6px;
    border: 1px solid var(--btn-border); border-radius: 999px; background: var(--btn-bg);
    color: var(--fg-2); font: inherit; font-size: var(--fs-12); cursor: pointer; flex: none;
  }
  /* 这里是填充不是描边：--card-border-strong 换成 rgba 描边层后会把旋钮变半透明，改用 text-3。 */
  .switch i { width: 18px; height: 18px; border-radius: 50%; background: var(--text-3); transition: background var(--dur-h) var(--ease); }
  .switch.on { border-color: var(--accent); color: var(--fg-1); }
  .switch.on i { background: var(--accent); }
  .switch.confirming { border-color: var(--warn-fg); color: var(--warn-fg); }
  .switch:disabled { opacity: .45; cursor: not-allowed; }

  input[type='range'] { width: 100%; max-width: 340px; height: 20px; margin: 0; accent-color: var(--accent); }

  /* 场景开关：两列网格，窄屏回落单列（与 .field.row 的 640px 断点一致）。 */
  .scene-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px 18px; }
  .scene-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; min-height: 36px; }
  .scene-name { font-size: var(--fs-12); color: var(--fg-1); }
  .scene-name em { font-style: normal; color: var(--fg-2); font-size: var(--fs-11); margin-left: 6px; }

  .quiet-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .quiet-sep { color: var(--fg-2); font-size: var(--fs-12); }
  /* 与 select 同理：原生时间控件必须显式声明 color-scheme，否则深色主题下白底白字。 */
  input[type='time'] {
    color-scheme: dark; border: 1px solid var(--btn-border); background: var(--btn-bg); color: var(--fg-1);
    border-radius: 8px; padding: 5px 8px; font: inherit; font-size: var(--fs-12); min-height: 32px;
  }
  :global([data-theme='C']) input[type='time'] { color-scheme: light; }

  .ghost {
    display: inline-flex; align-items: center; justify-content: center; gap: 5px;
    min-height: 30px; padding: 0 10px; border: 1px solid var(--btn-border); border-radius: 8px;
    background: transparent; color: var(--fg-2); font: inherit; font-size: var(--fs-12); cursor: pointer;
  }
  .ghost:hover:not(:disabled) { border-color: var(--accent); color: var(--fg-1); }
  .ghost:disabled { color: var(--disabled-text); cursor: not-allowed; }

  .card-actions { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }

  .plugins { list-style: none; margin: 0; padding: 0; }
  .plugins li { padding: 8px 0; font-size: var(--fs-12); color: var(--fg-2); border-bottom: 1px dotted var(--divider); }
  .plugins li:last-child { border-bottom: 0; }
  .plugins .prow { display: flex; align-items: center; gap: 8px 10px; flex-wrap: wrap; }
  /* 播放驱动停用的二次确认提示：整行折到开关下方，不把同行按钮挤走。 */
  .plugins .prow .why.warn { flex: 1 0 100%; margin: 0; }
  .plugins .pname { color: var(--fg-1); font-weight: 500; min-width: 120px; }
  .plugins code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--fg-2); flex: 1; min-width: 140px; overflow-wrap: anywhere; }
  /* 插件清单的空态一句话走 shell 的 .v-empty-inline。 */

  /* schema 表单：只占插件行下方的一块，不弹窗、不改路由 */
  .editor { margin: 6px 0 6px 12px; padding: 10px 12px; border: 1px solid var(--card-border); border-radius: 10px; background: var(--code-bg); }
  .editor-row { display: flex; align-items: center; gap: 12px; min-height: 36px; }
  .editor-row + .editor-row { border-top: 1px dotted var(--divider); }
  .editor-row label { width: 148px; flex: none; color: var(--fg-2); font-size: var(--fs-12); }
  .editor-row label em { color: var(--warn-fg); font-style: normal; margin-left: 5px; font-size: var(--fs-11); }
  .editor-row label small { display: block; color: var(--fg-2); font-size: var(--fs-11); }
  .editor-row input, .editor-row textarea, .editor-row select { flex: 1; min-width: 80px; }
  .editor-actions { display: flex; align-items: center; gap: 8px; margin-top: 10px; flex-wrap: wrap; }
  .editor-actions .why { color: var(--fg-2); font-size: var(--fs-11); }
  .ghost.primary { border-color: var(--accent); background: var(--accent); color: var(--text-on-accent); }
  .ghost.primary:hover:not(:disabled) { background: var(--accent-hover); border-color: var(--accent-hover); }

  .pill { font: var(--fs-11)/1.4 ui-monospace, SFMono-Regular, Menlo, monospace; padding: 2px 8px; border-radius: 999px; background: var(--ok-soft); color: var(--ok-fg); white-space: nowrap; }
  .pill.off { background: var(--warn-soft); color: var(--warn-fg); }
  /* 「已存配置」既不是成功也不是警告，用中性底色，避免和启停的绿/黄抢注意力 */
  .pill.cfg { background: var(--chip-bg); color: var(--fg-2); }
  /* 播放驱动用强调色描边——它比普通插件"重要一级"，停用会牵动整条播放链 */
  /* 描边通道保留，字退回 text-1（accent 作 11px 文字压 chip-bg 仅 4.22:1）。 */
  .pill.driver { background: var(--chip-bg); color: var(--text-1); border: 1px solid var(--accent-edge); }

  .kv { display: grid; grid-template-columns: 92px 1fr; gap: 8px 12px; margin: 8px 0 4px; font-size: var(--fs-12); }
  .kv dt { color: var(--fg-2); }
  .kv dd { margin: 0; color: var(--fg-1); display: flex; align-items: center; gap: 8px; flex-wrap: wrap; min-width: 0; }
  .kv .why { color: var(--fg-2); font-size: var(--fs-11); }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; word-break: break-all; }

  /* WebKitGTK 把 <select> 整个交给原生控件画：只改 background/color 会被忽略，
     结果是深色主题下白底下白字（真机截图上「日志级别」那一格看起来是空的）。
     `color-scheme` 是唯一能让原生控件跟着主题亮暗的开关，C 主题（白底）要显式回浅色。 */
  select { color-scheme: dark; border: 1px solid var(--btn-border); background: var(--btn-bg); color: var(--fg-1); border-radius: 8px; padding: 5px 8px; font: inherit; font-size: var(--fs-12); min-height: 32px; }
  :global([data-theme='C']) select { color-scheme: light; }
  /* 本文件另有几处未挂 .v-select 的原生下拉，焦点反馈与 .v-input 保持同一口径。 */
  select:hover { border-color: var(--card-border-strong); }
  select:focus { outline: none; border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }

  .json { margin-top: 10px; }
  .json summary { cursor: pointer; font-size: var(--fs-11); color: var(--fg-2); }
  .json pre { max-height: 220px; overflow: auto; background: var(--code-bg); color: var(--code-fg); border: 1px solid var(--card-border); border-radius: 8px; padding: 10px; font: var(--fs-11)/1.5 ui-monospace, SFMono-Regular, Menlo, monospace; }

  .foot { display: flex; align-items: center; gap: 14px; flex-wrap: wrap; padding: 4px 0 18px; }
  .foot .danger { border: 1px solid var(--err-fg); background: transparent; color: var(--err-fg); border-radius: 8px; padding: 7px 12px; font: inherit; font-size: var(--fs-12); cursor: pointer; min-height: 34px; }
  .foot .danger:hover, .foot .danger.confirming { background: var(--err-soft); }
  .err { color: var(--err-fg); font-size: var(--fs-11); }
  .warn { color: var(--warn-fg); font-size: var(--fs-11); margin: 6px 0 0; }

  @media (max-width: 640px) {
    .field.row { align-items: flex-start; flex-direction: column; gap: 8px; }
    .scene-grid { grid-template-columns: 1fr; }
    .editor-row { flex-direction: column; align-items: stretch; gap: 6px; padding: 6px 0; }
    .editor-row label { width: auto; }
  }
  /* 触控形态（≤1279 平板 / ≤767 手机）：说明关闭键、清空键、开关旋钮撑到 44/48 触控目标；桌面保持原尺寸。 */
  @media (max-width: 1279px) {
    .help-x { width: var(--ctl-h); height: var(--ctl-h); }
    .qclear { position: relative; }
    .qclear::after { content: ''; position: absolute; left: 50%; top: 50%; width: var(--ctl-h); height: var(--ctl-h); transform: translate(-50%, -50%); }
    .switch i { width: 22px; height: 22px; }
  }

  /* ── 视觉打磨层：卡片层次、搜索框与控件反馈 ── */
  .card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .card:hover { border-color: var(--card-border-strong); }
  /* 搜索框的 hover / 焦点环由 shell 的 .v-field 统一给出。 */
  .settings-info { box-shadow: 0 16px 40px rgba(0, 0, 0, .35); }
  :global([data-theme="C"]) .settings-info { box-shadow: 0 16px 40px rgba(11, 18, 32, .14); }
  .switch:hover:not(:disabled) { border-color: var(--accent-edge); }
  .ghost, .help-x {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease);
  }
  .ghost:hover:not(:disabled), .help-x:hover { background: var(--surface-2); }

  /* ── 视觉打磨层（二）：表单焦点、编辑器层次与开关反馈 ── */
  .editor {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .editor { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .switch {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .switch.on { box-shadow: 0 0 0 2px var(--accent-soft); }
  .qclear { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .badge { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .link-btn { transition: color 140ms var(--ease); }
  .json summary { transition: color 140ms var(--ease); }
  .json summary:hover { color: var(--accent); }
  .foot .danger { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .foot .danger:hover { box-shadow: 0 0 0 3px var(--err-soft); }
  .op-note { box-shadow: 0 1px 2px rgba(0, 0, 0, .12); }
  :global([data-theme="C"]) .op-note { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
</style>
