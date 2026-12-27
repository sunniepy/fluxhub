#!/usr/bin/env bash
# just check 的等价实现：无 just 环境下也能跑（本机 just/rustfmt/clippy 可能未装）。
# 门禁不静默跳过：组件缺失时明确报「未验证」，测试失败仍返回非 0。
set -uo pipefail
rc=0

echo "[check] web (tsc + svelte/vite)"
npm run check || rc=1

if cargo fmt --version >/dev/null 2>&1; then
  echo "[check] fmt"
  cargo fmt --check || rc=1
else
  echo "[check] SKIP fmt: rustfmt 组件未安装（rustup component add rustfmt）"
fi

if cargo clippy --version >/dev/null 2>&1; then
  echo "[check] clippy -D warnings"
  cargo clippy --offline --all-targets -- -D warnings || rc=1
else
  echo "[check] SKIP clippy: clippy 组件未安装（rustup component add clippy）"
fi

echo "[check] test"
cargo test --offline || rc=1
exit "$rc"
