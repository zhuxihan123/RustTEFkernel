#requires -Version 7.0
# Run the pinned Loader on the player's own ARM64 runtime, outside the game.
[CmdletBinding()]
param(
    [string]$Adb = 'adb',
    [Parameter(Mandatory)][string]$ModRoot,
    [string]$Serial
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$test = (Resolve-Path -LiteralPath "$repo/target/tefkernel-android/kernel-tests").Path
$loader = & "$PSScriptRoot/get-lualoader.ps1"
$ids = 'efmod.test.town_npc','lzup.lua.creativemenu'
if (!$Serial) {
    $Serial = (& $Adb get-serialno)
    if ($LASTEXITCODE -or !$Serial) { throw 'Select one device with -Serial' }
}
function Invoke-Device([string[]]$Arguments) {
    & $Adb -s $Serial @Arguments
    if ($LASTEXITCODE) { throw "Device operation failed ($LASTEXITCODE)" }
}
$path = Invoke-Device @('shell','pm path com.and.games505.Terraria')
$apk = @($path | Where-Object { $_ -match '^package:/data/app/[a-zA-Z0-9_~./+=-]+/base\.apk$' })
if ($apk.Count -ne 1) { throw 'Expected the installed Terraria ARM64 base APK' }
$apk = $apk[0].Substring(8)
$run = [Guid]::NewGuid().ToString('N')
$remote = "/data/local/tmp/rusttef-$run"
$report = Join-Path $repo "临时文件/tefkernel/live-$run"
New-Item -ItemType Directory -Path $report -Force | Out-Null
$mods = "$remote/real/mods/lzup333.lualoader"
$ml = "$remote/real/modloader"
Invoke-Device @('shell',"mkdir -m 700 $remote")
try {
    Invoke-Device @('shell',"cd $remote && unzip -q '$apk' 'assets/bin/Data/Managed/*' 'lib/arm64-v8a/libil2cpp.so' 'lib/arm64-v8a/libc++_shared.so' 'lib/arm64-v8a/libunity.so' && chmod 700 lib/arm64-v8a/*.so")
    Invoke-Device @('push',$test,"$remote/kernel-tests")
    Invoke-Device @('shell',"chmod 700 $remote/kernel-tests && mkdir -p $ml/pkg $ml/private/lzup333.lualoader $ml/logs/lzup333.lualoader $mods/mod && echo lzup333.lualoader > $ml/enables.txt")
    Invoke-Device @('push',$loader,"$ml/pkg/lzup333.lualoader.tefpkg")
    foreach ($id in $ids) {
        Invoke-Device @('shell',"mkdir -p $mods/logs/$id $mods/private/$id")
        Invoke-Device @('push',"$ModRoot/mod/$id","$mods/mod/$id")
        Invoke-Device @('push',"$ModRoot/private/$id/lib","$mods/private/$id/lib")
    }
    $town = 'efmod.test.town_npc'
    Invoke-Device @('push',"$ModRoot/private/$town/Image","$mods/private/$town/Image")
    $ids | Set-Content -LiteralPath "$report/enables.txt" -Encoding utf8NoBOM
    Invoke-Device @('push',"$report/enables.txt","$mods/enables.txt")
    $command = 'echo PID=$$; ' + "export LD_LIBRARY_PATH=$remote/lib/arm64-v8a TEF_MANAGED=$remote/assets/bin/Data/Managed TMPDIR=$remote TEF_REAL_ROOT=$remote/real; exec $remote/kernel-tests --ignored --nocapture --exact runtime::tests::real_lua_mods"
    & $Adb -s $Serial shell $command | Tee-Object -FilePath "$report/test.txt"
    $status = $LASTEXITCODE
    $result = Get-Content -Raw -LiteralPath "$report/test.txt"
    if ($result -notmatch '(?m)^PID=(\d+)') { throw 'Missing test process ID' }
    $processId = $Matches[1]
    $logs = Invoke-Device @('logcat','-d',"--pid=$processId",'-v','brief','LuaLoader:*','LuaLoaderMod:*','RustTEFkernel:*','*:S')
    $logs | Set-Content -LiteralPath "$report/logcat.txt"
    Write-Output $report
    if ($status -or $result -notmatch '1 passed' -or ($logs -match '^[EF]/|Cannot attach|Missing SpriteBatch|钩子安装失败|无法挂接')) {
        throw 'Check the isolated test output and Loader diagnostics'
    }
    foreach ($evidence in '已注册 town_probe','创造模式菜单已启用','第 1 次资格检查，结果 false','LuaLoader cleaned up successfully') {
        if (@($logs -match $evidence).Count -ne 2) { throw "Expected one event per startup for $evidence" }
    }
} finally {
    # Remove only the private directory created by this invocation.
    if ($remote -cmatch '^/data/local/tmp/rusttef-[0-9a-f]{32}$') {
        Invoke-Device @('shell',"rm -r $remote")
    }
}
