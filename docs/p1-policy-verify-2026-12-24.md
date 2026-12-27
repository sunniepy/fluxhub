# P1 自动播报策略（免打扰 / 场景 / 预设）真机验证报告（0.6.80）

日期：2026-12-24 ｜ 版本：FluxHub 0.6.80 ｜ 方式：WebView2 CDP 调宿主 `host_command`（Explorer 启动，PID 34336；启动加载复测 PID 34504）

## 结论

策略门禁、设置保存同步、启动加载持久策略与设置页控件全部真机通过（17/17 + UI 实测），未发现缺陷。

## 1. 策略门禁矩阵（`p1_policy_verify.py`）

| # | 输入策略 | 请求 | 期望 | 实测 |
| --- | --- | --- | --- | --- |
| 1 | 与默认相同（disabled/important/四场景开/免打扰关）重复下发 | — | `changed=false, pruned=0` | `changed:false, pruned:0` |
| 2 | 总开关关闭 | P1 scene=task | drop `announcements_disabled` | `accepted:false, drop, announcements_disabled` |
| 3 | 总开关关闭 | P0 scene=system | drop `announcements_disabled` | 同上 |
| 4 | 总开关关闭 | `announcement_test`（scene=test） | accepted speak（旁路） | `accepted:true, speak, reason:idle` |
| 5 | enabled + preset=important | P2 scene=task | drop `preset_filtered` | `accepted:false, preset_filtered` |
| 6 | enabled + preset=important | P1 scene=task | accepted speak | `accepted:true, speak, visualRequired:false` |
| 7 | enabled + preset=all + scenes.task=false | P1 scene=task | drop `scene_disabled` | `drop, scene_disabled` |
| 8 | 同上 | P2 scene=task | drop `scene_disabled` | `drop, scene_disabled` |
| 9 | 免打扰 22:00–07:00（本机 23:xx） | 状态 `config.quietHours` | active=true | `enabled:true, active:true` |
| 10 | 同上 | P1 scene=live | drop `quiet_hours` | `drop, quiet_hours` |
| 11 | 同上 | P2 scene=task | drop `quiet_hours` | `drop, quiet_hours` |
| 12 | 同上 | P0 scene=system | accepted speak + visualRequired=true | `accepted:true, speak, visualRequired:true` |
| 13 | `settings_set`（enabled=true, preset=severe, task=false, system=false, quiet enabled） | 无需其他命令读 `config` | enabled=true preset=severe scenes 同步 quiet active=true | 全部一致 |
| 14 | 同上 | P1 scene=live | drop `preset_filtered`（证明 severe 生效） | `drop, preset_filtered` |
| 15 | 写回初始设置快照 | `config` | 与初始一致 | disabled/important/场景全开/免打扰关 |
| 16 | 高 rev 写入配置后重启（PID 34504），不发设置命令 | 启动 `announcement_status.config` | 持久配置已加载 | `enabled:true, preset:all, task:false, quiet enabled+active` |
| 17 | 同上 | P1 scene=task | drop `scene_disabled` | `drop, scene_disabled` |

## 2. 设置页 UI 实测

- 打开设置页 → 语音播报卡片：四场景开关（任务/播放/直播/系统）与夜间免打扰（开关 + 22:00 至 07:00 时间输入）正常渲染；截图 `verify-0.6.80/080-scene-quiet.png`。
- 点击免打扰开关：`aria-checked` false→true，约 1.5 s 后状态 pill 显示「当前处于免打扰时段」，宿主 `announcement_status.config` 立即为 `quietHours.enabled=true, active=true`（走 `setSettings → settingsSync settings_set → main.rs apply_settings`，无额外命令）；截图 `080-quiet-active.png`。
- 再次点击关闭并还原，宿主 `config` 回到初始值。

## 3. 日志证据

`verify-0.6.80/boot-policy.txt` 包含：

```
[announce] action=Config enabled=false preset=important scenes=task:true,playback:true,live:true,system:true quietHours=true quietWindow=22:00-07:00 quietActive=true pruned=0
[announce] action=Enqueue requestId=p1-disabled-p1 ... priority=P1 scene=task ... reason=announcements_disabled
[announce] action=Enqueue requestId=p1-preset-p2 ... priority=P2 scene=task ... reason=preset_filtered
[announce] action=Enqueue requestId=p1-scene-task-p1 ... priority=P1 scene=task ... reason=scene_disabled
[announce] action=Enqueue requestId=p1-quiet-p1 ... priority=P1 scene=live ... reason=quiet_hours
[announce] action=Config enabled=true preset=severe scenes=task:false,playback:true,live:true,system:false quietHours=true quietWindow=22:00-07:00 quietActive=true pruned=0
...
===== fluxhub start pid=34504 =====
[announce] action=Config enabled=true preset=all scenes=task:false,playback:true,live:true,system:true quietHours=true quietWindow=22:00-07:00 quietActive=true pruned=0
[window] setup ready
[announce] action=Enqueue requestId=startup-task ... priority=P1 scene=task ... reason=scene_disabled
[announce] action=Config enabled=false preset=important scenes=task:true,playback:true,live:true,system:true quietHours=false quietWindow=22:00-07:00 quietActive=false pruned=0
```

## 4. 备注与观察

- 首次启动加载复测时，直接 `settings_set` 写入的配置 rev 与原设置相同，被前端 `settingsSync` 以较新的本地 rev 覆盖（设置同步的既定「谁新听谁」语义）；改以更高 rev 写入后，重启即表现为宿主启动加载 + 前端采纳一致，非产品缺陷。
- P0 在免打扰时段放行并 `visualRequired=true`，当前仅通过回包/日志暴露标记；视觉提示（OSD）的消费方随自动播报生产者接入。
- 真机验证中 3 次允许通过的短文本（P1 一次、P0 一次、试听一次）均即时 `tts_stop` 收尾，无残留临时文本/进程。
- 测试后已还原用户原始设置（快照见 `E:\AI\.workbuddy\tmp\speaker-verify\settings-orig-0.6.80.json`），移除调试环境变量并正常重启。
