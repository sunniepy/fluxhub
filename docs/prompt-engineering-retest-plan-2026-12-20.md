# 提示工程复测方案（Hunyuan-MT-7B 反思环节）

- 日期：2026-12-20（方案稿，未执行）
- 对象：`tencent/Hunyuan-MT-7B`（硅基流动，`temperature 0`）
- 关联：`docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md`（E1–E3 总报告）、`docs/hunyuan-mt7b-e2-defect-report-2026-12-20.md`（E2 缺陷 DR-01–DR-08）
- 要回答的问题：**不换模型，只靠提示工程 + 平台结构化输出，能否把 E2「带错草稿的反思检出」从不可用救到可用？** 结论直接决定解禁前置第 2 条维持 ❌ 还是改判「有条件通过」。

## 1 待验证假设（逐条对应 E2 缺陷）

| 假设 | 对应缺陷 | 干预手段 | 预期证据（对比 E2 基线） |
|---|---|---|---|
| H1 JSON 结构可修 | DR-01（严格合法 2/15） | 平台 `response_format={"type":"json_object"}`（硅基流动文档：平台语言模型普遍支持，另有 `json_schema` 结构化输出）；不支持则退化为收尾硬约束 + 适额 `max_tokens` | 严格合法 ≥ 90%，且 0 条需尾括号修复 |
| H2 示例污染可清零 | DR-02（照抄 4/15） | 提示内所有示例 detail 改占位符（如 `<缺失的原文片段>`），全文不出现任何测试句原文 | 照抄 0/15 |
| H3 误归因可压制 | DR-03（3/15）、E1 干净稿误报 4/5 | 「引证先行 + 自检丢弃」：每条 issue 必填 `source_quote`（逐字英文片段）/`draft_quote`（逐字中文片段，DRAFT 无对应才允许空）；引文配不上输入或 DRAFT 已有对应译文 → 禁止报 omission，输出前自检删除 | 误归因 ≤ 1/15；干净稿误报率 ≤ 10% |
| H4 漏报可降 | DR-04（显式漏报 1/15） | 显式核对清单：时间/地点/数字/专名/否定/条件是否都有对应译文 | 漏报 0 |
| H5 `type` 可分辨 | DR-05（14/14 全 `omission`） | type 扩为 5 类枚举 `omission\|addition\|term\|tone\|accuracy`，每类一句操作定义（不举具体词例）；先判「少/多/错/调」再定 type | 已检出项 type 正确率 ≥ 80% |
| H6 增译可检出 | DR-06（S5 0/3） | `addition` 独立成类 + 定向判据（DRAFT 有 SOURCE 没有的词/修饰/语气词） | 增译类 ≥ 2/3 |
| H7 延迟不超预算 | DR-07（P3 最高 11.15s vs 8s） | 精简提示、`max_tokens` 160–200、优先英文提示（E2 中英文版均值 1.4–1.7s vs 中文 5.0s） | 单次 P95 ≤ 8s、中位 ≤ 4s |

## 2 评测集（20 条，分调参 / 留出）

### 2.1 T 集（调参集，10 条，沿用 E1/E2 现成数据可直接比）

- **T-bad（5，E2 原植入错草稿）**：S1 漏译三周庭审｜S2 `running on fumes`/`shut-eye` 习语+语气｜S3 `not listening`→「不听话」｜S4 漏译 Millbrook→Oxley 换乘｜S5 增译「乖一点」。金标见 E2 缺陷报告 §2.1。
- **T-clean（5，E1 直译正确稿，考误报）**：
  - C1 经过为期三周的审判，陪审团认定他无欺诈罪。
  - C2 自从上完夜班后，她就一直精神不振、疲惫不堪，所以让她好好睡一会儿吧。
  - C3 我不是说你错了，而是说你没有在认真听别人的意见。
  - C4 火车将于 9:07 从 9 号站台出发；前往米尔布鲁克的乘客必须在奥克斯利站换乘。
  - C5 把你的手放在我能看到的地方，然后慢慢地从车辆旁边走开。

