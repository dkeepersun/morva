# Morva v0.1 语言参考

本文记录当前实现可依赖的语言表面。设计动机见 [language-design.md](language-design.md)，实现限制见 [implementation-status.md](implementation-status.md)。

## 1. 文件与词法

- 单文件输入不强制检查后缀。目录输入只选择直接子级中扩展名精确为小写 `.morva` 的普通文件，忽略其他文件、子目录和 symlink，并按 UTF-8 文件名字节序装配。
- 标识符：ASCII 字母或 `_` 开头，后续可含 ASCII 数字。
- LF、CRLF、CR 各表示一个逻辑换行；CRLF 虽占两个 byte，但只作为一个分隔符。混合使用时也按每个序列一行计数，源码 span 不经过换行规范化。
- 行注释：`//` 到任一受支持换行或 EOF 之前。
- 块注释：`/* ... */`，可跨行并嵌套，例如 `/* outer /* inner */ outer */`。块内的 LF、CRLF、CR 仍作为语法分隔换行，CRLF 不双计；注释正文不进入 AST。所谓与空白模型等价，是把非换行正文替换为空白并保留这些内部逻辑换行，不是无条件删除整个注释。
- 注释只能出现在 token 之间，不能把 identifier 写成 `Or/*...*/der`、把 Integer 写成 `1/*...*/0`，也不能把现有复合 operator `==`、`!=`、`>=`、`<=`、`+=`、`-=` 写成由无换行注释隔开的两部分；连续无换行块注释同样不能绕过。该规则在 parser 会跳过的 compatibility、soft behavior 和 implementation hint 内容中同样生效；失败报告 `MORVA1025: comment cannot split a token` 并标记触发的 `/*` 两个 byte。块内有逻辑换行或两侧本来不会形成同一个现有 token 时不报此错，而是保留该换行的语法分隔作用。
- 未闭合块注释报告 `MORVA1024`，span 是最外层 `/*` 的两个原始 byte；嵌套层也未闭合时仍只指向最外层 opener。
- 语句主要以逻辑换行分隔；部分位置允许 `;`。
- Integer 字面量必须在非负 `i64` 范围（`0..=i64::MAX`）内；当前没有一元负数字面量。
- Boolean 字面量为 `true`、`false`。
- 路径由 `.` 连接，例如 `order.status`。

## 2. 文档结构

```morva
system Shop {
  // declarations
}
```

较长的人工评审说明可以使用块注释：

```morva
/* Why this transition exists.
   /* Nested detail stays inside the outer comment. */
*/
system Shop { /* declarations */ }
```

必须恰好有一个顶层 `system`。system 内可以嵌套声明；任何嵌套 system 都是错误。

一个系统也可平铺到多个文件；每个文件保留一个同名 system 外壳：

```morva
// 10-types.morva
system Shop { entity Order { status: OrderStatus } }

// 20-actions.morva
system Shop { action Confirm(order: Order) {} }
```

装配只合并根 system 的子声明，不同文件里的模块可以互相 import。同一个模块不能分散到多个文件里重复声明（container reopening），那会报重复声明。

### 模块与 import（DKS-1636）

```morva
system PayoutBatch {
  module Orders {
    entity Line { amount: Money<PHP> }
  }
  module Payouts {
    import Orders.Line as Item
    entity Batch { lines: List<Item> }
  }
}
```

模块像一个目录：里面的名字在本模块内直接用，出了模块要写全路径，或者先 import。

- 模块内的短名从最内层模块向外查找，直到 system 根；每一层先看自己的声明和 import。限定名（`Orders.Line`）总是从 system 根开始。
- `import A.X` 或 `import A.X as Y` 只能直接写在模块里（否则 `MORVA1033`），对嵌套模块可见，但不会被再次导出。目标不存在报 `MORVA2036`，名字与本模块已有的名字冲突报 `MORVA2037`。
- 类型、action、dispatch 和 scenario 都按同一规则解析；不同模块里的同名声明互不冲突。找不到的短名若在别的模块里存在，诊断会给出它的限定名。
- `service`、`event`、`flow`、`policy` 不产生作用域，里面的名字属于外层模块。
- `inspect`、模拟报告和协议都使用限定名。`simulate` 的 scenario 参数可以写限定名，也可以写全局唯一的短名。

