# -*- coding: utf-8 -*-
"""§429 追加到 port-plan.md。"""

import io

SECTION = '''
## §429 报错信息链的两处修复（回放分叉步数 / 节目里的容量错误）

§428 修完头槌之后顺带发现的两条，都在**报错信息**上 —— 而这两条恰好决定了"下次能不能一眼看懂"。

### 429.1 回放分叉报的是**动作下标**，不是记录下标

现场：`importReplay` 报「第 **7** 步分叉（前 **96** 步一致）」—— 两个数字自相矛盾。

根因：`K_PLAY | K_END_TURN` 分支里

```rust
let index = if kind == K_PLAY { env_action_index_for_play(a, b) } else { … };
```

这个 `index` 是**动作表下标**，它把外围循环的记录下标 `index` **遮蔽**了 —— 于是
`session_clear_replay(checked, (index + 1) as i32)` 报出去的是"动作表里的第几条 + 1"，
而 `checked` 是真实的记录条数。

修法：改名 `action_index`，报错/返回一律用**记录**下标。修完之后同一份脚本报
**「第 97 步分叉（前 96 步一致）」** —— 96 + 1 = 97，自洽。

判据 `a_divergence_reports_the_record_index`：导出 → 篡掉某条 `play` 的战斗哈希 → 回放，
断言 `code == diverged == 记录序号`、`checked == 记录序号 - 1`。
**负控**：把报错改回 `action_index + 1`，它当场红（报 1 而应为 5）。

### 429.2 节目里抛的容量错误说不出**哪个容器**满了

`StepCause::capacity_code` 认 `BattleError::Capacity`、`Turn(…Capacity)`、
`Play(PlayError::Capacity)` —— 但**节目里**抛的容量错误外面还包着一层
`PlayError::Effect`，落在 `_ => None`：

```
ExecError::Capacity(Full(ChoiceOptions))
  → PlayError::Effect(…)
    → BattleError::Play(…)
      → StepCause::Script + play_code 14(Effect)
        → 报 "StepThrew(Script:Effect)"     ← 最有用的那一半（容器名）丢了
```

修法两处：

1. `battle.rs` 补上 `Play(PlayError::Effect(ExecError::Capacity(failure))` 这一支；
   顺带把裸 `14` 变成具名常量 `PLAY_CODE_EFFECT`（同一个数字原来散落在两处）；
2. 名字拼接抽成纯函数 `step_problem_name(problem, cause, container_code, step_code)`，
   并把 `capacity_problem_text`（一张**静态表**，`ChoiceOptions` 就没写进去 ⇒ 回落成
   `StepThrew(Capacity)`）换成**直接格式化** `StepThrew(Capacity:<容器>)` —— 表少一项就少一半信息，
   这种形状不该再留。

三种形状现在是：

| 场景 | 名字 |
|---|---|
| 直接的容量错误 | `StepThrew(Capacity:ChoiceOptions)` |
| **节目里**抛的容量错误 | `StepThrew(Script:Effect:ChoiceOptions)` |
| 非容量错误 | `StepThrew(Script:Refused(Entangled))` |

判据 `a_step_failure_names_its_family_code_and_container`：四种形状逐条断言（含"只有家族时
不下假的代号"）。⚠️ 这条测试**当场抓到** `capacity_problem_text` 缺 `ChoiceOptions` 这件事。

### 429.3 数字

闸门 **62**；内核 819 + 233 + **216**；wasm 1,394,770 B；`coverage-matrix` 957 行 / 1270 条测试。

### 429.4 还欠

* §428.5 的另一半仍在：**节目抛错 ⇒ 已入队的伤害丢失**（这是正确语义 —— 节目中断 ——
  但玩家看到的是"这张牌什么都没做"）。要不要改成"先 drain 已入队的效果，再报错"是个
  **语义决定**，不是 bug 修复；现在至少报错名里能看出是哪个容器了。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §429" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §429")
