import type { HitRegion, HitRegionsResult, HostBridge, HostOpResult, NativeEvent } from './types';

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 后端 `windows-shell/src/main.rs` 的 NATIVE_EVENT，必须逐字一致。 */
export const NATIVE_EVENT = 'fluxhub://native-event';

interface TauriEventEnvelope {
  event: string;
  id: number;
  payload: NativeEvent;
}

interface TauriInternals {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  transformCallback(callback: (event: TauriEventEnvelope) => void): string;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI_EVENT_PLUGIN_INTERNALS__?: {
      unregisterListener: (event: string, eventId: number) => void;
    };
    __TAURI_EVENT_LISTENERS__?: Record<string, boolean>;
  }
}

export class TauriBridge implements HostBridge {
  readonly platform = 'windows-tauri' as const;
  private listeners = new Set<(event: NativeEvent) => void>();
  private detach: (() => void) | null = null;
  /** 批 2.5 / D1：只接受非递减代次，换台后的在途旧事件直接丢弃。 */
  private lastGen = 0;

  async ready() {
    const info = await window.__TAURI_INTERNALS__!.invoke<{ version: string }>('host_info');
    return { version: info.version, platform: this.platform };
  }

  onHoleRect(callback: (rect: { x: number; y: number; width: number; height: number }) => void): () => void {
    const listener = (event: Event) => callback((event as CustomEvent).detail);
    window.addEventListener('fluxhub-hole', listener);
    return () => window.removeEventListener('fluxhub-hole', listener);
  }

  async setHitRegions(regions: HitRegion[]): Promise<HitRegionsResult> {
    return window.__TAURI_INTERNALS__!.invoke<HitRegionsResult>('set_hit_regions', { regions });
  }

  async sendCommand<T = unknown>(name: string, args: Record<string, unknown> = {}): Promise<T> {
    return window.__TAURI_INTERNALS__!.invoke<T>('host_command', { name, args });
  }

  /**
   * 真实 Tauri 事件订阅。旧实现只监听 `fluxhub-event` 这个 CustomEvent，
   * 而壳侧从来没有派发者——UI 上的 `onNativeEvent` 等于空转。
   *
   * 这里直接走 Tauri 2 的 `plugin:event|listen`（`@tauri-apps/api/event` 的
   * `listen()` 内部就是这条命令），避免为一个命令新增前端依赖。
   */
  private attachNative(): () => void {
    const internals = window.__TAURI_INTERNALS__;
    if (!internals) return () => {};

    const handler = internals.transformCallback((envelope) => {
      if (!envelope || envelope.event !== NATIVE_EVENT) return;
      const event = envelope.payload;
      if (!event || typeof event.topic !== 'string' || !event.payload) return;
      if (typeof event.gen === 'number') {
        if (event.gen < this.lastGen) return;
        this.lastGen = event.gen;
      }
      this.listeners.forEach((callback) => callback(event));
    });

    let eventId: number | null = null;
    let disposed = false;
    const unlisten = (id: number) => {
      const registry = window.__TAURI_EVENT_LISTENERS__;
      if (registry) delete registry[NATIVE_EVENT];
      window.__TAURI_EVENT_PLUGIN_INTERNALS__?.unregisterListener(NATIVE_EVENT, id);
      void internals
        .invoke('plugin:event|unlisten', { event: NATIVE_EVENT, eventId: id })
        .catch(() => {});
    };

    void internals
      .invoke<number>('plugin:event|listen', {
        event: NATIVE_EVENT,
        target: { kind: 'Any' },
        handler,
      })
      .then((id) => {
        if (disposed) {
          unlisten(id);
          return;
        }
        eventId = id;
        window.__TAURI_EVENT_LISTENERS__ = {
          ...(window.__TAURI_EVENT_LISTENERS__ ?? {}),
          [NATIVE_EVENT]: true,
        };
      })
      .catch((error) => {
        // 权限或运行时缺失时不要静默：这正是 capability 漏配时的表现。
        console.warn('[tauri] native event listen failed', error);
      });

    return () => {
      disposed = true;
      if (eventId !== null) unlisten(eventId);
    };
  }

  onNativeEvent(callback: (event: NativeEvent) => void): () => void {
    this.listeners.add(callback);
    this.detach ??= this.attachNative();
    return () => {
      this.listeners.delete(callback);
      if (this.listeners.size === 0) {
        this.detach?.();
        this.detach = null;
      }
    };
  }

  /**
   * 订阅建立后由前端主动触发一次真实后端事件。
   * 失败就让调用方看到（一般是 capability 漏配 `native_event_probe`），
   * 不在这里吞掉错误伪装成"桥已通"。
   */
  async probeNativeEvents() {
    await window.__TAURI_INTERNALS__!.invoke('native_event_probe');
  }

  private async hostOp(name: string, args: Record<string, unknown>): Promise<HostOpResult> {
    try {
      const result = await this.sendCommand<HostOpResult>(name, args);
      return { ...result, ok: result?.ok === true };
    } catch (error) {
      return { ok: false, error: errorText(error) };
    }
  }

  async nativeMenu(kind: string): Promise<HostOpResult> {
    return this.hostOp('native_menu', { kind });
  }

  async setSubtitle(index: number): Promise<HostOpResult> {
    return this.hostOp('set_subtitle', { index });
  }
}
