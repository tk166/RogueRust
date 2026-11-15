# -*- coding: utf-8 -*-
"""§418：给两条新的 M 级分裂补中文（并修掉 L 级那句"死亡时"—— 实际是**半血**触发）。

`zh.ts` 是 `native/build_zh_i18n.py` 的**生成物**，所以两边都要改：生成器的表 + 生成物本身
（这台机器跑生成器要联网抓 spire-archive，闸门不该依赖网络）。
"""

import io

PAIRS = [
    # 表里那一行（生成器）
    (
        "native/build_zh_i18n.py",
        """    'standard.split_acid_l': ('分裂：大型酸液', '死亡时分裂成两只中型酸液史莱姆。'),
    'standard.split_spike_l': ('分裂：大型尖刺', '死亡时分裂成两只中型尖刺史莱姆。'),""",
        """    'standard.split_acid_l': ('分裂：大型酸液', '生命降到一半或以下时，分裂成两只中型酸液史莱姆（各带当前生命）。'),
    'standard.split_acid_m': ('分裂：中型酸液', '生命降到一半或以下时，分裂成两只小型酸液史莱姆（各带当前生命）。'),
    'standard.split_spike_l': ('分裂：大型尖刺', '生命降到一半或以下时，分裂成两只中型尖刺史莱姆（各带当前生命）。'),
    'standard.split_spike_m': ('分裂：中型尖刺', '生命降到一半或以下时，分裂成两只小型尖刺史莱姆（各带当前生命）。'),""",
    ),
    # 生成物
    (
        "web-next/src/i18n/zh.ts",
        """  "standard.split_acid_l": {
   "name": "分裂：大型酸液",
   "text": "死亡时分裂成两只中型酸液史莱姆。"
  },
  "standard.split_spike_l": {
   "name": "分裂：大型尖刺",
   "text": "死亡时分裂成两只中型尖刺史莱姆。"
  },""",
        """  "standard.split_acid_l": {
   "name": "分裂：大型酸液",
   "text": "生命降到一半或以下时，分裂成两只中型酸液史莱姆（各带当前生命）。"
  },
  "standard.split_acid_m": {
   "name": "分裂：中型酸液",
   "text": "生命降到一半或以下时，分裂成两只小型酸液史莱姆（各带当前生命）。"
  },
  "standard.split_spike_l": {
   "name": "分裂：大型尖刺",
   "text": "生命降到一半或以下时，分裂成两只中型尖刺史莱姆（各带当前生命）。"
  },
  "standard.split_spike_m": {
   "name": "分裂：中型尖刺",
   "text": "生命降到一半或以下时，分裂成两只小型尖刺史莱姆（各带当前生命）。"
  },""",
    ),
]

for path, old, new in PAIRS:
    src = io.open(path, encoding="utf-8").read()
    assert src.count(old) == 1, (path, src.count(old))
    io.open(path, "w", encoding="utf-8", newline="\n").write(src.replace(old, new))
    print("ok", path)
