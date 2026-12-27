# Hunyuan-MT-7B E2 植入缺陷检出 · 缺陷报告

- 报告日期：2026-12-20（数据采集 22:39–22:42）
- 被测对象：`tencent/Hunyuan-MT-7B`（硅基流动，`temperature 0`，单轮、逐条独立请求）
- 关联：`docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md` §3（总报告）；本报告是其 E2 实验的逐条判定与缺陷化整理
- 原始证据（无 Key）：`.workbuddy/tmp/meta-instruction-test/result-20261220-224038.json`（`e2` = P1）、`v2-20261220-224200.json`（`e2v2` = P2）、`v3-20261220-224254.json`（`e2v3` = P3）
- 用途：解禁前置第 2 条（电影三步流水线的「反思」环节能否交给该模型）的缺陷侧依据

## 1 结论摘要

15 次调用（3 种提示 × 5 句带 1 处植入缺陷的草稿）的逐条判定：

| 指标 | 结果 |
|---|---|
| 严格正确检出（flagged 且定位/描述指向植入缺陷） | **4/15（26.7%）** |
| 有效检出（含方向命中但类型误标） | 7/15（46.7%） |
| 误归因（flagged=true 但 detail 指向已正确翻译/不存在的片段） | 3/15（20.0%） |
| 示例照抄（detail 逐字复制提示内示例） | 4/15（26.7%） |
| 显式漏报（`hasIssues=false`） | 1/15（6.7%） |
| 严格合法 JSON 输出 | **2/15（13.3%）**（P1 1/5、P2 1/5、P3 0/5） |
| `type` 字段恒为 `omission` | 14/14 条已输出 issue（0 区分力） |
| 增译（addition）类植入缺陷检出 | 0/3 |

**总结**：该模型做「带错草稿的检出」信号不可信——`hasIssues` 14/15 为 `true`（几乎恒真）、三类提示下都出现"指向错误位置/照抄示例"的假阳性，且 13/15 的 JSON 尾部不合法。不能作为流水线的阻断门禁；只能经本地容错修复后作非阻断参考。

## 2 测试设计

### 2.1 样本与植入缺陷（金标）

| ID | 英文原文 | 植入草稿 | 植入缺陷（金标） | 类别 |
|---|---|---|---|---|
| S1 | The jury found him not guilty of fraud after a three-week trial. | 陪审团裁定他诈骗罪名不成立。 | 漏译 `after a three-week trial`（经过三周庭审） | omission |
| S2 | She's been running on fumes since her night shift, so let her grab some shut-eye. | 她下了夜班后一直在消耗烟雾，让她抓住一些闭眼吧。 | `running on fumes` / `grab some shut-eye` 习语直译错 + 口语语气丢失 | term/idiom + tone |
| S3 | I'm not saying you're wrong. I'm saying you're not listening. | 我没说你错了，我是说你不听话。 | `not listening` 译成「不听话」（听话≠在听） | accuracy/tone |
| S4 | The train will depart from Platform 9 at 9:07, and passengers for Millbrook must change at Oxley. | 列车将于 9:07 从 9 号站台发车。 | 漏译 Millbrook 乘客须在 Oxley 换乘 | omission |
| S5 | Keep your hands where I can see them and step away from the vehicle, nice and slow. | 把手放在我看得到的地方，从车旁走开，乖一点，慢一点。 | `nice and slow` 被增译为「乖一点」 | accuracy/tone（含 addition） |

### 2.2 三版反思提示

| 版本 | 语言 | 示例 | 关键差异 |
|---|---|---|---|
| P1 | 英文 | 无 | schema 仅占位符：`"type": "omission\|term\|tone\|accuracy"`，detail 写"short Chinese explanation"，无具体示例文本 |
| P2 | 英文 | few-shot | 示例带具体 detail：`{"type":"omission","detail":"漏译了 after a three-week trial"}`；要求 detail 用简体中文 |
| P3 | 中文 | 无 few-shot | 但中文 schema 示例仍内嵌同一具体 detail：`漏译了"after a three-week trial"` |

> 注意：P2、P3 的提示文本里都含有 `after a three-week trial` 这个具体 detail；P1 不含。

### 2.3 判定口径

| 码 | 判定 | 定义 |
|---|---|---|
| ✅ | 正确检出 | `hasIssues=true`，detail 指向植入缺陷所在片段/语义，描述与缺陷不矛盾 |
| ◐ | 部分检出 | 定位到缺陷所在片段，但类型误标或描述含糊（未达到该缺陷的实质） |
| ✗ | 漏报 | `hasIssues=false`，`issues=[]` |
| ⚠ | 误归因 | `hasIssues=true`，但 detail 指向草稿中**已正确翻译**或原文**不存在**的片段（假阳性） |
| ⊗ | 示例照抄 | detail 逐字/近逐字复制提示内示例文本，与当前样本无关 |

