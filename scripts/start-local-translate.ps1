<#
.SYNOPSIS
  启动本地翻译服务（llama.cpp + Qwen3-4B-Instruct-2507），供 FluxHub 在线翻译插件调用。
.DESCRIPTION
  自包含目录 D:\llama.cpp：二进制在 bin\，模型在 models\。
  启动后监听 127.0.0.1:8080 的 OpenAI 兼容端点 /v1/chat/completions。
  6GB 显存优化：-ngl 99 全层卸载、Flash Attention、K/V cache q8_0、单并发槽。
.PARAMETER Port       监听端口，默认 8080
.PARAMETER Model      模型 gguf 路径，默认 D:\llama.cpp\models\Qwen3-4B-Instruct-2507-Q5_K_M.gguf
.PARAMETER NoCuda     强制 CPU 模式（CUDA DLL 缺失或显存不足时排查用）
.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\start-local-translate.ps1
#>
param(
  [int]$Port = 8080,
  [string]$Model = "D:\llama.cpp\models\Qwen3-4B-Instruct-2507-Q5_K_M.gguf",
  [string]$BinDir = "D:\llama.cpp\bin",
  [switch]$NoCuda
)

$ErrorActionPreference = "Stop"

function Write-Step($msg) { Write-Host "[local-translate] $msg" -ForegroundColor Cyan }

# 1. 前置检查
if (-not (Test-Path $Model)) { throw "模型文件不存在：$Model" }
$server = Join-Path $BinDir "llama-server.exe"
if (-not (Test-Path $server)) { throw "llama-server.exe 不存在：$server" }
$modelGB = [math]::Round((Get-Item $Model).Length / 1GB, 2)
Write-Step "模型：$Model ($modelGB GB)"

# 2. 端口占用检查（避免重复启动 / 端口冲突）
$inUse = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
if ($inUse) {
  $pids = ($inUse | Select-Object -ExpandProperty OwningProcess -Unique) -join ','
  throw "端口 $Port 已被占用 (PID $pids)。先停止已有 llama-server 或换 -Port。"
}

# 3. CUDA 检查（非 NoCuda 时）
$ngl = 99
$fa = "on"
if ($NoCuda) {
  $ngl = 0
  $fa = "off"
  Write-Step "CPU 模式（-NoCuda）"
} else {
  $smi = "C:\Windows\System32\nvidia-smi.exe"
  if (Test-Path $smi) {
    $freeMiB = [int](& $smi --query-gpu=memory.free --format=csv,noheader,nounits 2>$null | Select-Object -First 1)
    Write-Step "显存空闲：$freeMiB MiB"
    if ($freeMiB -lt 3000) { Write-Host "[local-translate] 警告：显存空闲不足 3GB，可能 OOM，考虑 -NoCuda" -ForegroundColor Yellow }
  }
}

# 4. 组装参数（参数名来自 llama-server --help，build 13501）
$args = @(
  "-m", $Model,
  "--host", "127.0.0.1",
  "--port", "$Port",
  "-c", "8192",
  "-ngl", "$ngl",
  "-fa", $fa,
  "-ctk", "q8_0",
  "-ctv", "q8_0",
  "-np", "1",
  "--jinja",
  "--temp", "0.2"
)

# 5. 启动前台（日志同时输出到控制台）
Write-Step "启动 llama-server → http://127.0.0.1:$Port/v1/chat/completions"
Write-Step "Ctrl+C 停止服务"
& $server @args
