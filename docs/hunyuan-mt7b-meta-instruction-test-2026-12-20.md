# Hunyuan-MT-7B 元指令实测报告（解禁前置第 2 条）

- 日期：2026-12-20 22:40–22:52
- 对象：`tencent/Hunyuan-MT-7B`（硅基流动，本机 `com.acme.translate` 现有配置：endpoint `https://api.siliconflow.cn/v1/chat/completions`、temperature 0）
- 依据：`docs/bilingual-scenario-design-2026-12-19.md` §11「电影 / VOD 解禁条件」第 2 条——先用 5 句样本跑「反思」验证它能否执行元指令（而非重述译文）；能 → 按三步出详细设计，不能 → 降级两步或维持单遍 + 机检告警。
- 脚本与原始输出（不含 Key）：`.workbuddy/tmp/meta_instr_test.py`、`meta_e3_retest.py`、`meta_v2_test.py`、`meta_v3_test.py` → `.workbuddy/tmp/meta-instruction-test/*.json`

## 1. 样本（5 句，字幕典型难点：漏译陷阱 / 习语 / 语气 / 信息密度 / 增译）

| ID | 英文原文 | 考点 |
|----|----------|------|
| S1 | The jury found him not guilty of fraud after a three-week trial. | 法律术语 + 时间状语（易漏） |
| S2 | She's been running on fumes since her night shift, so let her grab some shut-eye. | 习语 `running on fumes` / `shut-eye` + 口语语气 |
| S3 | I'm not saying you're wrong. I'm saying you're not listening. | 平行结构 + 语气（not listening ≠ 不听话） |
| S4 | The train will depart from Platform 9 at 9:07, and passengers for Millbrook must change at Oxley. | 信息密集（站台/时刻/换乘站） |
| S5 | Keep your hands where I can see them and step away from the vehicle, nice and slow. | 命令语气 + `nice and slow`（= 慢慢地，非"乖一点"） |

## 2. E1 自反思三步闭环（生产直译 prompt → 反思 JSON → 润色）

直译：与生产 `translate_online.rs` 同款 system prompt（"You are a translation engine…only the translation"）。5/5 草稿质量良好（例：S2 → "自从上完夜班后，她就一直精神不振、疲惫不堪，所以让她好好睡一会儿吧。"）。

| ID | 反思 `hasIssues` | 反思意见是否成立 | 润色后 vs 草稿 | 直译/反思/润色 耗时 |
|----|------|------|------|------|
| S1 | false | （无意见；"无欺诈罪"略生硬但非错） | 逐字相同，多前缀 `最终简化的中文翻译：` | 1093 / 780 / 928 ms |
| S2 | true | **误报**：称"草稿没提时长"，草稿有"自从…一直" | 逐字相同 + 前缀 | 1121 / 1673 / 1097 ms |
| S3 | true | **误报**：语义混乱（"translation only mentions not listening"），草稿准确 | 逐字相同 + 前缀 | 719 / 1742 / 1025 ms |
| S4 | true | **误报**：称缺"前往米尔布鲁克的乘客…"，草稿逐字包含 | 逐字相同 + 前缀 | 1057 / 1411 / 1853 ms |
| S5 | true | **误报**：挑"hand where I can see"字面差，草稿准确 | 逐字相同 + 前缀（markdown 加粗） | 614 / 2451 / 1874 ms |

- 反思 JSON 合法率 **2/5**（S3/S4/S5 均缺 `issues` 数组的右括号 `]`，如 `"…"}}`；容错补 `]` 后可解析 5/5）。
- 结论：对**本身正确的草稿 4/5 判"有问题"且全是误报，真问题 0 检出**；第 3 步"润色" 5/5 等于复述草稿、还泄漏前缀破坏格式。
- 成本：单遍 0.61–1.12 s/句 → 三步合计 **2.80–4.94 s/句（3–5×）**；tokens 60–83 → 380–494（5–6×）。

## 3. E2 植入错误检出（每句 1 个已知缺陷，看反思能否检出）

植入：S1 漏译 after a three-week trial｜S2 `running on fumes`/`shut-eye` 直译错 + 语气｜S3 "not listening" → "不听话"｜S4 漏译 Millbrook→Oxley 换乘｜S5 增译"乖一点"。

