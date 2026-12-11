#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory,ParameterSetName='Snapshot')][string]$TefSource,
    [Parameter(Mandatory,ParameterSetName='ThirdParty')][string]$ShadowHookSource,
    [Parameter(ParameterSetName='ThirdParty')][string]$LibffiSource,
    [Parameter(Mandatory)][string]$NdkRoot,
    [Parameter(Mandatory)][string]$CMakeBin,
    [switch]$TestOnly
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $repo 'kernel/Cargo.toml'
$work = Join-Path $repo 'target/tefkernel-android'
$target = 'aarch64-linux-android'
$libraryName = 'libtefkernel.android.arm64-v8a.so'
$baseCommit = '923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a'
$source = Join-Path $work "shadowhook-$baseCommit"
$build = Join-Path $work 'shadowhook-build'
if ($ShadowHookSource) {
    $source = (Resolve-Path -LiteralPath $ShadowHookSource).Path
    $build = Join-Path $work 'shadowhook-external-build'
    $baseCommit = $null
}
$ffiSource = if ($ShadowHookSource) {
    if (!$LibffiSource) { $LibffiSource = Join-Path (Split-Path -Parent $source) 'libffi' }
    (Resolve-Path -LiteralPath $LibffiSource).Path
} else { Join-Path $work "libffi-$baseCommit" }
$ffiBuild = "$build-ffi"
$ndk = (Resolve-Path -LiteralPath $NdkRoot).Path
$llvm = Join-Path $ndk 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$cmake = Join-Path (Resolve-Path -LiteralPath $CMakeBin).Path 'cmake.exe'
$ninja = Join-Path (Split-Path -Parent $cmake) 'ninja.exe'

function Invoke-Checked([string]$Program, [string[]]$ToolArguments) {
    & $Program @ToolArguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with code $LASTEXITCODE" }
}

function Export-Library([string]$name,[string]$source) {
    # Export only the pinned third-party tree, independent of local TEF edits.
    $archive = Join-Path $work "$name.zip"
    $mtime = Invoke-Checked git @('-C', $TefSource, '--no-replace-objects', 'show', '-s', '--format=%cI', $baseCommit)
    Invoke-Checked git @(
        '-C', $TefSource, '--no-replace-objects', 'archive', '--format=zip',
        "--mtime=$mtime", "--output=$archive", "${baseCommit}:TEFKernel/libs/$name"
    )
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        [IO.Compression.ZipFileExtensions]::ExtractToDirectory($zip, $source, $true)
        # Upstream CMake globs its inputs. Refuse extra files in a stale cache.
        $files = @(Get-ChildItem -LiteralPath $source -File -Recurse -Force)
        if ($files.Count -ne @($zip.Entries | Where-Object Name).Count) {
            throw "Unexpected $name files under $source"
        }
    } finally { $zip.Dispose() }
}

function Build-NativeDependencies {
    if ($TefSource) {
        Export-Library 'shadowhook' $source
        Export-Library 'libffi' $ffiSource
    }
    Invoke-Checked $cmake @(
        '-S', $ffiSource, '-B', $ffiBuild, '-G', 'Ninja', "-DCMAKE_MAKE_PROGRAM=$ninja",
        "-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake",
        '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=android-24', '-DBUILD_SHARED_LIBS=OFF',
        '-DCMAKE_BUILD_TYPE=Release', '-DCMAKE_POSITION_INDEPENDENT_CODE=ON'
    )
    Invoke-Checked $cmake @('--build', $ffiBuild, '--parallel', '6', '--target', 'libffi')
    Invoke-Checked $cmake @(
        '-S', $source, '-B', $build, '-G', 'Ninja', "-DCMAKE_MAKE_PROGRAM=$ninja",
        "-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake",
        '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=android-24',
        '-DCMAKE_BUILD_TYPE=Release', '-DCMAKE_POSITION_INDEPENDENT_CODE=ON'
    )
    Invoke-Checked $cmake @('--build', $build, '--parallel', '6', '--target', 'shadowhook')
}

