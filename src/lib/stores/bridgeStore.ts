import { writable } from 'svelte/store';
import { bridge } from '../bridge';

export interface BridgeState {
  ready: boolean;
  platform: string;
  version: string;
  error: string;
}

export const bridgeStore = writable<BridgeState>({ ready: false, platform: bridge.platform, version: '', error: '' });

export async function initBridge() {
  try {
    const info = await bridge.ready();
    bridgeStore.set({ ready: true, platform: info.platform, version: info.version, error: '' });
  } catch (error) {
    bridgeStore.set({ ready: false, platform: bridge.platform, version: '', error: String(error) });
  }
}
