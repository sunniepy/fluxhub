#!/usr/bin/env python3
"""把前端 perf.report（单行 JSON）转成表格 + 与基线比对 + 基线落盘。

用法：
    perf_report.py <report.json> [--profile debug|release] [--backend 名称] [--update]

    --profile  基线文件按 profile 分开（debug → perf-ui-baseline.json，
               release → perf-ui-baseline.release.json）。数字差一个量级，
               写同一份就是互相覆盖。
    --backend  采样环境标识，如 xvfb-llvmpipe / real-:0-software-paint。
               后端不同**不比对**：Xvfb 软渲染的 20Hz 与真机 :0 关合成的数字
               不是同一个测量对象，硬比只会得到「关合成后 p95 失效」这种假结论。
    --update   重新立基线（覆盖），不判失败。

为什么是「比基线」而不是绝对阈值：离屏 Xvfb + llvmpipe 软渲染的 rAF 只有 ~20Hz，
任何按 16.7ms 写死的阈值都必然红。护栏要看的是**同机同环境同后端**的相对变化。
"""
import json
import os
import pathlib
import platform
import sys
import time

RATIO_LIMIT = 1.5
STALE_DAYS = 30
LABEL = {
    "idle": "空载（无操作）",
    "scroll": "滚动重排",
    "theme": "主题切换",
}


def docs_dir() -> pathlib.Path:
    """基线目录。`FH_PERF_DOCS` 只给门禁测试用（写到临时目录，不碰真基线）。"""
    override = os.environ.get("FH_PERF_DOCS")
    if override:
        return pathlib.Path(override)
    return pathlib.Path(__file__).resolve().parent.parent / "docs"


def baseline_path(profile: str) -> pathlib.Path:
    name = "perf-ui-baseline.release.json" if profile == "release" else "perf-ui-baseline.json"
    return docs_dir() / name


def cpu_model() -> str | None:
    try:
        raw = pathlib.Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return None
    for key in ("model name", "Hardware", "Processor", "CPU part"):
        for line in raw.splitlines():
            k, _, v = line.partition(":")
            if k.strip().lower() == key.lower() and v.strip():
                return v.strip()
    return None


def drm_driver() -> str | None:
    try:
        return pathlib.Path("/sys/class/drm/card0/device/driver").resolve().name
    except OSError:
        return None


def machine(profile: str, backend: str) -> dict:
    """基线指纹。没有它，换机器后无法判断「是我改坏了还是机器不同」。"""
    return {
        "profile": profile,
        "backend": backend,
        "uname": platform.platform(),
        "cpu": cpu_model(),
        "drm": drm_driver(),
        "python": platform.python_version(),
    }


def main() -> int:
    args = [a for a in sys.argv[1:]]
    if not args:
        print("用法：perf_report.py <report.json> [--profile debug|release] [--backend 名称] [--update]", file=sys.stderr)
        return 64

    def opt(name: str, default: str) -> str:
        if name in args:
            i = args.index(name)
            if i + 1 < len(args):
                return args[i + 1]
        return default

    report_path = args[0]
    profile = opt("--profile", "debug")
    if profile not in ("debug", "release"):
        print(f"--profile 只能是 debug / release，收到 {profile}", file=sys.stderr)
        return 64
    backend = opt("--backend", "unknown")
    update = "--update" in args

    report = json.loads(pathlib.Path(report_path).read_text(encoding="utf-8"))
    rows = report.get("scenarios", [])
    if not rows:
        print("报告里没有场景数据", file=sys.stderr)
        return 65

    path = baseline_path(profile)
    mode = report.get("mode", "timer")
    base = {}
    skip_reason = ""
    if path.exists() and not update:
        try:
            old = json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            print(f"基线文件损坏，忽略：{exc}", file=sys.stderr)
            old = {}
        if old:
            old_backend = (old.get("machine") or {}).get("backend")
            if old.get("mode") != mode:
                skip_reason = f"基线 mode={old.get('mode')} 与本次 {mode} 不同"
            elif old_backend and old_backend != backend:
                skip_reason = f"基线 backend={old_backend} 与本次 {backend} 不同（不同后端不可比）"
            if skip_reason:
                print(f"跳过比对：{skip_reason}")
            else:
                if not old_backend:
                    print("提示：基线没有 backend 指纹（旧格式），按同后端比对；建议 --update 补齐")
                base = {r["name"]: r for r in old.get("scenarios", [])}
                age_days = (time.time() * 1000 - old.get("at", 0)) / 86_400_000
                if age_days > STALE_DAYS:
                    print(f"提示：基线已 {age_days:.0f} 天未更新（{path.name}），可能过期，建议 --update")
                old_uname = (old.get("machine") or {}).get("uname")
                if old_uname and old_uname != platform.platform():
                    print(f"提示：基线来自另一台机器（{old_uname}），跨机数字不可比，建议 --update")

    print(f"── 前端采样（profile={profile} mode={mode} backend={backend} viewport={report.get('viewport')}）")
    print(f"{'场景':<14}{'帧数':>5}{'p50':>7}{'p95':>7}{'max':>7}{'基线p95':>9}{'倍数':>7}  判定")
    bad = []
    for r in rows:
        name = r["name"]
        old = base.get(name)
        ratio = (r["p95"] / old["p95"]) if old and old.get("p95") else None
        ok = ratio is None or ratio <= RATIO_LIMIT
        if not ok:
            bad.append(f"{LABEL.get(name, name)} p95 {r['p95']}ms = 基线 {old['p95']}ms 的 {ratio:.2f}×")
        print(
            f"{LABEL.get(name, name):<14}{r['frames']:>5}{r['p50']:>7.1f}{r['p95']:>7.1f}"
            f"{r['max']:>7.1f}{(old['p95'] if old else '-'):>9}"
            f"{(f'{ratio:.2f}x' if ratio else '-'):>7}  {'ok' if ok else 'FAIL'}"
        )

    if update or not path.exists():
        payload = dict(report)
        payload["unit"] = "ms"
        payload["ratio_limit"] = RATIO_LIMIT
        payload["profile"] = profile
        payload["machine"] = machine(profile, backend)
        if not payload.get("at"):
            payload["at"] = int(time.time() * 1000)
        payload["note"] = (
            "同一 profile + 同一 backend 才可比；换机器/换渲染后端请 --update 重立基线。"
            "profile 与 backend 见 machine 字段。"
        )
        path.write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print(f"已写入基线 {path}")
    elif skip_reason:
        # 口径不同就不写：否则「跳过比对」会顺手把另一后端的基线覆盖掉，
        # 下次拿同一后端来比时基线已经不见了。
        print(f"未覆盖 {path}：{skip_reason}。确实要换口径请显式加 --update")
    else:
        print(f"比对基线 {path}（阈值 {RATIO_LIMIT}×）")

    if bad:
        print("前端性能门禁未通过：\n  " + "\n  ".join(bad), file=sys.stderr)
        return 1
    print("前端性能门禁通过")
    return 0


if __name__ == "__main__":
    sys.exit(main())
