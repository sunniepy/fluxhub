# 双语翻译插件（com.acme.translate）链路验证 · 2026-12-19

环境：FluxHub 0.6.51（windows-tauri），用户级安装；本机 llama-server（PID 37944）监听 `127.0.0.1:8080`，
模型 `D:\llama.cpp\models\Qwen3-4B-Instruct-2507-Q5_K_M.gguf`；前端在线引擎走后端翻译配置。

## 1. 本机配置核对（只读副本快照 fluxhub.db）

`plugin_config` 中 `com.acme.translate`：

```json
{
  "provider": "openai",
  "endpoint": "http://127.0.0.1:8080/v1/chat/completions",
  "api_key": "local",
  "model": "Qwen3-4B-Instruct-2507",
  "allow_private": true
}
```

- `updated_at = 1797672726451`；`kv(app.plugins,disabled)` 无该插件记录 → 默认启用。
- 插件版本：市场卡片「已装 · v0.6.0」，开关开，标签「已存配置 157 B」，`build/fxp/com.acme.translate.fxp` 与内置清单同源。

## 2. 服务与端点直测

| 检查 | 结果 |
|---|---|
| `GET http://127.0.0.1:8080/health` | HTTP 200（3.8 ms） |
| `GET /v1/models` | 返回 `Qwen3-4B-Instruct-2507-Q5_K_M.gguf` |
| 单句（壳同款 system/user 体） | 「The quick brown fox jumps over the lazy dog.」→「快速的棕色狐狸跳过懒狗。」4171 ms（首次冷启动） |
| 批量 JSON 数组（4 条） | `["hello","world","play","mystery phrase"]` → `["你好", "世界", "玩耍", "谜语"]` 330 ms |

## 3. 真机界面验证（FluxHub 0.6.51，窗口 251,53–1669,975）

| # | 操作 | 结果 | 证据 |
|---|---|---|---|
| 1 | 插件市场首页 | 「双语翻译」卡片：已装 v0.6.0 · 已存配置 157 B · 开关开 | `docs/ui-audit-0.6.41/verify-0.6.51/translate-1-market-card.png` |
| 2 | 卡片「配置」→ 详情抽屉 | 表单回显：API 密钥 `local`、接口地址 `http://127.0.0.1:8080/v1/chat/completions`、模型 `Qwen3-4B-Instruct-2507`、在线翻译服务 `openai`、允许本机/内网端点 开 | `translate-2-config-form.png` |
| 3 | 双语字幕页（内置 demo.srt） | 已解析 4 句 · 译出 4 · 仅原文 0；`mystery phrase` → 「谜语」（离线词典不含此句，由在线引擎译出）；降级链 `com.acme.translate.local → com.acme.translate.cloud` | `translate-3-subtitle-demo.png` |
| 4 | 阅读器「翻译选中 hello」 | AI 卡显示「选中 hello / 你好」；日志 `online hit provider=openai chars=2 elapsedMs=103`（在线优先命中） | `translate-4-reader-selection.png` |
| 5 | 双语字幕页「导入字幕」粘贴 4 句真实英文 SRT → 「解析并翻译」 | 已解析 4 句 · 译出 4 · 仅原文 0（import.srt）；画面双语 pill 与字幕轨均显示中文长句译文；日志 `subtitle online translated=4/4 elapsedMs=1066` | `translate-5-srt-online.png` |

### 第 5 步导入的 SRT 与译文

| 原文 | 译文（界面回显） |
|---|---|
| The city lights flicker like distant stars over the harbor. | 城市的灯光在港口上方闪烁，如同遥远的星辰。 |
| Nobody expected the old lighthouse to work again. | 没人想到那座古老的灯塔会再次运作。 |
| But tonight, its beam cut through the fog and guided us home. | 但今晚，它的光芒穿透了浓雾，指引我…（轨内截断） |
| Thank you for never giving up on me. | 谢谢你从未放弃过我。 |

## 4. boot.log 关键日志（本次）

```
[translate] subtitle online translated=4/4 elapsedMs=200      # demo.srt（含 mystery phrase）
[translate] online hit provider=openai chars=2 elapsedMs=103   # 阅读器划词 hello→你好
[translate] online hit provider=openai chars=12 elapsedMs=322  # live 测试：单句
[translate] subtitle online translated=4/4 elapsedMs=1066      # 导入的真实 SRT（4 句长句）
```

## 5. 生产代码路径测试（windows-shell）

`cargo test --bin fluxhub --offline translate_remote_live_local_llama -- --ignored --nocapture`：

```
[translate] online hit provider=openai chars=12 elapsedMs=322
test translate_online::tests::translate_remote_live_local_llama ... ok
test result: ok. 1 passed; 0 failed; 1 ignored; 70 filtered out; finished in 0.56s
```

走生产 WinHTTP `post_json`：单句断言含「狐」；批量 3 条断言长度相等且非空。通过。

## 6. 结论

- 配置、启用状态、市场配置表单回显、字幕整份在线翻译（本地 → 云端降级链）、阅读器划词在线翻译、生产 WinHTTP 路径全部验证通过，链路可用。
- 离线词典仍作兜底：在线未配置/失败/响应异常时回落本地链，未在本次实测中断网降级场景（已由单测覆盖）。

## 7. 未复核项（如实记录）

- 市场配置表单「保存配置」按钮的写入回包（本次未点保存，配置值未改动）。
- 阅读器「试一个翻不出的」按钮的降级展示（该次点击未触达按钮，界面未变化）。
- 断网/停 llama-server 时的降级回落（仅单测覆盖，未在真机断开验证）。
