# Morva 实现状态

最后核对：2026-12-22。当前能力以下列已完成规格、对应源码/公开测试和实际质量门禁结果为证据；提交锚定的历史数字不代表当前总量。

## 已实现且有自动化测试

- Rust workspace：`morva-core` + `morva-machine`（共享机器 payload）+ `morva-cli` + `morva-mcp`（只读 MCP 服务器）。
- 四命令 `--format json` 机器输出（morva.cli/v1 envelope：结构化诊断、AST、modeled/unmodeled 摘要、七阶段模拟报告、能力清单），CLI 与 MCP 消费同一 `morva-machine` 实现。
- `morva-mcp` 只读 MCP stdio 服务器：initialize/资源/工具协商、`morva://capabilities` 资源与 `morva_check/parse/inspect/simulate` 工具，仅接受内存 source bundle（256 源/1 KiB 名称/8 MiB 总量上限），无文件、shell 或网络访问；std-only（自带有界 JSON parser）。
- 带字节 span 的 lexer、parser、强类型 AST 和 diagnostic。
- `system`、`entity`、`enum`、`action`、`scenario` 核心模型。
- 字段、参数、enum member、四类行为条款和有限表达式。
- 谓词级 Boolean 取反 `!`、分组括号与析取 `||`：优先级为比较 > `!` > `||`，`||` 左结合、模拟中从左到右短路求值；`!` 操作数与 `||` 两侧必须为 Boolean（`MORVA2013`）且右侧始终被静态检查；空括号/未闭合括号有稳定语法诊断（`MORVA1013`/`MORVA1026`），注释不能拆分 `||`（`MORVA1025`）；未初始化读取契约与责任 span 保持不变。
- 单一顶层 system、重复名称、未知/歧义类型、路径、enum member、effect target 检查。
- Canonical builtin、Boolean 谓词、比较操作数及 effect 值类型检查；解析失败后抑制派生类型诊断。
- Action 前/后态的保守三态公式矛盾检查（含 `!`/`||`/括号嵌套），以及顺序 effects 最终已知直接赋值与后置公式检查（`MORVA2018/2019`）；无误报原则保持，未报告不代表已证明可满足。
- 同一状态内谓词的区间与线性推理（DKS-1642），以及 `morva prove` 单步证明（DKS-1643）和 `--any-steps` 多步证明（DKS-1710），见 [proofs.md](proofs.md)。
- Scenario 结构、action 选择、arity、entity 参数绑定和 given 值检查。
- `check`、`parse`、`inspect`、`simulate` CLI 与稳定退出码。
- 四个命令接受单文件或平铺项目目录；core 以同名 system 装配跨文件声明，用 source map 将语法、语义和模拟失败定位回原文件本地 span。
- GitHub Actions 质量门禁：格式、严格 Clippy、职责分片测试、四命令示例与最终汇总检查。工作流已推送并由 GitHub 托管运行成功（最近核对为 `bc81fac`，2026-08-11）；`Quality gate` 尚未设为 branch protection 必需检查。
- 纯内存状态模拟及七个阶段：enum、Boolean、Integer、Decimal、Money、Date 与 List 值；失败时尝试轨迹与已提交状态分离，被拒动作不改变已提交状态（DKS-1186）。
- 严格模式 `--strict`：`check`/`simulate` 把未执行的关键声明（如 `idempotent`）当作错误，不再以 warning 通过（DKS-1187）。
- 精确数值（DKS-1189）：`Money<CUR>`、Decimal 字面量、负数常量、`+ - *` 与一元 `-`（溢出即动作被拒）；无 `/`，除法只能用显式舍入的 `div_*`/`prorate_*`；`min`/`max`；跨币种运算在检查阶段报 `MORVA2026`。
- 列表（DKS-1190）：`List<Entity>` 字段，只读，通过 `sum`/`count` 加多个 `where` 过滤聚合；scenario 用实例列表给值。
- 日期（DKS-1192）：`Date`、`date`/`add_days`/`days_between`，`business_date` 显式给出 UTC 偏移与日切。
- 多步 scenario 与 dispatch（DKS-1195）：一个 scenario 可多次 `run`，每步可有 `expect`；`dispatch` 按已提交状态选择恰好一个可执行的处理 action。
- 可执行幂等键（DKS-1198）：`idempotency key` 同参重放返回原结果、异参冲突被拒；旧 `idempotent` 仍是软行为。
- `opaque "理由"`（DKS-1309）：显式承认模型外规则；`check` 报 `MORVA5003`（关键，`--strict` 下失败），`inspect` 单列，运行它的 scenario 一律以 `MORVA4005` 失败。
- 字符串字面量（DKS-1310）：String/ID 字段可用 `==`、`!=`、`=` 与 scenario given/expect，模拟按精确文本执行，矛盾检查把字符串当精确事实；示例 `examples/merchant-authorize.morva`。
- 标量 run 实参（DKS-1311）：action 可声明 Integer/Decimal/Money/Boolean/enum/Date/String/ID 参数，`run Refund(o, 300, "damaged")` 直接传常量；类型按 given 规则检查，幂等指纹包含标量实参；示例 `examples/refund-amounts.morva`。
- 模块作用域与 import（DKS-1636）：限定名、`import A.X [as Y]`、由内向外的短名查找；检查、模拟、报告与协议共用同一次名称解析。
- `lifecycle` 状态机（DKS-1637）：检查图的完整性，模拟时拒绝未声明的状态变化，静态只报一定不合法的写入。
- 列表量词（DKS-1639）：`forall`/`exists`，只参与模拟，不进入静态矛盾检查。
- 财务示例与原生验证：`examples/settlement-fee`、`settlement-group`、`rolling-reserve`、`payin-refund`、`payout-replay`、`payout-compensation`、`idempotent-payin`，由对应 `crates/morva-core/tests/*.rs` 原生执行（DKS-1191/1193/1199）。
- 自动化测试覆盖 core 语法、语义、模拟公开 API、runtime guard 与 CLI 进程级契约；当前总数以 `cargo test --workspace --locked` 的实际结果为准。
- LF、CRLF、CR 统一作为单个逻辑换行；注释、parser 分隔、原源 byte span 与 CLI 混合换行行列保持一致。
- 保留 `//` 行注释（含 EOF 终止），并支持 token 间可嵌套的 `/* ... */` 块注释；块内逻辑换行仍分隔语法，未闭合时以 `MORVA1024` 标记最外层 opener。无换行块注释在任何 lexer 内容中切分 identifier/Integer 时以 `MORVA1025` 标记触发 opener。
- 普通诊断和模拟失败共享有界源码窗口；excerpt 与 marker 分别不超过 160 个渲染字符，换行终止符不回显，所有 UTF-8 路径输出安全转义控制字符。
- Additive core analysis report 为每个兼容容器生成结构化 `MORVA5001`，并为每个 action soft behavior 生成结构化 `MORVA5002`；Project 将 keyword span 单次回映到责任源，CLI `check` 安全渲染 warning 且 warning-only 仍退出 0，旧 `check()` 与 simulator 保持 error-only。
- CLI `inspect` 消费同一 analysis notices，在存在未建模内容时追加确定的 `unmodeled:` 摘要：容器 kind/name 与 action/soft behavior 按源码顺序（项目按文件顺序）列出，只显示结构化名称、不回显正文；无未建模内容时不输出摘要，重复运行 byte-identical。
- Checked-semantics 协议 v1 单文件生产切片（`morva_core::protocol`）：`checked_semantics_single_file` 从既有 parser/checker/analyzer 投影版本化协议文档（inline source + SHA-256 revision、typed findings、coverage、零错误时的完整 closed checked model；DKS-1638 起覆盖全部可执行写法：模块、lifecycle、dispatch、多次 run、金额/日期/列表、算术、内建函数、聚合与量词、标量实参、幂等键，新增能力以 `capabilities` 数组声明）；`validate()` 在序列化前证明 digest、range、status/coverage、key 唯一性、引用解析与源投影完整性；`to_canonical_json()` 输出确定的两空格缩进 RFC 8259 JSON（拒绝未通过校验的文档）。std-only：仓库自带 FIPS 180-4 SHA-256（NIST + 协议 known-answer 向量锁定）与手写 canonical JSON emitter，零第三方依赖。CLI 以 `morva export <file>` 输出该文档。
- Core 提供版本化 `capabilities()` 能力清单（当前 v7，含各构造的支持级别 parsed/checked/executable 与是否关键）：语义声明、clause、表达式形态、操作符、字面量、builtin 类型与别名、模拟值类型与七阶段、兼容容器、soft behavior 和明确不支持类别；容器/soft behavior/操作符/阶段直接复用 parser、AST 与 simulator 的同一常量，公开测试逐项验证清单与实际解析、检查行为一致。`morva capabilities` 命令不读文件、输出确定文本并退出 0。