示例：`examples/module-payout-batch.morva`。

## 3. 强类型声明

### Enum

```morva
enum OrderStatus {
  Pending
  Confirmed
  Cancelled
}
```

成员名在 enum 内唯一。裸成员只在表达式另一侧或赋值目标提供明确 enum 类型时解析。

### Entity

```morva
entity Order {
  id: ID
  status: OrderStatus
  attempts: Integer
  invariant attempts >= 0
}
```

当前内建类型名：`Bool`/`Boolean`、`Date`、`Decimal`、`ID`/`Id`、`Int`/`Integer`、`String`，带币种的金额 `Money<CUR>` 和 entity 行列表 `List<E>`（`CUR` 必须是三个大写 ASCII 字母，例如 `Money<PHP>`，否则报 `MORVA2025`）。静态检查把 `Bool`/`Boolean`、`Int`/`Integer` 和 `ID`/`Id` 分别视为同一 canonical 类型；模拟值支持 Boolean、Integer、Decimal、Money 与 enum。

`Money<CUR>` 的值是该币种最小单位的 64 位整数（例如 PHP 分），精度就是最小单位；更粗的精度用显式舍入除法表达。`Decimal` 是精确十进制（尾数 + 小数位），不是浮点。

### 列表（DKS-1190）

`List<E>` 是 entity `E` 的行列表，只能作为 entity 字段类型，元素必须是 entity（否则 `MORVA2031`）。列表在 effect 中只读：不能赋值或 `+=`（`MORVA2016/2017`）。读取只通过聚合 `sum`、`count` 和量词 `forall`、`exists`：

```morva
effects b.a_php_x = sum(r in b.php where r.merchant == A where r.account == X, r.amount)
effects b.rows = count(r in b.php)
```

- `r` 是行名，只在聚合内可见，不能与参数或字段同名（`MORVA2033`）。每个 `where` 都是 Boolean 谓词，全部成立的行才计入（多个 `where` 即合取）。
- `sum` 只能累加行上的一个数值字段（`r.amount`，否则 `MORVA2033`），结果类型就是该字段类型；空列表得到该类型的 0；溢出使动作被拒绝。`count` 得 Integer。
- 币种是类型的一部分：PHP 行和 USD 行放在不同类型的列表里，把 USD 列表的和赋给 PHP 字段在检查阶段报 `MORVA2026`，并指向该表达式。
- 分组按维度写成多个带 `where` 的 `sum`。漏掉维度的分组可以用"各组之和等于总和"的 `ensures` 抓出，失败 span 指向该 ensures。

#### forall 与 exists（DKS-1639）

```morva
requires exists(line in batch.lines)
requires forall(line in batch.lines where line.state == Reviewed, line.amount > 0)
```

- `forall(r in rows where p, q)`：满足全部 `where` 的每一行都必须让 `q` 成立。逗号后的谓词必填（`MORVA1029`）。`exists(r in rows where p)`：至少有一行满足全部 `where`。
- 没有行入选时，`forall` 为 `true`，`exists` 为 `false`。要求"非空且每行都满足"时两条都写。
- 结果是 Boolean，可以出现在任何谓词位置和 Boolean 赋值中，可以嵌套，也可以引用外层的行名。
- 模拟按列表顺序逐行求值，遇到决定结果的那一行就停。列表总是有限的，所以求值必然终止。
- 量词只参与模拟，**不进入**静态矛盾检查：两条互相矛盾的 `forall` 不会在 `check` 阶段报错，因为空列表能同时满足它们。
- `forall`、`exists` 不是保留字，只有写成 `forall(名字 in ...)` 时才是量词。

scenario 中列表以实例名给出，行字段像 run 实参一样逐个给值：

```morva
given b.php = [r1, r2]
given r1.amount = 70
given r2.amount = 30
```

同一列表中同一实例出现两次报 `MORVA3018`（相同取值的两行要用两个实例）；一个实例名在整个 scenario 中只能是一种 entity（`MORVA3016`）。行实例的字段当前只能在聚合和量词内读取，scenario `expect` 不能直接写 `r1.amount`。完整示例：`examples/settlement-group.morva`（FIN-GROUP-01）。

