# 静态推理与单步证明

> 范围：DKS-1642（区间与线性推理）、DKS-1643（单步证明）。Sun 于 2026-12-22 批准。

打个比方：`simulate` 是试车，只对开过的路线负责；`prove` 是查图纸，对一次动作的所有取值负责，但只管一步。

## 1. 用法

```sh
morva prove examples/wallet-debit.morva          # 全部 action
morva prove examples/wallet-debit.morva Freeze   # 只看一个
```

每条规则（entity `invariant`、action `invariant`、`ensures`、lifecycle 迁移）得到一个结论：

| 结论 | 含义 |
|---|---|
| `PROVED` | 从任何合法状态出发，只要通过 `requires`，执行一次后规则一定成立 |
| `COUNTEREXAMPLE` | 找到一组具体取值使规则不成立，并已用模拟器的求值代码重放确认 |
| `UNKNOWN` | 既没证明也没推翻，附原因 |
| `UNREACHABLE` | 没有任何合法状态能通过 `requires`，这个动作永远执行不了 |

全部 `PROVED` 时退出码为 0，否则为 1。

## 2. “已证明”究竟说了什么

模拟器在规则不成立时会整步回滚，所以已提交状态本来就满足规则。`prove` 回答的是另一个问题：**前置条件是否足够强，使最后那道检查永远不必拦截**。真实代码若只照着 `requires` 写，没有事后回滚，缺的就是这一层。

结论成立的前提：

- 执行前，参数的 entity invariant 都成立，所有字段都有值。
- 不同的 entity 参数是不同的实例（与 `run` 的规则一致）。同一个账户同时作为转出方和转入方，不在结论之内。
- 计算没有超出数值范围（64 位整数、Decimal 精度、日期范围）。超出时该步本来就被拒绝。

结论**不**包括：多步之后能否到达某个状态、并发、幂等键的重放判断、dispatch 是否恰好选中一个 action，以及真实代码是否照模型实现。最后一项仍靠验收测试。

## 3. 能推理什么

| 写法 | 处理 |
|---|---|
| 比较、`+ -`、乘常数、`!`、`\|\|`、`min`/`max` | 精确 |
| `div_floor/ceil/trunc/half_up`，除数为常数 | 精确 |
| `div_half_even`，除数为常数 | 只用“误差不超过一半”，平局规则不参与 |
| enum、Boolean、String/ID 相等、Date、`add_days`、`days_between` | 精确 |
| 变量 × 变量、变量除数、`prorate_*`、`business_date`、列表聚合与量词 | 不推导任何事实，视为可取任意值 |
| `opaque` | 该 action 的全部结论为 `UNKNOWN` |

“视为可取任意值”保证两件事：不会从非线性表达式得出事实（[演进决策](language-evolution-policy.md)第 4.2 节的红线不变）；与它无关的规则仍可以被证明。反例允许出现在含非线性算术的 action 里，因为它由模拟器用具体数值确认，不是推导出来的。

## 4. 做法

- `encode.rs` 把已检查的表达式翻译成线性约束，翻译只会放宽，不会收紧。
- `linear.rs` 判断约束是否有解：等式代入，再做 Fourier–Motzkin 消元，整数变量的边界取整；析取按需要拆分。全部用精确分数，溢出或超过步数上限即返回“未知”。没有第三方依赖，结果与机器速度无关。
- `prove.rs` 把“前提成立且规则不成立”交给它：无解即 `PROVED`；有解则换成具体取值，用模拟器的求值代码重放，确认后才报反例。
- `check` 用同一套推理判断同一状态内的谓词能否同时成立，不能则报 `MORVA2018`。

可信度检查：`linear.rs` 与随机小题的穷举结果对照；`prove.rs` 把随机 action 的“已证明”结论与所有小取值的模拟结果对照。

## 5. 试点：钱包扣款

对智慧库 `specs/finance/wallet/debit.morva`（0.2.0）运行：

- “可用余额不为负”：`PROVED`。
- “冻结余额不为负”：`COUNTEREXAMPLE`。金额为 -1 时，三条前置条件都能通过，冻结变成 -1、可用反而加 1。规格没有写明金额必须为正。

补上 `requires r.amount > 0` 与 `requires r.fee >= 0` 后两条都是 `PROVED`；去掉余额检查则“可用余额不为负”立刻得到反例。`examples/wallet-debit.morva` 是补全后的写法，`tests/prove.rs` 逐条去掉前置条件并要求得到反例。
