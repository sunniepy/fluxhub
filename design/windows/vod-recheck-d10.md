# 点播 · D10 路由断言实跑报告（v0.5 依据）

> 对象：`design/windows/vod.md` v0.3/v0.4 的 §5.2 R1「D10 路由断言」规格（7 条 `source_vod_*` 落在 `windows-shell/src/main.rs` 单测 `source_vod_commands_are_routed`）。
> 触发：用户 2026-12-25「D10 那 7 条命令先跑一遍，看断言通不通」→「继续优化，选最佳、最稳」。
> 方法：在 0.6.92 的 `windows-shell/src/main.rs` 上**临时**插入 7 条桩路由 + 断言单测，实跑 `cargo test --offline --bin fluxhub source_vod_commands_are_routed`，再做反向/稳健性用例；结论回写 `vod.md` v0.5。**验证后桩臂与断言已全部还原**，仓库仍是 0.6.92 基线（`main.rs` SHA-256 `7A76B67627EC1112CA7911CDCDB4E0210A955D0E16B35094B993E3A05B6045FB`，与改动前一致；`grep -c source_vod_ src/main.rs` = 0）。
> 工具链：`RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu` + `PATH` 加 `/c/msys64/mingw64/bin`，`cargo test --offline`。参考补丁：`.workbuddy/tmp/vod-d10/d10-probe.patch`（87 行，对 `windows-shell/src/main.rs`）。

## 1. 结论

**断言可行、不是空洞断言**，但 v0.3/v0.4 写的规格照抄会踩三个坑，均已修掉并实跑验证：

| # | 缺陷（v0.4 规格） | 实测现象 | v0.5 修法 |
| --- | --- | --- | --- |
| 1 | **自引用锚点**：`include_str!("main.rs")` 后直接 `rfind("match name.as_str() {")` | 测试源码自身含该锚点字符串且位于文件末尾 → `rfind` 命中测试自己，`_ => Err(format!("unknown command: {name}"))` 在测试文本里找不到 → 假红 `unknown-command arm not found`（`main.rs:860`） | 先 `rfind("#[cfg(test)]")` 截断正文，再在正文里 `rfind` 锚点 |
| 2 | **字面量计数**：`region.matches("\"source_vod_").count() === 7` | 臂体里只要出现以 `"source_vod_` 开头的字符串字面量（错误文案/日志标签），计数变 8 → 假红（POS-2 复现） | 改为**按行取臂名**：行首为 `"source_vod_` 的行取第 1 对引号间文本，排序后与 7 条常量名单逐项相等；再补两条锚点唯一性断言 |
| 3 | **测试目标名**：`cargo test --lib source_vod_commands_are_routed` | `windows-shell` 只有 bin 目标 `fluxhub`（`Cargo.toml:37-39`），`--lib` 直接报 `error: no library targets found in package fluxhub-windows` | 改 `cargo test --offline --bin fluxhub source_vod_commands_are_routed`；§7 P2b、§8 #5 同步 |

## 2. 实跑记录（按时间顺序）

**① 首轮（照 v0.4 规格写，全文 rfind）**

```
test tests::source_vod_commands_are_routed ... FAILED
thread '...' panicked at src\main.rs:860:14:
unknown-command arm not found
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 346 filtered out
```

**② 加 `#[cfg(test)]` 截断后**

```
test tests::source_vod_commands_are_routed ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 346 filtered out
```

**③ 加固版（按行取臂名 + 锚点唯一性）正向**

```
test tests::source_vod_commands_are_routed ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 346 filtered out
```

**④ 反向与稳健性（每次改完即还原再跑下一例）**

| 用例 | 改动 | 结果 |
| --- | --- | --- |
| NEG-1 漏路由 | 删掉 `"source_vod_resolve" => …` 臂 | **FAILED** `routing arms must be exactly the 7 registered source_vod_* commands, once each`（`main.rs:891`） |
| NEG-2 未登记命令 | 路由区多一条 `"source_vod_extra" => …` | **FAILED** 同上（`main.rs:893`） |
| NEG-3 重复臂 | 把 `"source_vod_probe" =>` 改成第二条 `"source_vod_discover" =>` | **FAILED** 同上（`main.rs:893`） |
| POS-2 臂体含同名开头字面量 | discover 臂体改成 `format!("{name}: source_vod_x unavailable")` | **ok**（加固版忽略臂体字面量；按 v0.4「数 `"source_vod_` 共 7 次」会数到 8 假红） |

补充：v0.4 第 2 条「逐名断言 `"<cmd>" =>` 恰好 1 次」在 POS-2 下不误报（臂体字面量不含 `"<cmd>" =>`），但抓不到「臂名拼错成未登记名字」（拼错名字时 7 个 `"<cmd>" =>` 里就少一个 → 仍红，实际也能抓）；加固版把它并为「排序后逐项相等」，漏写 / 拼错 / 重复 / 多出四类都落在同一条断言上。