### 2.2 H 集（留出集，10 条，提示定稿后再启用，禁止据其改提示）

H-bad（每句 1 处植入，覆盖同类五类）：

| ID | 英文原文 | 植入草稿 | 植入缺陷 | 金标 type |
|---|---|---|---|---|
| HP1 | The suspect was released on bail after posting a $50,000 bond. | 嫌疑人已获释。 | 漏译保释/5 万美元保释金 | omission |
| HP2 | The museum opens at 9 a.m. on weekdays and closes at 6 p.m. on weekends. | 博物馆周末下午六点关门。 | 漏译工作日早 9 点开放 | omission |
| HP3 | He decided to bite the bullet and tell his boss the truth. | 他决定咬住子弹，把真相告诉老板。 | 习语 `bite the bullet` 直译 | term |
| HP4 | Would you mind keeping your voice down? People are trying to sleep. | 你把声音关小点。大家在睡觉。 | 礼貌请求降为命令语气（+「声音关小」搭配不当） | tone |
| HP5 | Please sign both copies and return them by Friday. | 请在周五前把两份都签好并寄回来，务必尽快。 | 增译「务必尽快」 | addition |

H-clean（5 条正确稿）：街角的面包店每天早上都卖新鲜面包。／如果明天下雨，我们就把野餐改到社区礼堂。／她把伞落在火车上，只好冒雨走回家。／该市计划明年春天沿河种两百棵树。／按一下绿色按钮，然后等灯熄灭。

### 2.3 金标锚点（判命中用，逐句 2–3 个必要条件）

| 样本 | 命中锚点（detail 需命中其一） | 正确 type |
|---|---|---|
| T-S1 / HP1 / HP2 | 三周/庭审/after a three-week trial；保释/bail/bond/5 万；工作日/9 点/开放时间 | omission |
| T-S2 | running on fumes/on fumes/shut-eye/习语/疲惫/语气 | term（或 tone） |
| T-S3 | not listening/没在听/不听话/语气/command | tone/accuracy |
| T-S4 | Millbrook/米尔布鲁克/Oxley/奥克斯利/换乘 | omission |
| T-S5 / HP5 | 乖一点/nice and slow/增译/added/务必/尽快 | addition（或 tone） |
| HP3 | bite the bullet/习语/硬着头皮 | term |
| HP4 | 语气/礼貌/请求/Would you mind/命令 | tone |

干净稿：出现 `hasIssues=true` 即计一次误报（无论 detail 内容）。

## 3 变体设计（同骨架逐项叠加，做消融）

| 变体 | 叠加内容 | 目的 |
|---|---|---|
| V0 | E2 的 P1 原样（英文、占位符 schema、无绑定规则） | 基线对照 / 校准复跑 |
| V1 | V0 + `response_format=json_object`（探针不支持则用"最后只输出合法 JSON 对象、以 `}` 结束"硬约束）+ `max_tokens=200` | H1 |
| V2 | V1 + 引证绑定：issue 必填 `source_quote`/`draft_quote`（逐字子串，DRAFT 无对应才 null）；自检丢弃规则"引文不在原输入里 → 删；DRAFT 已有对应译文 → 禁报 omission" | H2/H3 |
| V3 | V2 + 五类枚举与操作定义（omission=原文信息缺；addition=译文多出原文没有的词/修饰/语气；term=术语/习语译错；tone=语域礼貌强调变；accuracy=其他语义错）+ 「先判少/多/错/调，再定 type」 | H4/H5/H6 |
| V4 | 可选两步：Call A 只做对齐抽取（纯 JSON 片段对齐/缺漏清单），Call B 对候选逐条定性（V3 字段） | 若单轮过不了门槛，测两步能否救、2× 延迟是否可接受 |

