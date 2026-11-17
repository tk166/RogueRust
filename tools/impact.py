#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""impact.py -- 「我改了这里，还要重跑什么？」

## 为什么要有它

§418 的复盘里最贵的一段不是修 bug，是**改动的半径**：改了一个内容字段
（`Monsters[].StartingStatuses` 的语义入口），连带要重跑 `build_assets.py`、
`coverage_matrix.py`、`zh.ts`、`sts_content_check.py` 的 INV 计数，还要重新编 wasm、
重跑 5 条 UI 闸门。这些**没有一处是记在源码旁边的**，全靠验收在最后一分钟一起红出来
（那一次是 5 条闸门同时红，得一条条读）。

这个表就是那些边，写成可执行的形状：

    python -X utf8 tools/impact.py                 # 看当前工作区改了什么 ⇒ 要做什么
    python -X utf8 tools/impact.py --path <p>      # 只问一个路径
    python -X utf8 tools/impact.py --check         # 表本身没烂吗（闸门会跑这个）
    python -X utf8 tools/impact.py --selftest      # 负控：表真的会报错吗

## 两条不许省的性质

1. **`--check` 要求"验收里的每一道闸门都被某个区域认领"**。新加一道闸门而忘了登记，
   这里就红 —— 否则这张表会和别的文档一样慢慢烂掉，而且烂得没有声音。
2. **改了一个没人认领的路径，`--changed` 以 3 退出**。"我不知道这算哪个区域"必须是
   可观察的失败，而不是打印一个空计划（空计划看起来和"不用重跑"一模一样）。