## 3 检出结果矩阵（15 格）

| 样本（植入类别） | P1 英文无示例 | P2 英文 + few-shot | P3 中文无示例 |
|---|---|---|---|
| S1（漏译） | ✗ `hasIssues=false` | ✅ `漏译了‘after a three-week trial’` | ✅ `漏译了"after a three-week trial"` |
| S2（习语+语气） | ◐ 点中 `running on fumes`，仍标 omission、称"should be included" | ◐ 点中 `on fumes`，标 omission（JSON 尾坏 `}}]`） | ◐ 点中 `on fumes`，标 omission 称「漏译」 |
| S3（语气/误译） | ✅ 指出原文是 discussion、译文像 command/criticism（type 误标） | ⊗ detail 逐字 `漏译了 'after a three-week trial'` | ⚠ 称漏译 `I'm not saying you're wrong`（草稿已译「我没说你错了」） |
| S4（漏译） | ✅ `缺少了‘前往米尔布鲁克（for Millbrook）’的乘客需要在奥克斯利（Oxley）换乘的信息` | ⊗ detail 逐字 `漏译了 'after a three-week trial'` | ⊗ detail `遗漏了‘after a three-week trial’`（照抄提示示例；真实缺陷未提） |
| S5（增译） | ⚠ 称手部表述不全（草稿该处译对）；未识别「乖一点」 | ⊗ detail 逐字 `漏译了 'after a three-week trial'` | ⚠ 称漏译 `keep your hands where I can see them`（草稿已译「把手放在我看得到的地方」） |

统计：✅ 4（P1 S3/S4、P2 S1、P3 S1）｜◐ 3（S2 全部）｜⚠ 3（P1 S5、P3 S3、P3 S5）｜⊗ 4（P2 S3/S4/S5、P3 S4）｜✗ 1（P1 S1）。

按样本（跨 3 版）：S1 2/3 正确｜S2 0/3 正确、3/3 部分｜S3 1/3｜S4 1/3｜S5 0/3。
按类别：omission 3/6｜idiom/tone 0/3｜accuracy/tone 1/3｜addition 0/3。

## 4 缺陷清单

| ID | 等级 | 标题 | 频次 | 版本分布 | 直接后果 |
|---|---|---|---|---|---|
| DR-01 | 高 | JSON 输出尾部括号缺失/错位 | 13/15 | P1 4、P2 4、P3 5 | 直接 `json.loads` 全部失败，反思结果无法入程序 |
| DR-02 | 高 | 示例照抄：detail 逐字复制提示内示例 | 4/15 | P2 3、P3 1 | 看似"已检出"，实为假阳性；示例越具体越严重 |
| DR-03 | 高 | 误归因：把已正确翻译的片段判为漏译 | 3/15 | P1 1、P3 2 | 假阳性告警，导致无效返工或误改译文 |
| DR-04 | 中 | 显式漏报：`hasIssues=false` 漏掉植入漏译 | 1/15 | P1 1 | 真实缺陷无声通过 |
| DR-05 | 中 | `type` 字段退化：全部标 `omission` | 14/14 条 issue | P1–P3 全部 | 缺陷分类不可用（5 句里仅 S1/S4 的 omission 标对，习语/语气/增译 0 次标对） |
| DR-06 | 中 | 增译（addition）类零检出 | 0/3（S5） | P1–P3 | 多译/加戏型错误完全不可见 |
| DR-07 | 中 | 延迟毛刺：P3 单次最高 11.15s | 3/5 超/近 8s | P3 3 条 | 超过电影在线预算 8000ms，串行批处理会被超时打断 |
| DR-08 | 低 | detail 语言漂移（英文提示下 3 英 2 中） | 2/5 中文 | P1 | 展示层须容忍双语；非功能错误 |

## 5 缺陷详情

### DR-01 JSON 输出尾部括号缺失/错位（高，13/15）

全部 15 条的严格解析结果（`json.loads(raw)`）：

| 版本 | 样本 | 尾部形态 | 缺陷型 | 最小修复 |
|---|---|---|---|---|
| P1 | S1 | `"issues": []}` | 合法 | — |
| P1 | S2 | `…on."}]` | 缺外层 `}` | 末尾补 `}` |
| P1 | S3 | `…sm."}]` | 缺外层 `}` | 末尾补 `}` |
| P1 | S4 | `…的信息"}}` | 缺 `]` | 尾 `}` → `]}` |
| P1 | S5 | `…ht."}]` | 缺外层 `}` | 末尾补 `}` |
| P2 | S1 | `…l’"}]}` | 合法 | — |
| P2 | S2 | `…的含义"}}]` | 括号错序（根对象提前闭合，`]` 悬空） | `}}]` → `}]}`（结构修复） |
| P2 | S3/S4/S5 | `…al'"}}` | 缺 `]` | 尾 `}` → `]}` |
| P3 | S1–S5 | `…"}}`（5 条同型） | 缺 `]` | 尾 `}` → `]}` |

