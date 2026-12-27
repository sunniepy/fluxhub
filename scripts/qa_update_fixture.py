#!/usr/bin/env python3
"""生成「仓库可更新」QA 场景用的旧版本 .fxp（同 id、低版本、签名合法）。

市场的「可更新」判定是：宿主已装版本 < 本地仓库里的版本。默认仓库与宿主同版本，
市场里可更新数恒为 0；真机验证「更新」按钮需要先装一个同 id 的旧版本包，再让
仓库里的更高版本出现。本脚本从 `plugins/<dir>/flux.plugin.json` 复制清单、只改
`version`（重新算 `sha256:` 签名），打成一个独立 .fxp，不改动 `build/fxp/` 里的仓库包。

用法：
  python3 scripts/qa_update_fixture.py                     # 默认 com.acme.xtream 0.6.0
  python3 scripts/qa_update_fixture.py --plugin acme.xtream --version 0.6.0
  python3 scripts/qa_update_fixture.py --out build/qa
  # 侧载场景：改 id/name，打一个仓库里没有的包（安装后落在「本机已装 · 未上架」）
  python3 scripts/qa_update_fixture.py --plugin acme.xtream --id com.acme.xtream.side --name "XTream 侧载测试" --version 0.7.1
"""
import argparse
import hashlib
import json
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build(
    plugin_dir: Path,
    version: str,
    out_dir: Path,
    new_id: str | None = None,
    new_name: str | None = None,
) -> Path:
    manifest_path = plugin_dir / "flux.plugin.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    orig_id = manifest["id"]
    shop_version = manifest["version"]
    # 只改版本（可选改 id/name 造侧载包），其余字段（权限/运行时/贡献/依赖）与原清单一致；
    # 签名是清单字节的 sha256，改完重算即可（AllowUnsignedDevVerifier 只认这一种自签）。
    manifest["version"] = version
    if new_id:
        manifest["id"] = new_id
    if new_name:
        manifest["name"] = new_name
    pid = manifest["id"]
    manifest_bytes = (
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
    ).encode("utf-8")
    sig = "sha256:" + sha256_hex(manifest_bytes)

    icon_svg = plugin_dir / "icon.svg"
    icon_png = plugin_dir / "icon.png"
    if icon_svg.exists():
        icon_name, icon_bytes = "icon.svg", icon_svg.read_bytes()
    else:
        icon_name, icon_bytes = "icon.png", icon_png.read_bytes()

    out_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_dir / f"{pid}-{version}.fxp"
    with zipfile.ZipFile(out_path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("flux.plugin.json", manifest_bytes)
        z.writestr("flux.plugin.sig", sig)
        z.writestr(icon_name, icon_bytes)
    digest = sha256_hex(out_path.read_bytes())
    print(f"{orig_id} -> {pid}: repo v{shop_version} -> fixture v{version}")
    print(f"  {out_path} ({out_path.stat().st_size} bytes)")
    print(f"  package sha256: {digest}")
    print(f"  signature:      {sig}")
    return out_path


def main() -> None:
    ap = argparse.ArgumentParser(description="生成可更新场景的旧版本 .fxp")
    ap.add_argument("--plugin", default="acme.xtream", help="plugins/ 下的目录名")
    ap.add_argument("--version", default="0.6.0", help="版本号（可更新场景应低于仓库版本）")
    ap.add_argument("--id", default=None, help="改清单 id（造仓库里没有的侧载包）")
    ap.add_argument("--name", default=None, help="改清单显示名（配合 --id）")
    ap.add_argument("--out", default=str(ROOT / "build" / "qa"), help="输出目录")
    args = ap.parse_args()

    plugin_dir = ROOT / "plugins" / args.plugin
    if not (plugin_dir / "flux.plugin.json").exists():
        raise SystemExit(f"找不到插件清单：{plugin_dir / 'flux.plugin.json'}")
    build(plugin_dir, args.version, Path(args.out), args.id, args.name)


if __name__ == "__main__":
    main()