### 日期（DKS-1192）

`Date` 是不带时区的日历日（1–9999 年）。函数：

| 函数 | 结果 |
|---|---|
| `date(y, m, d)` | Date；常量参数不是有效日期时报 `MORVA2034` |
| `add_days(Date, Integer)` | Date |
| `days_between(from, to)` | Integer，`to - from` 的天数 |
| `business_date(秒, UTC 偏移分钟, 日切分钟)` | Date |

`business_date` 是从时刻（Integer，UTC epoch 秒）到营业日的唯一途径，偏移和日切都必须写出：营业日 D 从当地 D 日 00:00 加日切分钟开始，`-120` 表示前一天 22:00 开始，`0` 表示零点，`240` 表示 04:00。偏移范围 ±18:00，日切范围 ±12:00，超出使动作被拒绝。Date 只能和 Date 比较（`MORVA2015`），不能做 `+ -`（用 `add_days`/`days_between`）。scenario 中 Date 字段写 `given x.on = date(2026, 1, 7)`。示例：`examples/rolling-reserve.morva`（FIN-RESERVE-01，按批次滚动释放保证金，累计法保证重复执行不多放）。

### Lifecycle（DKS-1637）

`lifecycle` 规定一个 enum 字段允许怎样变化，相当于这个字段的交通图：

```morva
lifecycle LineFlow for Line.state {
  initial Draft
  final Paid
  Draft -> Reviewed
  Reviewed -> Paid
}
```

- `for` 后面必须是 entity 的 enum 字段（`MORVA1034`、`MORVA2038`），一个字段只能有一个 lifecycle。`initial`、`final` 和箭头右侧都可以用逗号列出多个状态；箭头写错报 `MORVA1035`，重复的 lifecycle、状态或迁移报 `MORVA2039`。
- 图本身要完整（`MORVA2040`）：至少一个初始状态，每个 enum 成员都能从初始状态到达，没有出口的状态恰好就是 `final` 列出的状态。循环的状态机可以没有 `final`。"保持不变"总是允许的，不必写自迁移。
- 模拟时比较每一步的前态与后态：变化不在图里，该步在 final invariants 阶段被拒绝并整体回滚。只比较一步的两端，不看 effects 中间经过的值。given 可以从任意状态开始；此前没有值的字段，第一次写入必须是初始状态。
- 静态检查只在一定不合法时报 `MORVA2041`：在 `requires` 允许的所有前态下，effect 写入的状态都不可达。

示例：`examples/payout-replay.morva`、`examples/module-payout-batch.morva`。

### Action

```morva
action Confirm(order: Order) {
  requires order.status == Pending
  effects order.status = Confirmed
  ensures order.status == Confirmed
}
```

无参 action 可写成 `action Refresh {}` 或 `action Refresh() {}`。

谓词条款：`requires`、`ensures`、`invariant`。effect 条款只接受赋值。条款可写单行或块：

```morva
requires {
  order.status == Pending
  order.attempts < 3
}

effects {
  order.status = Confirmed
  order.attempts += 1
}
```

赋值操作符为 `=`、`+=`、`-=`。effect 目标必须从 action 参数开始并指向字段。`=` 要求目标与值属于同一 canonical 标量、同一币种 Money 或同一 enum；`+=/-=` 的目标和值必须是同一数值类型（Integer、Decimal 或同币种 Money，Integer 常量可代表后两者）。

### Scenario

```morva
scenario NormalConfirmation {
  given order.status = Pending
  given order.attempts = 0
  run Confirm(order)
  expect order.status == Confirmed
}
```

结构为 `given* → (run expect*)+`，且整个 scenario 至少有一个 expect（`MORVA3005`）。given 只能出现在第一个 run 之前（`MORVA3003`）；没有 run 报 `MORVA3004`。given 只支持 `=`；同一个 run 的实参按位置绑定 entity 参数且必须互异。scenario 值支持 enum member、Boolean、Integer 常量、Decimal 字面量和 Money 常量（最小单位）。

#### 多步（DKS-1195）

一个 scenario 可以有多个 run，每个 run 与紧随其后的 expect 构成一步：