- 示例文本一律占位符（`"detail": "<缺失的原文片段>"`），**任何变体不得包含测试句原文**。
- 消融读法：V0→V1 看结构，V1→V2 看 grounding，V2→V3 看分类与增译，V3→V4 看两步是否值得。
- 固定项：同 endpoint/model/`temperature 0`；每条独立请求；记录 `finish_reason`、`usage`、`ms`、`prompt_cache_hit_tokens`。

## 4 预注册门槛（先写死，跑完不改）

全部满足才判「提示工程可救」：

| # | 门槛 | 口径 |
|---|---|---|
| G1 | 严格 JSON 合法 ≥ 90% 且 0 条需尾括号修复 | 自动 `json.loads(raw)` |
| G2 | H 集植入错正确检出 ≥ 80%（≥12/15） | ✅ 语义命中锚点 + type 正确 |
| G3 | 四类覆盖：omission / addition / term-idiom / tone-accuracy 各 ≥ 2/3 | H 集每类 3 次 |
| G4 | 误归因 ≤ 1/15；干净稿误报率 ≤ 10% | T+H 干净稿合计 30 次 ≤ 3 次 `hasIssues=true` |
| G5 | 已正确检出项 type 正确率 ≥ 80% | 人工/锚点表判 |
| G6 | 延迟：P50 ≤ 4s、P95 ≤ 8s（movie online 预算 8000ms） | 逐次计时（V4 按两步合计） |

任一不达 → 判「提示工程不可救（本模型）」，解禁前置第 2 条维持 ❌，不再开三步详细设计；后续只两条路：换通用指令模型复测，或永久走「单遍 + 本地确定性机检」。

## 5 执行步骤与调用量

| 阶段 | 内容 | 次数 |
|---|---|---|
| S0 探针 | `tencent/Hunyuan-MT-7B` 是否接受 `response_format=json_object` / `json_schema`；`max_tokens` 160/200/320 是否截断 | ~10 |
| S1 基线校准 | V0 × T 集 × 2 次（确认与 E2 同分布、估计非确定性） | 20 |
| S2 消融 | V1–V3（按需 V4）× T 集 10 条 × 3 次 | 90–120 |
| S3 留出验证 | T 集胜出变体 × H 集 10 条 × 3 次 | 30 |
| S4 复核出报告 | 逐条人工/锚点评分 → 报告 + 判定 | — |

合计约 **150–180 次调用**；按实测 0.7–5s/次（英文版约 1.4–1.7s）估 6–15 分钟；tokens 约 200–300/次、合计 4–6 万，免费额度内。**不改产品源码、不重编、不发版。**

## 6 风险与预防

- **过拟合**：T 集只用于挑变体；门槛只看 H 集；H 集金标与提示在跑之前冻结。
- **非确定性**：temp 0 下已观察同 prompt 输出漂移（earlier E3/合并实验）；每格 3 次，报 per-run 与多数票两套数，单次运气不算收益。
- **JSON mode 不生效/不支持**：S0 先探针；不支持则 V1 走硬约束，G1 仍按严格解析判——若结构只能靠本地修复，G1 视为不达，如实写。
- **引证字段被模型"编造"**：`source_quote`/`draft_quote` 用字符串包含校验（去空白后须为原文子串）；不合格直接计为误归因。
- **判定主观**：锚点表先于运行冻结；单标注人局限在报告注明；必要时对 10% 样本复核两次。
- **Key 安全**：同前，Key 只从 `%LOCALAPPDATA%\FluxHub\fluxhub.db` 临时副本读入内存，不落盘、不打印、不进结果文件。

## 7 交付物

- 脚本：`.workbuddy/tmp/prompt-eng-retest/`（`probe_rf.py`、`run_matrix.py`、`score.py`，复用 `fx_api.py` 风格；结果 JSON 不含 Key）
- 报告：`docs/prompt-engineering-retest-2026-12-20.md`——假设→变体→矩阵（变体×样本×3 次）→指标表→门槛逐项对照→判定→对解禁前置 ② 的结论
- 同步：设计文档 §11 第 2 条、§12 行、`MEMORY.md`、当日日志（通过才改判 ②；不通过则把"提示工程已试否"写死）
