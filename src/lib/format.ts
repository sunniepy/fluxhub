/**
 * 跨组件共用的纯格式化 / 文件读取小工具（无 Svelte、无 store 依赖，可单测）：
 * - `readBase64`：WebView 里 File 拿不到真实路径，统一走 readAsDataURL 取 base64；
 * - `fmtClock`：本地墙钟 `HH:MM`（EPG 节目时间、时间轴刻度）；
 * - `fmtBytes`：字节数人话（B / KB / MB / GB）；
 * - `formatDuration`：毫秒时长 `mm:ss` / `h:mm:ss`（播放进度、续播、片库共用）；
 * - `stripHostPrefix`：剥掉宿主错误前缀（`epg_import:` / `source_refresh:` …），界面上只留原因。
 */

/** File → base64（去掉 `data:…;base64,` 前缀段）；读失败以 FileReader.error 拒绝。 */
export function readBase64(file: File): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result ?? '');
      const comma = url.indexOf(',');
      resolve(comma >= 0 ? url.slice(comma + 1) : '');
    };
    reader.onerror = () => reject(reader.error ?? new Error('读取文件失败'));
    reader.readAsDataURL(file);
  });
}

/** 本地墙钟 `HH:MM`（24 小时制，补零）。 */
export function fmtClock(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

/** 毫秒时长 → `mm:ss` / `h:mm:ss`；非正 / 非有限按 `00:00` 处理。 */
export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '00:00';
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, '0');
  const ss = String(s).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** 字节数人话：<1KB 取整 B、<1MB 1 位 KB、<1GB 1 位 MB、其余 2 位 GB；非正 / 非有限按 0 处理。 */
export function fmtBytes(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  if (n < 1024) return `${Math.round(n)} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** 剥掉宿主错误前缀（如 `epg_import:` / `source_refresh:`）并 trim；剥空时回退原文。 */
export function stripHostPrefix(error: unknown, prefix: RegExp): string {
  const raw = String((error as { message?: string } | null | undefined)?.message ?? error ?? '');
  return raw.replace(prefix, '').trim() || raw;
}

/** 导入校验：文件超过上限（向下取整 MiB 文案，与后端体积上限口径一致）。 */
export function fileTooLargeMessage(size: number, maxBytes: number): string {
  const mib = (n: number) => Math.floor(n / (1024 * 1024));
  return `文件 ${mib(size)} MiB，超过上限 ${mib(maxBytes)} MiB`;
}