**⑤ 还原校验**

```
$ cp /tmp/main.rs.orig src/main.rs && sha256sum src/main.rs
7A76B67627EC1112CA7911CDCDB4E0210A955D0E16B35094B993E3A05B6045FB   （= 改动前）
$ cargo test --offline --bin fluxhub only_cloud_switch_flip
test tests::only_cloud_switch_flip_refreshes_online_cfg ... ok   （1 passed）
$ grep -c source_vod_ src/main.rs
0
```

## 3. 定稿规格（P2b 直接粘贴；已实跑）

放在 `windows-shell/src/main.rs` 末尾 `#[cfg(test)] mod tests { … }` 内（同文件已有 2 个测试，新增第 3 个）：

```rust
    /// D10 闸门：7 条壳侧 `source_vod_*` 命令必须落在路由 match 内，且不进共享表。
    #[test]
    fn source_vod_commands_are_routed() {
        use super::host_api;
        const CMDS: [&str; 7] = [
            "source_vod_discover",
            "source_vod_probe",
            "source_vod_commit",
            "source_vod_list",
            "source_vod_search",
            "source_vod_detail",
            "source_vod_resolve",
        ];
        let src = include_str!("main.rs");
        // 断言源码自身也含锚点字符串：先在测试模块之前截断，再在正文里取最后一个路由 match。
        let body_end = src.rfind("#[cfg(test)]").expect("cfg(test) module not found");
        let body = &src[..body_end];
        let start = body
            .rfind("match name.as_str() {")
            .expect("routing match not found");
        let tail = &body[start..];
        let end = tail
            .find("_ => Err(format!(\"unknown command: {name}\"))")
            .expect("unknown-command arm not found");
        let region = &tail[..end];
        // 起点必须是路由 match 本身，而不是前面 translate 热刷新那个同名 match。
        assert_eq!(
            region.matches("match name.as_str()").count(),
            1,
            "anchor match must be the router"
        );
        assert_eq!(
            body.matches("\"unknown command:").count(),
            1,
            "exactly one unknown-command arm expected"
        );
        // 按行取臂名：只看行首就是命令名的那一行，臂体里的字符串字面量不参与计数。
        let mut got: Vec<&str> = region
            .lines()
            .filter_map(|l| {
                let t = l.trim();
                if t.starts_with("\"source_vod_") {
                    assert!(t.contains("=>"), "arm line without =>: {t}");
                    t.split('"').nth(1)
                } else {
                    None
                }
            })
            .collect();
        got.sort_unstable();
        let mut want = CMDS.to_vec();
        want.sort_unstable();
        assert_eq!(
            got, want,
            "routing arms must be exactly the 7 registered source_vod_* commands, once each"
        );
        for cmd in CMDS {
            assert!(
                !host_api::SHARED_COMMANDS.contains(&cmd),
                "{cmd} must stay shell-side (not in SHARED_COMMANDS)"
            );
        }
    }
```

约定（写真实臂时遵守，否则断言会以 `arm line without =>` 报错提醒）：

- 每条臂**单行**、行首（trim 后）就是 `"source_vod_xxx" =>`，不要把 `=>` 换行；
- 臂体里可以出现 `source_vod::…` 模块路径或别的字符串（不影响计数）；但若要写 `"source_vod_xxx"` 这种**带引号的命令名字面量**且独占一行开头，就别放在路由区里；
- 实测用的桩臂是 `"source_vod_discover" => Err(format!("{name}: shell stub")),` ×7（上表 7 个名字），P2b 替换为真实 `net_transport::…` 调用即可，断言不用改。

## 4. 对设计的回写

- `design/windows/vod.md` **v0.5**：§5.2 R1 由五条改为六条（截断 → 路由区 → 锚点唯一性 → 按行取臂名排序比对 → 不在 `SHARED_COMMANDS` → 运行方式 `--bin fluxhub`）；§7 P2b 退出条件、§8 #5 同步去掉 `--lib`；§11 加 v0.5 变更行；标题与状态改为「v0.5 定稿（D10 路由断言实测加固）」。
- 其余决策（D1′–D10）与正文口径均不变。

## 5. 边界与未做

- 本轮**未**实现任何 `source_vod_*` 真实逻辑（联网/解析/配置校验都属 P2b）；桩臂验证后已还原，未留任何未发布代码在树里。
- 断言只锁「命令名 → 分支」接线；路由进去以后真调 `net_transport` 的行为，仍由 P2b 命令级单测与真机用例覆盖（设计不变）。
- 未跑 `windows-shell` 全量单测（本轮改动只有临时测试与桩臂，且已还原）；还原后仅复跑同文件既有单测 1 条确认基线可编译可过。
