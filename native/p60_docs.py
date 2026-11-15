# -*- coding: utf-8 -*-
"""§418 追加到 port-plan.md。"""

import io

SECTION = '''
## §418 「老大能分裂，分裂出来的大史莱姆不分裂」—— 出生时的状态

玩家原话：「史莱姆老大能够分裂，但是分裂出来的大史莱姆不分裂」。

### 418.1 根因：**出生**和**开战**是两条路，只有一条会挂状态

`Monsters[].StartingStatuses` 一直只在**开战**时应用（`build_session_at` →
`apply_starting_statuses`，§175.2）。战斗中"出生"走 `node.createCombatant`，它造的是一个
**只有 id + 血量**的裸战斗员：

```
DUMP acid_slime_l#000000 hp=60/60 statuses=[]
DUMP spike_slime_l#000001 hp=60/60 statuses=[]
```

于是 Boss 分裂出来的两只 L **没有** `standard.split_*_l` —— 它们再也不会分裂。链在第一级之后断掉，
而界面看起来一切正常（这正是这个 bug 难发现的形状）。

### 418.2 修法：节点自己带 `Statuses`，形状与 `StartingStatuses` **相同**

* `node.createCombatant` 多一个可选字段 `Statuses`：**条目列表**
  `[{StatusDefinitionId: {value: id}, Stacks: n}, …]` —— 与遭遇记录里那份**一模一样**；
* 内核按 `EffectRequest::ApplyStatus` + 帧续延挂上去（与卡牌/敌动作同一条路，不另写"加状态"）；
* 内容在每个出生点把它写全；M 史莱姆补两条 `standard.split_spike_m` / `standard.split_acid_m`
  （半血 → 两只 S，与 L 级同形）。

⚠️ 第一版写的是**串列表**（只有 id），被新闸门当场抓到两件事：
`spike_slime_m` 的 Metallicize 是 **3 层**（串列表只能给 1 层），以及"同一个事实两种形状必然漂"。
改成条目列表之后，闸门可以**逐字段**比。

### 418.3 判据（三层，缺一层就假绿）

1. **内容闸门** `sts_content_check [7c] spawn statuses`：每个 `createCombatant` 的 `Statuses`
   必须**等于** `Monsters[DefinitionId].StartingStatuses`（id **与层数**）；反过来，带起始状态的怪
   在出生点漏写也红；名字带 `split` 的状态必须真的"2 create + 1 destroy"，否则"写着但不生效"。
2. **内核**（`host.rs`）：`a_large_slime_splits_at_half_health_with_its_current_hp` 现在跑**四级** ——
   L(spike)/L(acid) → M → S，并断言孩子**自己带着**下一级的状态。
3. **真实战斗**（`rd-wasm`）：`the_whole_slime_chain_runs_in_a_real_fight` 从 `enc_slime_boss` 开局，
   用**真实伤害**把每一级打到半血，逐级断言名单：

```
after boss split: acid_slime_l 60/60 [split_acid_l] | spike_slime_l 60/60 [split_spike_l]
after L split   : 2× acid_slime_m 30/30 [spore_cloud, split_acid_m]
after M split   : 2× acid_slime_s 15/15 []
```

### 418.4 顺带抓出来的四件事（都不是猜的，都是闸门红的）

1. **`step_end_turn` 的跳数上限用的是开局静态名单**：`plan.enemies.len() + 2`。Boss 战开战只有
   1 只 ⇒ 上限 3 跳；分裂到 4 只之后一个回合需要 4 跳 ⇒ "结束回合被拒绝"、整场卡死
   （`every_boss_fight_stays_playable_including_summons` 在第 24 轮抓到）。
   改成按**现在活着的**战斗员算（它只是防死循环的护栏）。
2. **`enc_lagavulin_awake` 是声明过的变体**（唯一差别就是"没有 `lagavulin_asleep`"）。我第一版把
   遭遇内联记录一律同步成名册，把这条变体改坏了 —— `the_ambush_lagavulin_starts_awake_with_siphon_soul`
   当场红。同步必须跳过 `INV_EVENT_VARIANTS`。
3. **5 条 UI 闸门变红**：`assets/manifest.ts` 是从内容生成的（状态 149 → 151），忘了重跑
   `native/build_assets.py`。**生成物不是源码，改内容就要重跑生成器**。
4. **槽位夹具的前提被打破**：分裂是 `destroyCombatant` + 两个 `createCombatant`，父体**移出**名册，
   后面的人前移一格（§178 的设计）。夹具原来"打最低槽位的敌人"，在会分裂的遭遇里必然让存活者换槽位。
   改成打**最后一个**（它后面没人，孩子拿新槽位）—— 这样"没有重新编号"这条断言才是它本来的意思。

另外：`zh.ts` 里 L 级分裂的中文写着"**死亡时**分裂"，而机制是**半血**触发（`DamageTaken` +
`currentHealth*2 <= maxHealth`）。两句一起改对，并补上 M 级的两条。

### 418.5 对玩家的影响（诚实说）

* 链现在完整：**Boss → 2×L → 2×M → 2×S**（每级半血触发，孩子带当前血量）。
* ⚠️ **这一版的内容指纹变了**（`42fc54d5` → `6bfacaa6`），所以**改动之前导出的存档/回放全部会被拒绝**
  （`archive is from another content build`）。这是设计：内容变了，旧局的状态对不上。
  下一份复现材料请在**修好之后的这一版**里导出。
* 分裂会让**后面的敌人前移一格**（§178 的 destroy 语义）。目标选择每帧从快照重读，所以操作是对的，
  但视觉上"你瞄的那只挪位了"是真实存在的观感问题，记在还欠里。

### 418.6 数字

闸门 **58**；状态 **151**（+2）；内容 full **190584 B** / core **152772 B**；wasm **1,381,048 B**；
内核测试 **819 + 233 + 209**；`coverage-matrix` 行数 **959**。

### 418.7 还欠

* `createCombatant.Statuses` 的条目只认 `StatusDefinitionId` / `Stacks` / `DurationTurns` / `Charges`，
  **没有** `Asc` 升档列表（`StartingStatuses` 有）。今天没有出生带升档的怪。
* 出生点必须手写 `Statuses`（内容侧重复一次），靠 [7c] 闸门钉住。更彻底的做法是构建期把
  `Monsters[].StartingStatuses` **注入**每个出生点 —— 那样只有一个真相，但编译器就要改程序树。
* 分裂/召唤之后槽位前移（见 418.5）。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §418" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §418")
