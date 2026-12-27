import type {
  HitRegion,
  HitRegionsResult,
  HostBridge,
  HostOpResult,
  HostResponse,
  NativeEvent,
  Platform,
} from './types';

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

interface WebKitHandlers {
  postMessage(message: string): void;
}

declare global {
  interface Window {
    webkit?: { messageHandlers?: Record<string, WebKitHandlers> };
    __FLUXHUB_RESPOND__?: (response: HostResponse) => void;
    __FLUXHUB_EVENT__?: (event: NativeEvent) => void;
  }
}

export class WebKitBridge implements HostBridge {
  readonly platform = 'linux-webkit' as const;
  private seq = 0;
  private pending = new Map<string, { resolve: (value: unknown) => void; reject: (reason: Error) => void }>();
  private events = new Set<(event: NativeEvent) => void>();

  constructor() {
    window.__FLUXHUB_RESPOND__ = (response) => {
      const item = this.pending.get(response.id);
      if (!item) return;
      this.pending.delete(response.id);
      if (response.ok) item.resolve(response.result);
      else item.reject(new Error(response.error || 'host command failed'));
    };
    window.__FLUXHUB_EVENT__ = (event) => this.events.forEach((callback) => callback(event));
  }

  async ready() {
    return { version: __APP_VERSION__, platform: this.platform };
  }

  onHoleRect(callback: (rect: { x: number; y: number; width: number; height: number }) => void): () => void {
    const listener = (event: Event) => callback((event as CustomEvent).detail);
    window.addEventListener('fluxhub-hole', listener);
    return () => window.removeEventListener('fluxhub-hole', listener);
  }

  async setHitRegions(regions: HitRegion[]): Promise<HitRegionsResult> {
    return this.sendCommand<HitRegionsResult>('set_hit_regions', { regions });
  }

  sendCommand<T = unknown>(name: string, args: Record<string, unknown> = {}): Promise<T> {
    const id = `web-${++this.seq}`;
    const handler = window.webkit?.messageHandlers?.fluxhub;
    if (!handler) return Promise.reject(new Error('native bridge unavailable'));
    return new Promise<T>((resolve, reject) => {
      this.pending.set(id, { resolve: (value) => resolve(value as T), reject });
      handler.postMessage(JSON.stringify({ id, name, args }));
    });
  }

  onNativeEvent(callback: (event: NativeEvent) => void): () => void {
    this.events.add(callback);
    return () => this.events.delete(callback);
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

export function detectWebKit(): Platform | null {
  return window.webkit?.messageHandlers?.fluxhub ? 'linux-webkit' : null;
}