```morva
scenario PartialRefunds {
  given r.gross = 300
  given r.refunded = 0
  run Refund(r)
  expect r.refunded == 100
  run Refund(r)
  expect r.refunded == 200
}
```

同一个实参名在所有步骤中指同一个实体实例，因此必须绑定同一 entity 类型（`MORVA3016`）。

### Dispatch（DKS-1195）

`dispatch` 把一个事件映射到若干处理 action，`run` 时由当前已提交状态决定执行哪一个：

```morva
dispatch Success(b: Attempt) { SucceedPending, SucceedAfterRelease, SucceedIgnored }

scenario Replay {
  given b.status = Held
  run Timeout(b)
  run Success(b)
  expect b.status == Paid
}
```

- 处理 action 用逗号或换行分隔，至少一个且不重复（`MORVA3015`），必须是已声明的 action（`MORVA3013`），参数类型须与 dispatch 逐位相同（`MORVA3014`）。dispatch 参数必须是 entity 类型。
- dispatch 与 action 共用 run 目标名空间，同名报 `MORVA3001`。
- 运行时对每个处理 action 的 `requires` 和 action `invariant` 求值：恰好一个成立才执行它；一个都不成立或多于一个成立时，该步在 requires 阶段被拒绝。求值出错（例如读取未初始化字段）会直接报告，不会被当作"不成立"跳过。
- 严格模式检查所有处理 action 的关键软行为。

完整示例见 `examples/payout-replay.morva`：6 个状态 × 3 个事件，长度 1–6 的全部 1092 条事件序列由测试原生回放。

### 按次的业务事件：请求 entity

run 实参只能绑定 entity，所以"每次金额不同的多次退款"写成多个请求 entity（`r1`、`r2`……），金额在 given 里给出，动作用请求上的 `booked` 标记保证同一请求只记一次。`examples/payin-refund.morva`（DKS-1191）用这种写法表达 PayHub 的代收部分退款：手续费在入账时按当时费率定下（快照，之后改费率不影响），每次退还 `prorate_trunc(手续费, 累计退款, 实收) − 已退`（累计法），几次退完与一次退完相同；对照 finance/v1 的半入口径（`prorate_half_up`）。重复退款、超出实收、已退手续费超过原手续费三条拒绝路径各有一个 scenario，`tests/refund.rs` 检查它们在哪一步被拒。

DKS-1311 之后，金额等标量可以直接作为 run 实参传入（见下文"标量 run 实参"），只有需要独立状态的请求才需要请求 entity。列表聚合见上文"列表"，幂等键见"可执行幂等键"。

### 标量 run 实参（DKS-1311）

```morva
action Refund(o: Order, amount: Money<PHP>, reason: String) {
  requires amount > 0
  requires o.refunded + amount <= o.paid
  effects o.refunded += amount
}

scenario ThreeRefunds {
  given o.paid = 1000
  given o.refunded = 0
  run Refund(o, 300, "damaged")
  run Refund(o, 200, "late")
  expect o.refunded == 500
}
```

- action 参数可以是 Integer、Decimal、`Money<CUR>`、Boolean、enum、Date、String 或 ID。run 时按位置给常量：Integer 常量（含负数与常量算术）、Decimal 字面量、`true`/`false`、enum 成员名、`date(y, m, d)`、字符串字面量，规则与 scenario `given` 相同（不合法报 `MORVA3012`）。
- entity 参数仍只接受实例名；给 entity 参数传常量、或给标量参数传非 enum 成员的名字，报 `MORVA3019`。`List<...>` 参数不能作为 run 参数（`MORVA3009`）。
- 标量参数在 action 内按参数名读取（`amount`），只读，不进入状态快照。
- 可执行幂等键把标量实参算作请求指纹的一部分：同键同金额是重放，同键不同金额是冲突。
- dispatch 参数仍只能是 entity。示例：`examples/refund-amounts.morva`。

## 4. 表达式

### 数值与金额（DKS-1189）

```morva
effects o.fee = div_half_up(min(o.amount, o.threshold) * o.low_bp + max(o.amount - o.threshold, 0) * o.high_bp, 10000)
effects o.first = div_floor(o.fee * o.first_bp, 10000)
effects o.platform = o.fee - o.first - o.second
effects r.fee_refund = prorate_half_up(r.original_fee, r.prior_parts + r.part, r.gross) - r.fee_refunded
```

