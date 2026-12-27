#!/usr/bin/env python3
"""把 plugins/acme.*/ 打成 .fxp（zip：manifest + sig + icon，§4.10.4）。

sig = sha256:<hex(sha256(flux.plugin.json 字节))>
用法：python3 scripts/pack_fxp.py [输出目录，默认 build/fxp]
"""
import hashlib
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLUGINS = ROOT / "plugins"


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def pack(plugin_dir: Path, out_dir: Path) -> Path:
    manifest_bytes = (plugin_dir / "flux.plugin.json").read_bytes()
    icon = plugin_dir / "icon.svg"
    icon_bytes = icon.read_bytes() if icon.exists() else (plugin_dir / "icon.png").read_bytes()
    icon_name = icon.name if icon.exists() else "icon.png"
    sig = "sha256:" + sha256_hex(manifest_bytes)

    import json
    m = json.loads(manifest_bytes)
    out_path = out_dir / f"{m['id']}.fxp"
    with zipfile.ZipFile(out_path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("flux.plugin.json", manifest_bytes)
        z.writestr("flux.plugin.sig", sig)
        z.writestr(icon_name, icon_bytes)
        # entry/ 下的脚本随包发行（runtime=quickjs 的入口，如 TVBox 的 entry/box.js）。
        entry_dir = plugin_dir / "entry"
        if entry_dir.is_dir():
            for f in sorted(entry_dir.rglob("*")):
                if f.is_file():
                    z.writestr(f.relative_to(plugin_dir).as_posix(), f.read_bytes())
    return out_path


def main():
    out_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "build" / "fxp"
    out_dir.mkdir(parents=True, exist_ok=True)
    for d in sorted(PLUGINS.iterdir()):
        if d.is_dir() and (d / "flux.plugin.json").exists():
            p = pack(d, out_dir)
            print(f"{d.name} -> {p.relative_to(ROOT)} ({p.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
