#requires -Version 7.0
# Pin the actual release asset. The versionCode also exists in an older
# Android-only package with a different SDK. Never silently switch samples.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$url = 'https://github.com/lzup333/TEFKernel-LuaLoader/releases/download/v4.0.0.0/LuaLoader-v4.0.0.0.zip'
$archiveHash = '66a0861f18879ae214478185ab67bf2150b4b5c1aaada823ef6ff6bbba94aa8c'
$packageHash = '319a6b2a16bf88a371821dbbac6bc1660e92dadf03d85493deef476841a253e5'
$cache = Join-Path $repo '临时文件/lualoader/v4.0.0.0-66a0861f'
$archive = Join-Path $cache 'LuaLoader-v4.0.0.0.zip'
$package = Join-Path $cache 'lualoader.tefpkg'
New-Item -ItemType Directory -Force -Path $cache | Out-Null
if (!(Test-Path -LiteralPath $archive)) {
    $temp = Join-Path $cache ([Guid]::NewGuid().ToString('N') + '.part')
    Invoke-WebRequest -Uri $url -OutFile $temp
    if ((Get-FileHash -LiteralPath $temp).Hash -ne $archiveHash) {
        throw "Unexpected LuaLoader release hash. Inspect $temp before updating the baseline."
    }
    Move-Item -LiteralPath $temp -Destination $archive
}
if ((Get-FileHash -LiteralPath $archive).Hash -ne $archiveHash) { throw "Wrong release ZIP in $cache" }
if (!(Test-Path -LiteralPath $package)) {
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry('lualoader.tefpkg'), $package)
    } finally { $zip.Dispose() }
}
if ((Get-FileHash -LiteralPath $package).Hash -ne $packageHash) { throw "Wrong LuaLoader in $cache" }
$package