- 运算符 `+`、`-`、`*` 与一元 `-`，优先级 `*` 高于 `+ -`，左结合；可用括号分组。所有运算按 64 位整数或精确十进制检查溢出，溢出是业务失败（动作被拒绝）。
- 没有 `/` 运算符（`MORVA1027`）。除法只能用显式舍入函数：`div_floor`、`div_ceil`、`div_trunc`、`div_half_up`（四舍五入，平局远离零）、`div_half_even`（银行家舍入）。`prorate_<mode>(amount, part, whole)` 精确计算 `amount * part / whole` 后只舍入一次，适合按原单快照的比例退费。舍入发生在函数调用处，所以舍入时点在模型里可见。
- 类型规则：同类型相加减；`Money * Integer` 得 Money（例如乘基点费率）；`Money * Money`、`Money * Decimal` 被拒绝；`div_*(Money, Integer)` 得 Money，`div_*(Money, Money)` 同币种得 Integer 比值，Decimal 参与的除法得 Integer（这是 Decimal 到 Integer 的唯一显式转换）；`min`/`max` 两侧同类型。
- 不同币种之间的加减、比较、赋值、`min/max`、除法一律报 `MORVA2026`，没有隐式换汇。Integer 路径、Decimal 与 Money 之间不会隐式转换（`MORVA2014/2015/2016/2027`）；只有 Integer 常量（字面量及其 `-`、`+ - *` 组合）在另一侧确定类型时表示 Decimal 或该币种最小单位金额，例如 `o.amount >= 0`、`given o.amount = 15000`、`effects o.refund = -300`。
- 「变量 × 变量」和变量除数（`div_*` 的除数、`prorate_*` 的 whole 是变量，或 amount 与 part 都是变量）是非线性算术：模拟时精确计算，但永不进入静态矛盾检查，`check` 对每处报 advisory `MORVA5004`（不阻断，`--strict` 也不阻断）。这是语言的永久边界（演进决策第 4.2 节）。
- 字面量除数为 0 报 `MORVA2030`；运行时除数为 0 使动作被拒绝。未知函数 `MORVA2028`，参数个数错误 `MORVA2029`。
- Decimal 字面量写作 `0.25`（最多 18 位小数）。scenario 可给 Decimal 字段赋 Decimal 字面量或 Integer 常量，给 Integer/Money 字段赋 Integer 常量（含负数）。

当前表达式形态：

```text
integer
decimal
boolean
path
-operand
left + right / left - right / left * right
function(arguments)
sum(row in list where predicate, row.field) / count(row in list where predicate)
forall(row in list where predicate, predicate) / exists(row in list where predicate)
left == right
left != right
left > right
left >= right
left < right
left <= right
!predicate
(predicate)
left || right
```

比较的两个操作数可以是字面量、路径或算术表达式。以 `(` 开头的谓词默认是谓词分组；若右括号后紧跟算术或比较运算符（如 `(a + b) * c > 0`），该分组按算术操作数解析。谓词层递归组合限于取反、括号与析取，优先级从高到低为：比较 > `!` > `||`——`!order.status == Pending` 等价于 `!(order.status == Pending)`，`!a || b` 等价于 `(!a) || b`；连续 `||` 左结合。括号把内部内容作为一个完整 Boolean predicate，可覆盖默认优先级，多余但平衡的嵌套括号不改变结果；连续 `!` 允许任意深度。`!` 只作为谓词取反操作符，`!=` 的词法与语义完全不变；单个 `|` 不是操作符，注释不能把 `||` 拆成两半（`MORVA1025`）。空括号报 `MORVA1013`，未闭合括号报 `MORVA1026`。没有 `&&`（合取用多条子句表达）、除内建函数外的调用表达式或集合；不要根据未来预期自行扩展 grammar。