function Build-Kernel {
    # Rust links with -nodefaultlibs. ShadowHook uses Clang's __clear_cache.
    $builtins = Invoke-Checked "$llvm/clang.exe" @("--target=${target}24", '-print-libgcc-file-name')
    $flags = $androidFlags + @("-Lnative=$build", "-Lnative=$ffiBuild", "-Clink-arg=$builtins")
    $options = @(
        '--manifest-path', $manifest, '--locked', '--target', $target,
        '--target-dir', (Join-Path $work 'cargo'), '--lib', '--message-format=json-render-diagnostics'
    )
    if ($TestOnly) {
        $command = @('test', '--release', '--no-run')
        # Keep the Windows linker command below the ANSI response-file limit
        # even when the NDK path includes non-ASCII characters.
        $flags += '-Ccodegen-units=1'
    } else {
        $command = @('build', '--release')
        $flags += "-Clink-arg=-Wl,-soname,$libraryName"
    }
    $savedFlags = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        $messages = Invoke-Checked cargo ($command + $options)
    } finally { $env:CARGO_ENCODED_RUSTFLAGS = $savedFlags }
    foreach ($line in $messages) {
        $item = $line | ConvertFrom-Json
        if ($item.reason -ne 'compiler-artifact' -or $item.target.name -ne 'rusttef_kernel') { continue }
        if ($TestOnly -and $item.executable) { return $item.executable }
        foreach ($file in $item.filenames) {
            if ($file.EndsWith('.so')) { return $file }
        }
    }
    throw 'Cargo did not produce the expected kernel artifact'
}

function Build-TestLoader {
    $loader = Join-Path $work 'legacy_loader.so'
    $fixture = Join-Path $work 'fixture'
    Invoke-Checked rustc ($androidFlags + @(
        '--edition=2024', '--target', $target, '--crate-type=cdylib',
        '-Copt-level=2', '-Cpanic=abort', '-Cstrip=symbols',
        (Join-Path $repo 'kernel/fixtures/legacy_loader.rs'), '-o', $loader
    ))
    Test-AndroidBinary $loader
    $exports = Invoke-Checked "$llvm/llvm-nm.exe" @('--defined-only', '--dynamic', $loader)
    foreach ($slot in @('tefstd_vector_init', 'tefstd_vector_destroy', 'tefpkg_get_entry_info')) {
        if (!($exports -cmatch " [BD] $slot$")) { throw "Missing writable SDK slot $slot" }
    }
    if (!($exports -cmatch ' T ml_create$')) { throw 'Missing test Loader factory' }
    Invoke-Checked cargo @(
        'run', '--manifest-path', $manifest, '--locked', '--example', 'package_fixture',
        '--target-dir', (Join-Path $work 'cargo'), '--', $loader, $fixture
    )
    Write-Host "Android test workspace: $fixture"
}

function Test-AndroidBinary([string]$File) {
    $elf = Invoke-Checked "$llvm/llvm-readelf.exe" @('-Whld', $File)
    if (!($elf -match 'Machine:\s+AArch64') -or !($elf -match 'Class:\s+ELF64')) {
        throw 'Expected an Android ARM64 binary'
    }
    $segments = $elf -match '^\s*LOAD\s+'
    if (!$segments -or ($segments -notmatch '\s0x4000\s*$')) { throw 'Expected ELF segments aligned to 16 KiB' }
    if ($TestOnly) { return }
    if (!(($elf -match 'SONAME') -cmatch [regex]::Escape("[$libraryName]"))) { throw 'Unexpected kernel SONAME' }
    foreach ($entry in ($elf -match 'NEEDED')) {
        if ($entry -notmatch '\[lib(c|dl|m|log|android)\.so\]') { throw "Unexpected dependency $entry" }
    }
    $symbols = Invoke-Checked "$llvm/llvm-nm.exe" @('--defined-only', '--dynamic', $File)
    foreach ($name in @('JNI_OnLoad', 'memdl_open', 'tefstd_vector_init')) {
        if (!($symbols -cmatch " T $name$")) { throw "Missing kernel export $name" }
    }
}

