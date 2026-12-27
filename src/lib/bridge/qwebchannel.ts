import type { HitRegion, HitRegionsResult, HoleRect, HostBridge, HostOpResult, NativeEvent } from './types';

interface QtObject {
  ready(callback: (value: { version: string }) => void): void;
  setHitRegions(regions: unknown[], callback: (value: HitRegionsResult) => void): void;
  sendCommand(name: string, args: Record<string, unknown>, callback: (value: unknown) => void): void;
  nativeMenu(kind: string, callback: (value: HostOpResult) => void): void;
  setSubtitle(index: number, callback: (value: HostOpResult) => void): void;
  holeRect?: { connect(callback: (rect: HoleRect) => void): void; disconnect(callback: (rect: HoleRect) => void): void };
  nativeEvent?: { connect(callback: (event: NativeEvent) => void): void; disconnect(callback: (event: NativeEvent) => void): void };
}

interface QtChannel {
  objects: Record<string, QtObject>;
}

declare global {
  interface Window {
    qt?: { webChannelTransport?: unknown };
    QWebChannel?: new (transport: unknown, callback: (channel: QtChannel) => void) => void;
  }
}

export class QtBridge implements HostBridge {
  readonly platform = 'linux-qt' as const;
  private host?: QtObject;

  private async channel(): Promise<QtObject> {
    if (this.host) return this.host;
    return new Promise((resolve, reject) => {
      if (!window.QWebChannel || !window.qt?.webChannelTransport) return reject(new Error('QWebChannel unavailable'));
      new window.QWebChannel(window.qt.webChannelTransport, (channel) => {
        this.host = channel.objects.hostBridge;
        this.host ? resolve(this.host) : reject(new Error('hostBridge object missing'));
      });
    });
  }

  async ready() {
    const host = await this.channel();
    const info = await new Promise<{ version: string }>((resolve) => host.ready(resolve));
    return { version: info.version, platform: this.platform };
  }

  onHoleRect(callback: (rect: HoleRect) => void): () => void {
    const wrapped = (rect: HoleRect) => callback(rect);
    void this.channel().then((host) => host.holeRect?.connect(wrapped));
    return () => void this.channel().then((host) => host.holeRect?.disconnect(wrapped));
  }

  async setHitRegions(regions: HitRegion[]): Promise<HitRegionsResult> {
    const host = await this.channel();
    return new Promise<HitRegionsResult>((resolve) => host.setHitRegions(regions, resolve));
  }

  async sendCommand<T = unknown>(name: string, args: Record<string, unknown> = {}): Promise<T> {
    const host = await this.channel();
    return new Promise<T>((resolve) => host.sendCommand(name, args, (value) => resolve(value as T)));
  }

  onNativeEvent(callback: (event: NativeEvent) => void): () => void {
    void this.channel().then((host) => host.nativeEvent?.connect(callback));
    return () => void this.channel().then((host) => host.nativeEvent?.disconnect(callback));
  }

  async nativeMenu(kind: string): Promise<HostOpResult> {
    const host = await this.channel();
    return new Promise<HostOpResult>((resolve) => host.nativeMenu(kind, resolve));
  }

  async setSubtitle(index: number): Promise<HostOpResult> {
    const host = await this.channel();
    return new Promise<HostOpResult>((resolve) => host.setSubtitle(index, resolve));
  }
}