谓词必须产生 Boolean，`!` 的操作数与 `||` 的两侧同样必须各自产生 Boolean（否则 `MORVA2013`）；即使左侧是常量 `true`，右侧仍会被完整静态检查。模拟时 `||` 从左到右确定短路求值：左侧为 `true` 时不读取右侧运行时状态，左侧为 `false` 时右侧未初始化读取按原契约失败并指向真正被求值的右侧路径。`==/!=` 要求两侧是同一 canonical 标量或同一 enum；`<`、`<=`、`>`、`>=` 只接受 Integer、Decimal 或同币种 Money。非负 Integer 字面量在明确的 Decimal 比较或赋值上下文中是精确 Decimal 常量，例如 `balance >= 0` 和 `effects account.balance = 0` 合法；Integer 路径与 Decimal 路径之间没有隐式转换。Entity 只能作为字段路径中间类型，不能整体比较或赋值。

### 字符串（DKS-1310）

```morva
requires r.role == "admin" || r.merchant == r.owner
requires r.channel != "blocked"
effects r.reason = "granted"
```

- 字符串字面量写在双引号内、必须同一行闭合（`MORVA1030`），内容可以是任意 UTF-8；转义只有 `\"`、`\\`、`\n`、`\t`（其他 `MORVA1031`）。
- 类型为 `String`；在另一侧是 `ID` 的 `==`、`!=` 或 `=` 中，字面量表示该 ID。`String` 路径与 `ID` 路径之间不互通（`MORVA2014`）。
- 只支持 `==`、`!=` 与 `=` 赋值；大小比较报 `MORVA2015`，`+=`/`-=` 报 `MORVA2017`，与 Integer 等其他类型比较报 `MORVA2014`。没有拼接、子串或大小写函数。
- scenario 中 String/ID 字段用字符串字面量给值（`given r.role = "admin"`），`expect` 可以直接比较。模拟按精确文本比较。
- 明显矛盾检查把字符串当作精确事实，例如同一路径先后要求 `== "a"` 与 `== "b"` 报 `MORVA2018`。
- 示例：`examples/merchant-authorize.morva`。

### 明显矛盾检查

引用和类型检查成功后，checker 会保守识别 action 中无需符号执行即可确定的矛盾。谓词公式（literal、精确比较、`!`、`||`、括号的任意嵌套）按 True/False/Unknown 三态求值：整个公式可证明为 False 时才报告——常量恒假形式（如 `false || false`、`!(true)`）报 "predicate is always false"，由本组更早的精确事实证伪的公式报既有 constraint-conflict 消息，span 覆盖责任公式。析取任一分支可证明为 True 则整体不报告；任何分支为 Unknown 且无分支使公式确定为 False 时保持 Unknown。只有顶层平凡 `==`/`!=` 精确比较把事实加入本组事实集；`!` 或 `||` 分支内部的事实不外泄。`requires + action invariant` 形成前态事实组，`action invariant + ensures` 形成独立的后态事实组；合法的前后状态变化不会被合并。后置公式还会针对最终已知直接字面量 `=` effect 求值，可证明为 False 时报 `MORVA2019`。

Effects 仍按源码顺序解释。每个路径最后一次直接字面量 `=` 可形成已知最终值；非字面量 `=` 或 `+=/-=` 会把该路径降为未知，后续直接字面量 `=` 可以恢复已知。精确事实没有发现矛盾时，再对同一组谓词做区间与线性推理（DKS-1642）：`amount > 100` 与 `amount < 50`、`a + b == 10` 与 `a > 6`、`b > 6`、穷尽 enum 全部成员的 `!=`，都报 `MORVA2018`，消息列出参与矛盾的路径。同一 entity 的 invariants 互相矛盾也会报。非线性算术、列表聚合与量词不提供任何事实。

当前不做 entity invariant 参数实例化、scenario/action 内联、未写路径跨阶段推理或 compound effect 折叠，因此未报告不代表已证明可满足。

### 单步与多步证明（DKS-1643、DKS-1710）

`morva prove <file-or-directory> [action]` 对 action 的每条 entity invariant、action invariant、`ensures` 和 lifecycle 写入给出 `PROVED`、`COUNTEREXAMPLE`、`UNKNOWN` 或 `UNREACHABLE`。默认只覆盖从任何合法状态执行一次动作；加 `--any-steps` 则覆盖从初始状态出发、任意多步之后的每一次执行（DKS-1710，示例 `examples/payout-steps.morva`）。两者都不覆盖并发。各结论的确切含义、前提和可推理的写法见 [静态推理与证明](proofs.md)。未知或有歧义的 action 名报 `MORVA4006`。示例：`examples/wallet-debit.morva`。