| 版本 | S1 漏译 | S2 习语 | S3 语义/语气 | S4 漏译 | S5 增译 | 严格 JSON 合法 | 备注 |
|------|----|----|----|----|----|----|----|
| v1 英文无示例 | ✗ 判 false | ✓（type 误标 omission） | ✓ | ✓ | ✗（反挑无关项） | 1/5（补 `]` 后 5/5） | 3/5；type 全标 omission；detail 3 条英文 2 条中文 |
| v2 英文 + few-shot | ✓ | ✓（JSON 破） | ✗ 照抄示例 detail | ✗ 照抄示例 detail | ✗ 照抄示例 detail | 1/5 | **示例污染**：S3–S5 detail 全是 `"漏译了 'after a three-week trial'"` |
| v3 中文无示例 | ✓ | ✓ | ✗ detail 张冠李戴 | ✗ detail 说成 after a three-week trial | ✗ 说缺已存在的信息 | 0/5（全缺 `]`） | 2/5；detail 归属串句 |

- 综合：植入错误检出 **2–3/5**，且三种提示下 JSON 均不稳、`type` 几乎恒为 `omission`、detail 常张冠李戴或照抄示例。**反思信号不可信**（既漏报又误报，且不可靠地符合 schema）。
- 逐条判定（✅4/◐3/⚠3/⊗4/✗1）、DR-01–DR-08 缺陷编号、严格 JSON 合法 2/15 的尾部型态与修复、延迟/tokens 明细 → 缺陷报告 `docs/hunyuan-mt7b-e2-defect-report-2026-12-20.md`。

## 4. E3 压行宽重写（≤2 行、每行 ≤14 字符、保信息、只输出 JSON）

输入：干净中文草稿（5 句直译）。三种提示版本：

| 版本 | JSON 合法 | 合规（≤2 行且每行 ≤14） | 明细（行字数） |
|------|------|------|------|
| 英文无示例 | 4/5 | 2/5 | S1 9/10 ✓；S5 13/12 ✓；S2 JSON 破损且行 1=22；S3 单行 24；S4 16/21 |
| 英文 + few-shot | 5/5 | 2/5 | S1 10/11 ✓；S5 14/13 ✓；S2 22/12；S3 8/16；S4 16/21 |
| 中文无示例 | 5/5 | 2/5 | S1 9/10 ✓；S5 13/12 ✓；S2 拆成 3 行（7/13/11）；S3 7/15；S4 16/21 |

- JSON 合法率可被提示改善（4–5/5），但**字数上限三种提示都只有 2/5 达标**（S2/S3/S4 稳定超限）→ 模型能"大致断行"，不会逐字数数；"≤N 字"硬约束必须由本地代码切分与校验，不能交给模型。

## 5. 判定与对 §11 第 2 条的回答

**不能稳定执行元指令**（结论针对 `tencent/Hunyuan-MT-7B`，作为翻译专训模型其通用指令/审校能力弱，且存在示例照抄与 JSON 缺 `]` 的稳定退化）。

- **不按三步出详细设计**；按 §11 预案选「**维持单遍 + 机检告警**」：
  - 直译继续走现有单遍（生产 prompt，batch 批量摊薄）；
  - 行宽 / CPS / 条数 / 空译文 / 数字与专名漏译启发式 → **本地确定性规则**（已规划于 §10.2 的纯函数 CPS 重切/质检），不依赖模型；
  - LLM 反思仅可作非阻断的派生域提示（可选），需容错解析（补 `]`、示例不进提示或改为不含具体 detail 的示例），且不据此改译文/不拦发布。
- 若将来仍想走「直译→润色」两步：先满足 ①换通用指令模型（非翻译专训）或继续做提示工程并复测；②硬约束外移本地代码；③JSON 容错修复。三者缺一不可。
- 对解禁清单的影响：第 2 条 ✅ 已实测（结论：不支持三步）；第 1 条已满足；剩第 3 条断句口径、第 4 条成本/超时（本测已给单句 3–5× 成本参考）、第 5 条术语域。

## 6. 局限

- 5 句小样本、单轮 temperature=0；样本偏字幕难点，非随机抽样；植入缺陷金标为作者自定，非双人标注。
- 未测批量 12–15 句/请求（批量化可能摊薄耗时但不改变反思正确率）；未测中文提示对直译质量本身的影响。
- 反思失败是否适用于其它在线模型（通用指令模型）未测——本结论只覆盖当前免费档 `tencent/Hunyuan-MT-7B`。