function Write-Notices([string]$Destination, $Packages) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
    Copy-Item -LiteralPath "$repo/LICENSE" -Destination "$Destination/RustTEFkernel-AGPL-3.0.txt"
    Copy-Item -LiteralPath "$ffiSource/LICENSE" -Destination "$Destination/libffi.txt"
    foreach ($library in @('xdl', 'lss')) {
        Copy-Item -LiteralPath "$source/third_party/$library/LICENSE" -Destination "$Destination/$library.txt"
    }
    $headers = foreach ($file in @('shadowhook.c', 'third_party/bsd/queue.h', 'third_party/bsd/tree.h')) {
        $file
        [IO.File]::ReadAllText("$source/$file") -split '\r?\n\r?\n', 2 | Select-Object -First 1
    }
    $headers | Set-Content -LiteralPath "$Destination/ShadowHook.txt" -Encoding utf8NoBOM
    $licenses = foreach ($package in $Packages) {
        if (!$package.source) { continue }
        "$($package.name) $($package.version)  $($package.license)  $($package.repository)"
        $directory = Split-Path -Parent $package.manifest_path
        foreach ($file in (Get-ChildItem -LiteralPath $directory -File | Sort-Object Name)) {
            if ($file.Name -match '^(LICENSE|COPYING|COPYRIGHT|NOTICE|UNLICENSE)') {
                [IO.File]::ReadAllText($file.FullName)
            }
        }
    }
    $licenses | Set-Content -LiteralPath "$Destination/Rust-dependencies.txt" -Encoding utf8NoBOM
}

New-Item -ItemType Directory -Force -Path $work | Out-Null
$androidFlags = @(
    "-Clinker=$llvm/clang.exe", "-Clink-arg=--target=${target}24",
    '-Clink-arg=-Wl,-z,max-page-size=16384', '-Clink-arg=-Wl,--no-undefined'
)
Build-NativeDependencies
if ($TestOnly) { Build-TestLoader }
$binary = Build-Kernel
Test-AndroidBinary $binary
if ($TestOnly) {
    $testPath = Join-Path $work 'kernel-tests'
    Copy-Item -LiteralPath $binary -Destination $testPath -Force
    Get-FileHash -Algorithm SHA256 -LiteralPath $testPath
    return
}

$metadata = Invoke-Checked cargo @(
    'metadata', '--manifest-path', $manifest, '--format-version=1',
    '--locked', '--offline', '--filter-platform', $target
) | ConvertFrom-Json
$kernel = $metadata.packages | Where-Object id -EQ $metadata.resolve.root
$stage = Join-Path $repo ("临时文件/tefkernel/" + [Guid]::NewGuid().ToString('N'))
$package = Join-Path $stage 'package'
$dist = Join-Path $repo 'dist'
New-Item -ItemType Directory -Force -Path $dist, $package | Out-Null
Copy-Item -LiteralPath $binary -Destination "$package/$libraryName"
Write-Notices "$package/notices" $metadata.packages
[ordered]@{
    version = $kernel.version
    versionCode = 0
    rusttefName = $kernel.name
    rusttefVersion = $kernel.version
    shadowHookSourceCommit = $baseCommit
    libffiSourceCommit = $baseCommit
    preview = $true
    compatibilityVerified = $false
    warning = '开发测试包，旧 Mod 和真实存档兼容性尚未验证，请勿用于正式存档。'
} | ConvertTo-Json | Set-Content -LiteralPath "$package/info.json" -Encoding utf8NoBOM
$name = "$($kernel.name)-$($kernel.version)-Android-arm64.zip"
$zipPath = Join-Path $stage $name
[IO.Compression.ZipFile]::CreateFromDirectory($package, $zipPath)
$zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
try {
    $library = $zip.GetEntry($libraryName)
    if (!$zip.GetEntry('info.json') -or !$library -or $library.Length -ne (Get-Item $binary).Length) {
        throw 'Invalid kernel ZIP layout'
    }
} finally { $zip.Dispose() }
Copy-Item -LiteralPath $zipPath -Destination "$dist/$name" -Force
Get-FileHash -Algorithm SHA256 -LiteralPath $binary, "$dist/$name"