## 兼容解析但没有专有语义

- `service`、`event`、`flow`、`policy`。
- `atomic`、`idempotent`、`timeout`、`retry`、`implementation_hint`（可执行的幂等用 `idempotency key`）：AST 只保留 kind 与 keyword span provenance；payload/body 不保留、不验证、不执行，但显式 analysis 会报告 `MORVA5002`。

这些构造不得出现在“已验证能力”清单中。修改兼容行为前应先保护已有示例。

## 已知限制与风险

### 静态类型检查边界

当前 checker 已区分 canonical builtin family，并检查现有谓词、比较、算术和 effect 类型（含币种）。它仍不是完整类型系统：没有通用推断或隐式转换、`&&` 操作符、Entity 整体值、数据流分析或形式化证明。

**非线性算术（DKS-1312）：** 「变量 × 变量」（如 `o.fee * o.first_bp`）和变量除数的 `div_*`/`prorate_*` 可精确模拟，但永不进入静态矛盾求解；`check` 对每个这样的表达式报 advisory `MORVA5004`（`--strict` 也不阻断），`inspect` 单独计数。这是 2026-12-18 经人工批准修订后的 [语言演进决策](language-evolution-policy.md) 第 4.2 节。

明显矛盾检查以 True/False/Unknown 三态保守求值谓词公式（literal、精确比较、`!`、`||`、括号），事实仍限于 Boolean、Integer、enum 与 Decimal-context Integer 精确字面量；只有顶层平凡精确比较贡献事实，`!`/`||` 分支内事实不外泄。这一步没有发现矛盾时，同组谓词再经 `linear.rs` 做区间与线性推理（DKS-1642），有步数上限，超限即视为未知。它不做 entity invariant 参数实例化、scenario/action 内联、未写路径跨阶段推理或 compound effect 折叠；非字面量写入和 compound effect 会把相应最终值降为 Unknown。

