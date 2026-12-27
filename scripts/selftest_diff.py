#!/usr/bin/env python3
"""对比两份 `fluxhub_selftest` 的 JSON，判定「双宿主等价」。

用法：
    python3 scripts/selftest_diff.py linux.json windows.json [--json]

退出码：0 = 只有白名单字段不同；1 = 出现非白名单差异或字段缺失。

为什么要有白名单，而不是「全部逐字段相同」：
    `arch`、`os`、`platform`、`renderer`、`state_dir`、`capabilities.crash_report`
    这六项**本来就该不同**。早先文档里写「除三个字段外全同」，第一台 Windows 机
    跑下来就会报一堆假差异，然后人就开始无视这个矩阵——那还不如不做。
    ALLOWED 是唯一事实来源，`docs/p3-windows-acceptance.md` 直接引用它。
"""

from __future__ import annotations

import json
import pathlib
import sys

# 允许不同的字段（点分路径）。其余任何一个不一致，都算矩阵不通过。
ALLOWED = {
    "arch",
    "os",
    "platform",
    "renderer",
    "state_dir",
    "capabilities.crash_report",
}


def flatten(value, prefix=""):
    """把嵌套 JSON 摊平成 {点分路径: 叶子值}；列表整体当叶子，不按下标展开。"""
    out = {}
    if isinstance(value, dict):
        for k, v in value.items():
            out.update(flatten(v, f"{prefix}.{k}" if prefix else k))
    else:
        out[prefix] = value
    return out


def short(value, limit=64):
    text = json.dumps(value, ensure_ascii=False, sort_keys=True)
    return text if len(text) <= limit else text[: limit - 3] + "..."


def main(argv):
    as_json = "--json" in argv
    paths = [a for a in argv[1:] if not a.startswith("--")]
    if len(paths) != 2:
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        return 2

    loaded = []
    for p in paths:
        path = pathlib.Path(p)
        try:
            loaded.append(json.loads(path.read_text(encoding="utf-8")))
        except (OSError, json.JSONDecodeError) as exc:
            print(f"读不了 {path}：{exc}", file=sys.stderr)
            return 2
    left, right = loaded

    a = flatten(left)
    b = flatten(right)
    # 顶层字段集合必须先一致：形状变了说明 bin 改了协议，diff 结论就没意义。
    mismatch = []
    expected = []
    for key in sorted(set(a) | set(b)):
        if key not in a or key not in b:
            side = "左" if key not in a else "右"
            mismatch.append((key, f"{side}侧缺失", short(a.get(key)), short(b.get(key))))
        elif a[key] == b[key]:
            continue
        elif key in ALLOWED:
            expected.append((key, short(a[key]), short(b[key])))
        else:
            mismatch.append((key, "值不同", short(a[key]), short(b[key])))

    verdict = "PASS" if not mismatch else "FAIL"
    if as_json:
        print(
            json.dumps(
                {
                    "verdict": verdict,
                    "allowed_diff": [
                        {"field": k, "left": l, "right": r} for k, l, r in expected
                    ],
                    "mismatch": [
                        {"field": k, "kind": kind, "left": l, "right": r}
                        for k, kind, l, r in mismatch
                    ],
                    "left": paths[0],
                    "right": paths[1],
                },
                ensure_ascii=False,
                indent=2,
            )
        )
    else:
        print(f"白名单差异（预期内，{len(expected)} 项）：")
        for k, l, r in expected:
            print(f"  {k}: {l}  ->  {r}")
        if not expected:
            print("  （无）")
        print(f"\n非白名单差异（{len(mismatch)} 项）：")
        for k, kind, l, r in mismatch:
            print(f"  {k} [{kind}]  {l}  vs  {r}")
        if not mismatch:
            print("  （无）")
        print(f"\n结论：{verdict}")
    return 0 if verdict == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