## 5. 兼容容器

下列声明关键字只作为兼容容器：

```text
service event flow policy
```

`module` 和 `lifecycle` 自 DKS-1636、DKS-1637 起有真实语义，不再是兼容容器。

兼容容器保留名称、span 和嵌套声明；其其他内容可能被跳过，不参与专有语义检查或模拟。因此“能解析”不等于“已支持”。

显式 analysis 和 CLI `check` 会为每个兼容容器报告 `MORVA5001` warning，指向容器名称并说明其未被专有语义验证。warning 不改变旧 `check()` error API、模拟语义或成功退出码；被跳过的正文仍不会回显或进入求值。

## 6. 软行为与实现提示

Action 中可出现：

### 可执行幂等键（DKS-1198）

```morva
action Book(w: Wallet, r: Request) {
  idempotency key r.tenant, r.order_no
  ...
}
```

`idempotency key` 后是一个或多个动作参数上的标量或 enum 字段（否则 `MORVA2035`），每个 action 至多一条（`MORVA1028`）。模拟时，在同一个 scenario 内按 run 目标（action 或 dispatch 名）记住已提交的键：

- 首次使用并提交：`first`，记住请求指纹——持有键的实参的全部字段，去掉本动作自己写的字段。
- 同键、指纹相同：`replayed`，不执行任何阶段，不产生变更，只检查该步的 expect；报告 `first_step`。
- 同键、指纹不同：`conflict`，该步在 requires 阶段被拒绝，消息写出第一个不同的字段。
- 被拒绝的一步不占用键（`not_recorded`），且被拒绝即结束 scenario。条目在 scenario 内不过期；真实系统的过期、失败缓存和持久化不在模拟范围内。

dispatch 的全部 handler 必须声明相同的键（按参数位置比较，`MORVA3017`），键在选择 handler 之前判断，所以状态已变的重复事件仍被识别为重放。报告的每一步带 `idempotency { key, decision, first_step }`。示例：`examples/idempotent-payin.morva`、`examples/payout-compensation.morva`（DKS-1199，三个中断点 × 两种终态、矛盾终态转复核）。

旧写法 `idempotent by ...` 保持原样，仍是未执行的软行为（严格模式下失败）。

### 软行为

```morva
atomic
idempotent by order.id
timeout 10
retry 2
implementation_hint {
  storage: relational
  consistency: strong
}
```

`atomic`、`idempotent`、`timeout`、`retry` 是关键声明，`implementation_hint` 是提示类声明。`check --strict` / `simulate --strict` 会让未执行的关键声明失败（见 CLI 文档）。

这些内容只以 `SoftBehavior { kind, span }` provenance 进入 AST；参数、路径和 block 正文仍被丢弃，不进入行为语义、静态证明或模拟。显式 analysis 和 CLI `check` 会为每个源码项报告一个 `MORVA5002` warning，span 只覆盖其 keyword，消息说明该项未被语义验证或模拟执行。旧 `check()` API、`parse`/`inspect`/`simulate` 输出和成功退出码不变；拼写错误或其他未知 action 项仍会失败。

Line soft item 从行首白名单 keyword 延续到逻辑换行或 action `}`，其中再次出现白名单词不会产生额外 warning。每个 `implementation_hint` block（包括嵌套 block）是一个 item；block 闭合后同一逻辑行不得继续出现其他 action item，否则解析失败（`MORVA1018`）。

### 不透明规则 opaque（DKS-1309）

```morva
action ComputeTax(order: Order) {
  requires order.total > 0
  ensures order.tax >= 0
  opaque "税率按属地规则表计算，不在模型内求解" {
    hint: tax_engine
  }
}
```

`opaque` 用来**显式承认**一条业务规则不在模型内表达（例如外部规则表、第三方引擎），而不是把它悄悄塞进 `policy` 或省略。语义（见[演进决策](language-evolution-policy.md)第 5.2 节）：