### 词法与诊断边界

- 标识符只支持 ASCII。
- 负数通过一元 `-` 常量表达；字符串只支持相等比较，没有拼接或子串。
- 有界窗口不是总 stderr 上限；诊断 message 和安全转义后的路径保持完整。

### 作用域与协议

- 同一模块内的同名类型直接报歧义；import 不再导出；同一模块不能在多个文件里重复声明。
- 多文件项目不递归、不支持 manifest/container reopening；目录发现仅限直接子级小写 `.morva` 普通文件。
- 项目读取拒绝 symlink、目录外 canonical target 和发现后身份变化；Unix 以 device/inode 复核打开句柄。标准库无法跨平台提供原子 `nofollow`，非 Unix 身份校验较弱，且并发原地改写同一文件不承诺快照隔离。
- 机器输出为 morva.cli/v1 envelope 与 checked-semantics v1 单文件切片；checked-semantics 的多文件生产与 JSONL/streaming 仍未实现。
- 标量 run 实参只能是常量，dispatch 参数仍只能是 entity。
- 没有增量分析、formatter、Tree-sitter 或 LSP。

## 已批准并完成的规格

规格与 story 工件曾位于 `_bmad-output/implementation-artifacts/`，该目录已于
2026-08-26 清理（完整内容保留在 git 历史中，最后完整版本见提交 `06811de` 的父
提交）。已完成的冻结规格按交付顺序为：minimal semantic core、minimal simulate、
static expression types、bounded diagnostic rendering、universal newline
contract、obvious transition contradictions、multi-file language projects、
readable source comments、compatibility container warnings、action soft
behavior warnings、unmodeled inspect summary、capability inventory、Boolean
negation/grouping、Boolean disjunction、nested Boolean contradictions、
checked-semantics v1（单文件切片）、read-only MCP server。

之后按 Linear 工单交付（2026-12）：DKS-1186 失败轨迹与已提交状态分离、DKS-1187 严格模式、DKS-1189 精确金额与显式舍入、DKS-1190 列表聚合、DKS-1191 退款费率快照、DKS-1192 日期与营业日、DKS-1193 分润独立验算、DKS-1195 多步 scenario 与 dispatch、DKS-1198 幂等键、DKS-1199 出款补偿、DKS-1636 模块与 import、DKS-1637 lifecycle、DKS-1638 协议补全、DKS-1639 列表量词。

冻结块记录人类批准意图，其他 AI 不得自行修改其边界或把未完成方向标为已完成。

## 下一阶段候选（尚未批准实现）

下一阶段候选：协议的多文件生产、跨文件重开模块。Tree-sitter、LSP、图导出和 flow 模拟只能按真实用例独立立项。

任何候选进入开发前都需要：问题陈述、边界、I/O 矩阵、验收标准、测试计划和人工批准。