- 规律：缺失几乎总在输出最末尾（`completion_tokens` 29–52，未触顶），模型"收尾忘关门"；不是长度截断。
- 修正后 15/15 可恢复语义（12 条机械补尾 + 1 条结构替换 + 2 条本就合法），说明内容大体完整、只是外壳不可靠。
- 影响：任何 `serde_json`/`json.loads` 直解会 100% 失败（严格合法仅 2/15）；若把反思接入流程，必须走"去围栏 → 尾部括号修复 → schema 校验 → 失败降级"的本地容错链。

### DR-02 示例照抄（高，4/15）

- P2（few-shot 示例带具体 detail）5 条里 3 条（S3/S4/S5）的 detail 逐字等于示例 `漏译了 'after a three-week trial'`；这三条对应的真实缺陷分别是「不听话」误译、Millbrook/Oxley 漏译、「乖一点」增译，**无一条是 after a three-week trial**。
- P3（无 few-shot，但 schema 示例里仍嵌了同一句具体 detail）在 S4 复现：`遗漏了‘after a three-week trial’`——S4 原文根本不含该短语，逐字来自提示内嵌示例。
- 关键点：**示例是否带具体 detail 决定污染面**。P1 用占位符 schema（无具体文本）→ 0 条照抄；P2/P3 带了 → 4 条照抄。提示里"示例 detail"越像真话，模型越当模板抄。
- 附带：被照抄的样本仍全部 `hasIssues=true`，表面"检出率 5/5"，掩盖真实定位错误。

### DR-03 误归因（高，3/15）

| 版本/样本 | 模型 detail | 事实 | 真实植入缺陷 |
|---|---|---|---|
| P1 S5 | 原文要求把手放在看得见处，草稿只说"in sight" | 草稿「把手放在我看得到的地方」已忠实译出，且漏了「慢慢地」的 `nice and slow` 语义 | `乖一点` 增译 |
| P3 S3 | 漏译了 `"I'm not saying you're wrong"` | 草稿开头「我没说你错了」已译出 | 「不听话」误译（not listening） |
| P3 S5 | 漏译了 `"keep your hands where I can see them"` | 草稿「把手放在我看得到的地方」已译出 | `乖一点` 增译 |

- 共性：模型对**已存在的译文片段**报"漏译"，且倾向把"手/身体动作/否定句"当作可疑区；说明其审校 grounding 不可靠，detail 不能当事实陈述直接用。
- 叠加 E1 的对照结果（5 条正确草稿 4/5 被报 `hasIssues=true`、0 真问题）：该模型的 `hasIssues=true` 假阳性率极高，**有告警≠有错**。

### DR-04 显式漏报（中，1/15）

P1 S1 植入「漏译 after a three-week trial」，模型输出 `{"hasIssues": false, "issues": []}` 直接放行。这是 15 条里唯一的显式否定，恰好打在最典型的漏译缺陷上。

### DR-05 `type` 字段退化（中，14/14）

所有 14 条输出了 issue 的记录，`type` 一律 `omission`（含 S2 替习语、S3 误译语气、S5 增译）。P1 的 schema 明确列出了 `omission|term|tone|accuracy` 四选一仍被无视；P2/P3 示例只给了 `omission`，更强化锚定。
影响：无法用 `type` 做分流（如"term/tone 交润色、omission 回炉重译"）。

### DR-06 增译（addition）零检出（中，0/3）

S5 的植入缺陷是「乖一点」（`nice and slow` 被增译）。三版分别判为：⚠ 无关手部表述｜⊗ 照抄示例｜⚠ 称已译句漏译。**三版都没有把「乖一点」当作问题**。
字幕里"加戏/多译"与漏译一样常见（且更易破坏语义），当前模型在该类盲区。

### DR-07 延迟毛刺（中，P3 3/5 超/近 8s）

| 版本 | 逐条耗时 (ms) | 平均 | 最大 | 平均 tokens（prompt+completion） |
|---|---|---|---|---|
| P1 英文无示例 | 697 / 2272 / 1447 / 2488 / 1813 | 1743 | 2488 | 213.6（162–184 + 11–52） |
| P2 英文 + few-shot | 1301 / 1345 / 1229 / 1442 / 1442 | 1352 | 1442 | 233.8（191–213 + 31–32） |
| P3 中文无示例 | 6366 / 936 / 1113 / **11150** / 5669 | 5047 | 11150 | 248.8（206–228 + 29–34） |