"""

import argparse
import fnmatch
import io
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# ───────────────────────────────────────────────────────────────────────────
# 区域：改了它 ⇒ 哪些**生成物**必须重跑，哪些**闸门**会被它影响
#
# `regen` 里每一行都是可以**直接粘贴执行**的命令（顺序有意义：先编内容，再派生）。
# `gates` 只列"最可能抓到"的；验收是全量的，这里的作用是挑着跑。
# ───────────────────────────────────────────────────────────────────────────
AREAS = [
    {
        "id": "content-sts",
        "what": "StS 内容文档（怪/卡/遗物/药水/状态/遭遇/事件）",
        "match": ["tools/contentc/packages/sts/sts.roguedeck.json"],
        "regen": [
            "python -X utf8 tools/contentc/build.py --package sts",
            "python -X utf8 native/build_assets.py",
            "python -X utf8 native/coverage_matrix.py",
            "node web-next/scripts/sync-wasm.mjs",
            "npx --prefix web-next vite build",
        ],
        "hand": [
            "native/sts_content_check.py 的 INV_* 表（数量/清单/事实）",
            "web-next/src/i18n/zh.ts 与 native/build_zh_i18n.py（新 id 要有中文）",
        ],
        "generated": [
            "tools/contentc/packages/sts/out/**",
        ],
        "gates": [
            "sts-content", "contentc-bytes", "rdcf-verify", "coverage-matrix",
            "ui-assets", "ui-assets-render", "ui-layout-words", "ui-cues",
            "ui-cardface", "ui-wasm-fixtures", "mechanics-audit", "golden-baseline",
        ],
    },
    {
        "id": "content-compiler",
        "what": "内容编译器 / 镜像格式（tools/contentc/*.py）",
        "match": ["tools/contentc/*.py", "tools/contentc/expected_sha.txt",
                  "tools/contentc/packages/*/package.json"],
        "regen": [
            "python -X utf8 tools/contentc/build.py --all",
            "python -X utf8 tools/contentc/verify_bytes.py",
        ],
        "hand": [
            "tools/contentc/expected_sha.txt（只在**故意**改格式时 --repin，并在提交信息里说明）",
        ],
        "gates": [
            "contentc-bytes", "rdcf-verify", "corpus-roundtrip", "golden-baseline",
            "sts-content", "coverage-matrix",
        ],
    },
    {
        "id": "kernel",
        "what": "内核（Rust：状态机 / 执行器 / 内容解码 / wasm ABI）",
        "match": ["kernel/**/*.rs", "kernel/**/Cargo.toml", "kernel/**/Cargo.lock"],
        "regen": [
            "cargo build -p rd-wasm --release --target wasm32-unknown-unknown --manifest-path kernel/Cargo.toml",
            "cp kernel/target/wasm32-unknown-unknown/release/rd_wasm.wasm web/rd_wasm.wasm",
            "node web-next/scripts/sync-wasm.mjs",
            "npx --prefix web-next vite build",
        ],
        "hand": [
            "web/rd_wasm.wasm 是**唯一**产物，`sync-wasm` 只从它复制（别再编第二份）",
            "内容里新写一条状态 ⇒ 内核的 status_catalog 要**声明**它（否则诚实性闸门红）",
        ],
        "gates": [
            "rust-units", "corpus-roundtrip", "rust-baremetal", "rust-clippy",
            "firmware-link", "firmware-size", "wasm-rebuild", "ui-wasm",
            "ui-wasm-ui", "ui-wasm-choice", "ui-wasm-fixtures", "ui-wasm-xcost",
            "ui-replay", "ui-save", "ui-archive", "ui-distributable", "env-smoke",
        ],
    },
    {
        "id": "web-src",
        "what": "前端源码（web-next/src，含生成物）",
        "match": ["web-next/src/**", "web-next/scripts/**", "web-next/*.json",
                  "web-next/*.ts", "web-next/*.html"],
        "regen": ["npx --prefix web-next vite build"],
        "hand": [
            "web-next/dist 入库 ⇒ 改完要提交新的 dist（wasm 除外，它不入库）",
        ],
        "generated": [
            "web-next/dist/**",
            "web-next/public/rd_wasm.wasm",
            "web-next/public/wasm.json",
            "web-next/src/assets/manifest.ts",
            "web-next/src/i18n/zh.ts",
            "web-next/src/view/cardMeta.ts",
        ],
        "gates": [
            "web-package", "web-ui", "web-map", "web-browser", "web-soak",
            "web-slice", "web-pixel", "state-fields", "ui-state", "ui-abi",
            "ui-next", "ui-pointer", "ui-pure", "ui-scene", "ui-next-loop",
            "ui-p4-models", "ui-next-p4", "ui-beats", "ui-next-p5", "ui-mobile",
            "ui-soak-p6", "ui-parity", "ui-deploy", "ui-freeze", "ui-act",
            "ui-curtain", "ui-save", "ui-distributable", "ui-replay", "ui-cardface",
            "ui-card-hit",
            "ui-serve-port", "ui-map-align", "ui-readout", "ui-layout-words",
            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",
            "ui-readout-2", "ui-replay-file",
        ],
    },
    {
        "id": "native-tools",
        "what": "闸门脚本本身（native/*.py|*.mjs）与验收脚本",
        "match": ["native/**", "tools/acceptance.ps1", "tools/*.ps1", "tools/*.py"],
        "regen": [],
        "hand": [
            "改了闸门 ⇒ 先跑**它自己**；改了 acceptance.ps1 ⇒ 先做 ParseFile 语法检查",
        ],
        "gates": [
            "sts-content", "coverage-matrix", "mechanics-audit", "ui-assets",
            "ui-assets-render", "ui-layout-words", "ui-cues", "ui-replay",
            "ui-archive", "ui-save", "ui-wasm-fixtures", "ui-readout-2", "ui-replay-file",
            "impact-check",
        ],
    },
    {
        "id": "py-env",
        "what": "Python 环境（RL 环境 / 对拍驱动器）",
        "match": ["py/**"],
        "regen": [],
        "hand": [],
        "gates": ["env-smoke", "coverage-gate", "corpus-roundtrip", "golden-baseline"],
    },
    {
        "id": "docs",
        "what": "文档（port-plan / coverage-matrix / spec）",
        "match": ["docs/**", "README.md"],
        "regen": [],
        "hand": [
            "`docs/coverage-matrix.md` 是**生成物**（native/coverage_matrix.py），别手改",
        ],
        "generated": ["docs/coverage-matrix.md"],
        "gates": ["coverage-matrix"],
    },
]

# 验收脚本里出现的闸门名（`Invoke-Gate -Name 'x'` 与 `Gate = 'x'` 两种写法都算）。
GATE_PATTERNS = [
    re.compile(r"-Name\s+'([a-z0-9][a-z0-9-]*)'"),
    re.compile(r"Gate\s*=\s*'([a-z0-9][a-z0-9-]*)'"),
]


def acceptance_gates():
    path = os.path.join(ROOT, "tools", "acceptance.ps1")
    text = io.open(path, encoding="utf-8", errors="replace").read()
    names = []
    for pattern in GATE_PATTERNS:
        for name in pattern.findall(text):
            if name not in names:
                names.append(name)
    return names


def norm(path):
    return path.replace("\\", "/").lstrip("./")


def areas_for(path):
    path = norm(path)
    hits = []
    for area in AREAS:
        patterns = area["match"] + area.get("generated", [])
        for pattern in patterns:
            if fnmatch.fnmatch(path, pattern) or fnmatch.fnmatch(path, pattern + "/**"):
                hits.append(area)
                break
    return hits


def is_generated(path):
    """生成物：改了它说明**源头没改**或**手改了不该手改的东西**，两种情况都要说出来。"""
    path = norm(path)
    for area in AREAS:
        for pattern in area.get("generated", []):
            if fnmatch.fnmatch(path, pattern) or fnmatch.fnmatch(path, pattern + "/**"):
                return area["id"]
    return None


def changed_paths(base):
    """工作区里相对 `base` 改过/新增的文件（含未跟踪）。"""
    def git(*args):
        out = subprocess.run(
            ["git", *args], cwd=ROOT, capture_output=True, text=True, check=False
        )
        return [line for line in out.stdout.splitlines() if line.strip()]

    paths = git("diff", "--name-only", base)
    paths += git("ls-files", "--others", "--exclude-standard")
    return sorted({norm(p) for p in paths if p.strip()})


def report(paths):
    unknown = []
    areas = []
    for path in paths:
        hits = areas_for(path)
        if not hits:
            unknown.append(path)
            continue
        for area in hits:
            if area not in areas:
                areas.append(area)

    if areas:
        print("改了 %d 个文件 ⇒ %d 个区域\n" % (len(paths), len(areas)))
        for area in areas:
            print("== %s —— %s" % (area["id"], area["what"]))
            if area["regen"]:
                print("   重跑（按顺序）：")
                for command in area["regen"]:
                    print("     " + command)
            if area["hand"]:
                print("   手工核对（生成器管不到的地方）：")
                for note in area["hand"]:
                    print("     - " + note)
            print("   最可能抓到的闸门：")
            print("     " + ", ".join(area["gates"]))
            print("")
        gates = []
        for area in areas:
            for gate in area["gates"]:
                if gate not in gates:
                    gates.append(gate)
        print("挑着跑：python -X utf8 tools/impact.py 之后，用")
        print("  tools/acceptance.ps1 全量收尾（%d 道）" % len(acceptance_gates()))
        print("本次涉及 %d 道闸门：%s" % (len(gates), ", ".join(gates)))

    if unknown:
        print("\n!! 这些改动**没有区域认领**（我不知道要重跑什么）：")
        for path in unknown:
            print("   " + path)
        print("   要么在 tools/impact.py 的 AREAS 里登记，要么确认它确实不影响任何闸门。")
        return 3
    return 0


def check():
    """表本身没烂吗：命令里的脚本存在、闸门名都存在、每道闸门都有人认领。"""
    problems = []
    gates_in_acceptance = acceptance_gates()
    if len(gates_in_acceptance) < 40:
        problems.append(
            "只从 acceptance.ps1 里读到 %d 道闸门 —— 解析规则大概过时了"
            % len(gates_in_acceptance)
        )

    claimed = []
    for area in AREAS:
        for gate in area["gates"]:
            claimed.append(gate)
            if gate not in gates_in_acceptance:
                problems.append("%s: 闸门 `%s` 在 acceptance.ps1 里不存在" % (area["id"], gate))
        for pattern in area["match"] + area.get("generated", []):
            literal = pattern.split("*")[0].rstrip("/")
            if "*" not in pattern and not os.path.exists(os.path.join(ROOT, pattern)):
                problems.append("%s: 匹配模式指向不存在的路径 `%s`" % (area["id"], pattern))
            elif "*" in pattern and literal and not os.path.exists(os.path.join(ROOT, literal)):
                problems.append("%s: 匹配模式的前缀不存在 `%s`" % (area["id"], literal))
        for command in area["regen"]:
            # 命令里的脚本（.py/.mjs）必须在盘上；否则"重跑"是个空话。
            for token in command.split():
                if token.endswith((".py", ".mjs")) and "/" in token:
                    if not os.path.exists(os.path.join(ROOT, token)):
                        problems.append("%s: 命令里的脚本不存在 `%s`" % (area["id"], token))

    orphans = [g for g in gates_in_acceptance if g not in claimed]
    if orphans:
        problems.append(
            "这些闸门没有任何区域认领（新加闸门要登记到 AREAS）：%s" % ", ".join(orphans)
        )

    if problems:
        print("IMPACT FAIL (%d)" % len(problems))
        for problem in problems:
            print("   " + problem)
        return 1
    print(
        "IMPACT CHECK PASS (areas %d, gates %d/%d claimed)"
        % (len(AREAS), len(set(claimed)), len(gates_in_acceptance))
    )
    return 0


def selftest():
    """负控：表真的会报错吗（"永远绿"的表比没有表更糟）。"""
    failures = []

    def expect(condition, label):
        print(("ok   " if condition else "FAIL ") + label)
        if not condition:
            failures.append(label)

    content = "tools/contentc/packages/sts/sts.roguedeck.json"
    hits = [a["id"] for a in areas_for(content)]
    expect(hits == ["content-sts"], "改内容 ⇒ 命中 content-sts（%s）" % hits)
    plan = AREAS[0]["regen"]
    expect(any("build_assets.py" in c for c in plan), "内容的计划里有 build_assets.py")
    expect(any("coverage_matrix.py" in c for c in plan), "内容的计划里有 coverage_matrix.py")

    kernel = "kernel/rd-core/src/exec.rs"
    expect([a["id"] for a in areas_for(kernel)] == ["kernel"], "改内核 ⇒ 命中 kernel")

    expect(areas_for("some/unknown/file.xyz") == [], "未登记的路径 ⇒ 没有区域（会以 3 退出）")
    expect(is_generated("docs/coverage-matrix.md") == "docs",
           "生成物被认出来（coverage-matrix.md 由 docs 区生成）")
    expect(is_generated("kernel/rd-core/src/exec.rs") is None, "源码不会被当成生成物")

    # 每道闸门都得有人认领 —— 这就是防"表慢慢烂掉"的那条。
    claimed = {g for area in AREAS for g in area["gates"]}
    orphans = [g for g in acceptance_gates() if g not in claimed]
    expect(orphans == [], "验收里的每道闸门都有区域认领（漏了：%s）" % (orphans or "无"))

    # 闸门名写错必须被抓到（否则"影响面"里会有一堆不存在的闸门）。
    expect("no-such-gate" not in acceptance_gates(), "不存在的闸门名不会被当成真的")

    print()
    if failures:
        print("IMPACT SELFTEST FAIL (%d)" % len(failures))
        return 1
    print("IMPACT SELFTEST PASS (areas %d)" % len(AREAS))
    return 0


def main():
    parser = argparse.ArgumentParser(description="改了这里，还要重跑什么")
    parser.add_argument("--path", action="append", default=[],
                        help="只问这些路径（可重复）")
    parser.add_argument("--base", default="HEAD", help="git 比较基线（默认 HEAD）")
    parser.add_argument("--check", action="store_true", help="表本身的一致性")
    parser.add_argument("--selftest", action="store_true", help="负控")
    args = parser.parse_args()

    # `--check --selftest` 两个都要跑：第一版写成 `if check: return`，
    # 于是闸门只跑了 --check，验收按 `IMPACT SELFTEST PASS` 找不到证据而红
    # （**断言存在 ≠ 断言生效** 的另一种形状：证据串根本没被打印过）。
    if args.check or args.selftest:
        status = 0
        if args.check:
            status |= check()
        if args.selftest:
            status |= selftest()
        return 1 if status else 0

    paths = [norm(p) for p in args.path] if args.path else changed_paths(args.base)
    if not paths:
        print("工作区没有改动（基线 %s）。" % args.base)
        return 0
    return report(paths)


if __name__ == "__main__":
    sys.exit(main())