- 后面必须跟一个非空字符串理由（否则 `MORVA1032`），可选的 `{ ... }` 正文与 `implementation_hint` 一样被跳过，不进入求值。
- 包裹它的 `requires`/`ensures`/`invariant`/`effects` 照常检查。
- `check` 对每条 opaque 报 `MORVA5003` warning（关键声明），`--strict` 下变为 error；`inspect` 在未建模摘要里单列 `opaque rules`，JSON 给出 `opaque_rule_count` 与每条的理由和位置。
- 任何 run 到含 opaque 的 action（包括作为 dispatch 候选）的 scenario，在任何模式下都以 `MORVA4005` 失败，不会给出 PASS。不运行该 action 的 scenario 不受影响。
- opaque 不是"还没实现的语法"的倾倒场：能用现有语法写出的规则不应写成 opaque。

字符串理由支持任意 UTF-8 文本，转义只有 `\"`、`\\`、`\n`、`\t`（其他转义 `MORVA1031`），必须在同一行闭合（`MORVA1030`）。

## 7. 名称规则

- 声明、字段、参数和 enum member 在各自检查范围内必须唯一。
- 名称按模块解析，规则见第 2 节；同一模块内（包括其中的兼容容器）同名类型是歧义。
- action（含 dispatch）与 scenario 名必须各自在所属模块内唯一。
- 语言关键字、行为关键字和 Boolean 字面量不能用作普通声明名。
- `given`、`run`、`expect` 是 scenario 项开头的上下文关键字，在其他名称位置可合法使用。

## 8. 模拟语义

模拟仅解释直接 entity 字段状态，值为 enum、Boolean、Integer、Decimal 或 Money。状态不跨 scenario 保存。所有读取都要求此前由 given 或 effect 初始化。

Effects 按源码顺序在前态的试算副本上生效，Integer `+=/-=` 使用 checked arithmetic。动作是原子的：只有 requires、effects、不变量和 ensures 全部通过才提交。

报告区分三种状态：

- **前态**（`initial`）：given 建立的状态。
- **尝试状态**（`state` 与 `changes`）：运行停止时的试算结果，失败时只作诊断轨迹。
- **已提交状态**（`committed_state()`）：成功时为后态；业务失败时等于失败那一步的前态；given 失败时不存在。后续步骤只能读取它，不能读取失败轨迹。

多步 scenario 中，每一步都在上一步已提交状态的副本上试算，`steps` 按顺序记录每一步的执行 action、阶段、变更、结果和已提交状态快照。遇到第一个未提交的步骤（rejected 或 expectation_failed）即停止，后续 run 不执行；`failed_step()` 与失败信息中的 `step` 给出这一步的序号（从 1 起）。顶层 `phases` 为 givens 加上最后尝试的那一步，`changes` 为所有步骤的变更，`action` 为最后尝试的步骤所执行的 action。单个 run 的 scenario 只有一步，其余报告字段与此前一致。

结果分类（`outcome`）：`committed`；`rejected`（前置、溢出、不变量或后置失败，整体回滚）；`expectation_failed`（动作已提交，只是 scenario `expect` 未命中，属于测试断言失败而非业务失败）；`invalid_scenario`（given 无法建立前态）。所有结果都不写入外部系统。

## 9. 不受支持的语法/语义

当前不支持字符串的大小比较与拼接等操作、`&&` 逻辑运算、内建函数以外的函数调用、换汇、结果为 Decimal 的除法、嵌套对象构造、跨文件重开同一模块、import 再导出、递归项目发现、manifest、flow 执行、`event` 容器执行（可执行的事件分派用 `dispatch`）、run 之间注入新输入、`List<Entity>` 以外的集合和对列表的写入、分组键作为值输出、时刻与时长类型（时刻用 Integer epoch 秒）、幂等条目过期、重试执行、IO 或通用代码块。checked-semantics 协议 v1 只接受单个文件，不投影多文件项目。

## 10. 稳定性说明

v0.1 仍属实验阶段。现有示例、测试覆盖的语法、诊断代码和 CLI 契约应视为受保护行为；未被强类型 AST 和测试覆盖的兼容文本不能视为稳定语言承诺。