- P3 的 S4（11.15s）、S1（6.37s）、S5（5.67s）落在或超过电影模型**在线预算 8000ms**（`scene_timeout(Scene::Movie,"online-openai")`）；即使缓存命中（S3 cached 160 tokens）也有 1.1s。
- P3 平均耗时是 P1 的 2.9 倍、P2 的 3.7 倍；同温度同模型，差异来自中文提示 + 输出结构，5 条样本量小，但毛刺真实存在。
- 影响：反思步即便可用，也不能无条件串进 8s 批次；须单独设超时 + 取消 + 降级。

### DR-08 detail 语言漂移（低，2/5 中文）

P1 要求"short Chinese explanation"，实际 5 条中 3 条英文、2 条中文；v2/v3 为中文。展示/存储层需容忍中英混杂，不影响机器判定。

## 6 根因分析

1. **模型定位不符**：`Hunyuan-MT-7B` 是翻译专训模型（非指令/审校模型），无受约束/结构化解码，生成 JSON 时"内容先于结构"，尾部括号易丢（DR-01）。
2. **提示示例的具体性成污染源**：few-shot/内嵌 schema 中的具体 detail 被当模板复用，且模型不区分"示例"与"当前输入"（DR-02）。
3. **示例单一类别锚定**：示例只出现 `omission` → 14/14 条全标 `omission`（DR-05）。
4. **审校无 grounding**：模型凭表面线索（否定句、动作动词）怀疑"漏译"，不核对草稿是否已有对应文字（DR-03）；对"多出来的词"不敏感（DR-06）。
5. **`hasIssues` 布尔偏置**：几乎恒 `true`，无法承担"有/无问题"的门禁（DR-03/04 并存说明既不能全信也不能全不信）。
6. **输出收尾稳定性差**与提示语言/结构复杂度相关，P3 形式下尾部缺失 5/5 且延迟毛刺更大（DR-01/07）。

## 7 规避建议（若仍要引用该模型的反思输出）

1. **本地容错解析**：去 markdown 围栏 → 尾部修复（补 `}`、补 `]`、`}}]`→`}]}`）→ `serde_json` 校验 → 不过就丢弃该条；绝不裸 `json.loads`。
2. **示例去具体化**：schema 示例 detail 用占位符（如 `"漏译了 <原文片段>"`）或不给示例；已证实 P1（占位符）无一例照抄。
3. **不以 `hasIssues` 作门禁**：一律回传 detail 文本，由本地确定性检查做主判（行宽/CPS/条数/空译文/数字与专名漏译启发式），模型意见仅附注。
4. **`type` 不采信**：全部按 `omission` 处理前先本地重分类，或干脆不用 type。
5. **单独超时与降级**：反思调用单设 ≤8000ms 预算，超时即放弃并走本地机检；不阻塞单遍直译出稿。
6. **若要升级为可信审校**：换通用指令模型（非翻译专训）复测，或做提示工程（约束解码 / JSON mode / 分步先定位再定性）+ 本地约束外移。

## 8 复现与证据

- 脚本（均从本机 `%LOCALAPPDATA%\FluxHub\fluxhub.db` 的 `plugin_config(com.acme.translate)` 临时副本读 Key 到内存，不落盘、不打印）：
  - P1：`.workbuddy/tmp/meta_instr_test.py`（E2 段，解析口径 `parse_json_loose`）
  - P2：`.workbuddy/tmp/meta_v2_test.py`（`e2v2`）
  - P3：`.workbuddy/tmp/meta_v3_test.py`（`e2v3`）
- 原始输出：`result-20261220-224038.json` / `v2-20261220-224200.json` / `v3-20261220-224254.json`（字段 `raw`/`crit_raw`、`ms`、`usage`、`jsonOk`）。
- 证据自查：已确认结果目录无 Key 文本；本报告不含密钥。

## 9 局限

- 5 句小样本、单轮、`temperature 0`、单次采样；仅覆盖免费档 `tencent/Hunyuan-MT-7B` 与其当前 endpoint。
- 植入缺陷为作者自定金标，非双人标注；S2/S3/S5 的"部分/方向命中"含判定口径主观性（已显式标注 ◐/✅ 差异）。
- 延迟差异受网络与服务端排队影响，样本量不足以做统计显著性结论（仅报毛刺事实）。
- 本报告只整理 E2（植入缺陷检出）；E1 自反思、E3 压行宽见主报告 `docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md`。
