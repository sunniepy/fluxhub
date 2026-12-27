# 遥控器语音键 · 实键复测清单（2026-12-26，0.6.96 第 11 次重建）

> **2026-12-26 16:36 用户指示：物理遥控器实键复测取消**（不再做实手按压；本清单与下述自动化 13/13 记录保留作参考）。
>
> **2026-12-26 16:5x 补记**：用户实键观察（焦点在 FluxHub 按遥控语音键 → 弹 Windows 语音键入提示）已定位并根治——tao 登记的键盘 Raw Input 使前台时整条 `WH_KEYBOARD_LL` 钩子链被系统跳过；修复见 `docs/change-note-2026-12-25-0.6.96.md` §二十三，验证证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-hookfix/`（无 spy 钩子的外部 SendInput 修复前 0 事件 → 修复后收键走完整链路；旧三步自动化回归 13/13）。**实键复测仍按用户指示取消**，不再要求实手按压。
>
> 自动验证已通过：`windows-shell` 单测 `remote_keys` **11 passed / 0 failed**（含 `skips_only_own_injected_replays_not_remote_driver_win`）；
> 本版本未改 `remote_keys.rs` / `voice_osd.rs`。以下两步需在真机上按物理遥控器确认。

## 步骤

1. **FluxHub 前台**
   - 点一下 FluxHub 主窗任意位置，确保它在最前（标题栏高亮）。
   - 按住遥控器语音键约 1 秒，对着遥控器说一句话，松手。
   - 期望：
     - **不**弹出 Windows 微软语音输入面板（`TextInputHost.exe` 小窗）；
     - 屏幕**顶部居中**出现 FluxHub 的「正在聆听…」小胶囊（透明、不抢焦点）；
     - 松手后进入识别，结果回到 FluxHub（字幕/搜索/指令按当次场景）。
   - 日志判据：`%LOCALAPPDATA%\fluxhub\boot.log` 末尾应有
     `[remote-keys] voice_gesture mode=... heldMs=... repeats=... lwinToHMs=...`
     （`heldMs` 为按住时长；`mode` 为 tap/hold 分类）。

2. **其他软件前台（记事本 / 浏览器）**
   - 点记事本或浏览器让它到最前，同样按住遥控语音键说一句话。
   - 期望：
     - 正常弹出微软语音输入并输入文字（与你平时一致）；
     - FluxHub **不**出现顶部胶囊，`boot.log` 不新增 `voice_gesture` 行。

3. **切回 FluxHub 再按一次**：应回到第 1 步行为（只拦自己）。

## 自动化复刻序列结果（2026-12-26 12:41，0.6.96 第 12 次重建）

已用 `SendInput` 注入**驱动风格 Win+H**（抓包一致：`vk=0x5B scan=0x5B flags=0x10 extra=0x0` + `vk=0x48 scan=0x23` 长按 1s，同会话保活 LLK 钩子捕获）按上述三步顺序跑通：**13 / 13 PASS**，证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-recheck/`（`result.json` + `01-step1-listening.png` `02-step2-other-app.png` `03-step3-back-to-fluxhub.png` + `recheck.py`）。

- 步骤 1 / 3（FluxHub 前台）：均记 `[remote-keys] voice_gesture mode=hold heldMs≈1000 lwinToHMs=0`，`[asr] voice_start` → `voice_stop`，顶部居中 `FluxHub OSD` 胶囊可见（rect `538,28,998,168`），无微软语音输入浮窗。
- 步骤 2（其他软件前台）：`voice_gesture`/`voice_start` 均为 0、无 FluxHub 胶囊；右下角出现微软语音输入浮窗「正在聆听…」（区域暗像素比 0.000 → 0.632）。
- 说明：这是与遥控器驱动注入同形态的**复刻序列**，不等同于物理按压；物理遥控器实手确认仍待用户按本清单三步验证。

## 若不符合预期，请记录

- `boot.log` 最后 30 行（重点看有无 `[remote-keys]` 行、钩子是否报「前台切回本程序，已重挂键盘钩子」）；
- 是否出现微软语音面板、FluxHub 胶囊是否出现；
- 遥控器型号 / 连接方式（2.4G 接收器、蓝牙、驱动）。
