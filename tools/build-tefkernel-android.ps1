[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$TefSource,
    [Parameter(Mandatory)][string]$NdkRoot,
    [Parameter(Mandatory)][string]$CMakeBin,
    [string]$HostZig,
    [string]$AndroidLoader
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$kernel = Join-Path $repo "kernel"
$baseCommit = "923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a"
$kernelAsset = "TEFManager/composeApp/src/androidMain/assets/tefkernel.zip"
$libraryName = "libtefkernel.android.arm64-v8a.so"
$stage = Join-Path $repo ("临时文件/tefkernel/run-" + [Guid]::NewGuid().ToString("N"))
$dist = Join-Path $repo "dist"
$archive = Join-Path $stage "tef-source.tar"
$source = Join-Path $stage "TEFKernel"
$rustTarget = Join-Path $stage "rust-target"
$bridge = Join-Path $kernel "bridge"
$ndk = (Resolve-Path -LiteralPath $NdkRoot).Path
$cmakeBinPath = (Resolve-Path -LiteralPath $CMakeBin).Path
$cmake = Join-Path $cmakeBinPath "cmake.exe"
$ninja = Join-Path $cmakeBinPath "ninja.exe"
$llvm = Join-Path $ndk "toolchains/llvm/prebuilt/windows-x86_64/bin"
$clang = Join-Path $llvm "clang.exe"
$nm = Join-Path $llvm "llvm-nm.exe"
$readelf = Join-Path $llvm "llvm-readelf.exe"
$manifest = Join-Path $kernel "Cargo.toml"
$itemProbe = Join-Path $stage "item-registry-probe.c"

function Invoke-Checked([string]$Program, [string[]]$ToolArguments) {
    & $Program @ToolArguments
    if ($LASTEXITCODE -ne 0) {
        throw "$(Split-Path -Leaf $Program) exited with code $LASTEXITCODE"
    }
}

function Build-Native([string]$BuildDir, [string]$RustArchive) {
    Invoke-Checked $cmake @(
        "-S", $source, "-B", $BuildDir, "-G", "Ninja", "-DCMAKE_MAKE_PROGRAM=$ninja",
        "-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake",
        "-DANDROID_ABI=arm64-v8a", "-DANDROID_PLATFORM=android-24",
        "-DCMAKE_BUILD_TYPE=Release", "-DRUSTTEF_ARCHIVE=$RustArchive"
    )
    Invoke-Checked $cmake @("--build", $BuildDir, "--parallel", "6", "--target", "tefkernel")
}

function Write-ItemProbeSource {
    # Link only the original registry functions. Game hooks require a running Terraria process.
    $file = Join-Path $source "src/terraria/common/content/item_manager.c"
    $code = [IO.File]::ReadAllText($file).Replace("`r`n", "`n")
    $sections = @(
        @('/*******************************************************************************', 'static terraria_item_handle_t unknown_item;'),
        @('#define TEF_PREFIX_DECL_MAX', 'static void prefix_set_entry('),
        @('static int compare_item(', 'static void resize_array('),
        @('void terraria_item_manager_destroy()', 'void terraria_item_manager_init_texture2d()'),
        @('terraria_item_handle_t *terraria_item_manager_get_item(int runtime_id)', 'tefstd_vector_t *terraria_item_manager_get_items()'),
        @('terraria_item_handle_t *terraria_item_manager_find_item(const char *loader,', 'terraria_item_handle_t *terraria_item_manager_unknown_item()')
    )
    $parts = foreach ($section in $sections) {
        $start = $code.IndexOf($section[0], [StringComparison]::Ordinal)
        if ($start -lt 0) { throw "Item fixture start missing: $($section[0])" }
        $end = $code.IndexOf($section[1], $start, [StringComparison]::Ordinal)
        if ($end -lt 0) { throw "Item fixture end missing: $($section[1])" }
        $code.Substring($start, $end - $start)
    }
    $parts | Set-Content -LiteralPath $itemProbe -Encoding utf8NoBOM
}

function Build-Probe(
    [string]$Compiler,
    [string[]]$CompilerArguments,
    [string]$Output,
    [string]$RustArchive,
    [string[]]$LinkArguments = @()
) {
    $argsForProbe = $CompilerArguments + @(
        "-std=gnu17", "-O2", "-DNDEBUG", "-DIS_TEFKERNEL_BUILD=1",
        "-I$source/include", "-I$source/src", "-I$bridge",
        "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections",
        (Join-Path $kernel "tests/abi_probe.c"),
        (Join-Path $kernel "tests/legacy_loader.c"),
        (Join-Path $kernel "tests/mod_faults.c"),
        (Join-Path $kernel "tests/content_probe.c"),
        $itemProbe,
        (Join-Path $source "src/terraria/common/save/tef_save_format.c"),
        (Join-Path $source "src/modloader/modloader_core.c"),
        (Join-Path $source "src/runtime.c"),
        (Join-Path $source "src/tefstd/vector.c"),
        (Join-Path $source "src/tefstd/hashmap.c")
    )
    if ($RustArchive) {
        $argsForProbe += @("-DRUSTTEF_KERNEL", (Join-Path $bridge "enabled.c"), $RustArchive)
    }
    Invoke-Checked $Compiler ($argsForProbe + $LinkArguments + @("-o", $Output))
}

function Get-Exports([string]$Library) {
    $symbols = Invoke-Checked $nm @("--defined-only", "--dynamic", "--format=posix", $Library)
    foreach ($symbol in $symbols) {
        if ($symbol) { ($symbol -split " +", 3)[0..1] -join " " }
    }
}

function Add-ZipFile($Zip, [string]$From, [string]$Name) {
    [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($Zip, $From, $Name) | Out-Null
}

foreach ($program in @($cmake, $ninja, $clang, $nm, $readelf)) {
    if (-not (Test-Path -LiteralPath $program -PathType Leaf)) { throw "Missing tool $program" }
}

New-Item -ItemType Directory -Force -Path $stage, $dist | Out-Null
$envNames = @("TMP", "TEMP", "ZIG_LOCAL_CACHE_DIR", "ZIG_GLOBAL_CACHE_DIR")
$savedEnv = @{}
foreach ($name in $envNames) { $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name) }
$env:TEMP = $stage
$env:TMP = $stage
try {
    Invoke-Checked "git" @("-C", $TefSource, "-c", "core.autocrlf=false", "archive", "--format=tar", "-o", $archive, $baseCommit, "TEFKernel", $kernelAsset)
    Invoke-Checked "tar" @("-xf", $archive, "-C", $stage)
    $baselineDir = Join-Path $stage "baseline"
    Build-Native $baselineDir ""

    $patch = Join-Path $bridge "tefkernel.patch"
    # The extracted source lives under the parent checkout. Keep patch paths
    # relative to TEFKernel so Git cannot silently skip them as outside the prefix.
    Invoke-Checked "git" @("-C", $source, "--work-tree=.", "apply", "--check", $patch)
    Invoke-Checked "git" @("-C", $source, "--work-tree=.", "apply", $patch)
    if (!(Select-String -LiteralPath (Join-Path $source "CMakeLists.txt") -SimpleMatch "RUSTTEF_ARCHIVE" -Quiet)) {
        throw "The RustTEFkernel build patch was not applied"
    }
    $targetBridge = Join-Path $source "rusttef"
    New-Item -ItemType Directory -Path $targetBridge | Out-Null
    foreach ($file in @("enabled.c", "rusttef.h", "lifecycle.h", "mods.inc", "loaders.inc", "items.h", "save.h")) {
        Copy-Item -LiteralPath (Join-Path $bridge $file) -Destination $targetBridge
    }

    $cargoArgs = @("build", "--manifest-path", $manifest, "--locked", "--offline",
                   "--release", "--lib", "--target-dir", $rustTarget)
    Invoke-Checked "cargo" ($cargoArgs + @("--target", "aarch64-linux-android"))
    $rustArchive = Join-Path $rustTarget "aarch64-linux-android/release/librusttef_kernel.a"
    $candidateDir = Join-Path $stage "candidate"
    Build-Native $candidateDir $rustArchive

    $baseline = Join-Path $baselineDir $libraryName
    $candidate = Join-Path $candidateDir $libraryName
    $baselineExports = @(Get-Exports $baseline)
    $candidateExports = @(Get-Exports $candidate)
    if (!$baselineExports -or !$candidateExports) {
        throw "No dynamic symbols found in an Android library"
    }
    $exportDiff = Compare-Object $baselineExports $candidateExports -CaseSensitive
    if ($exportDiff) {
        $exportDiff | Format-Table | Out-String | Write-Host
        throw "Candidate changed a legacy dynamic symbol name or type"
    }
    Write-Host "Legacy dynamic symbols matched: $($candidateExports.Count)"
    Invoke-Checked $readelf @("--file-header", "--program-headers", "--dynamic", $candidate) |
        Set-Content -Encoding utf8 -LiteralPath (Join-Path $stage "candidate-elf.txt")

    $androidArgs = @("--target=aarch64-linux-android24")
    Write-ItemProbeSource
    Build-Probe $clang $androidArgs (Join-Path $stage "abi-probe-c") ""
    Build-Probe $clang $androidArgs (Join-Path $stage "abi-probe-rust") $rustArchive

    if ($AndroidLoader) {
        # The legacy SDK exports writable function pointers with the same names
        # as kernel functions. A name match alone does not prove registration.
        $loaderPath = (Resolve-Path -LiteralPath $AndroidLoader).Path
        $symbols = Invoke-Checked $readelf @("--dyn-syms", "--wide", $loaderPath)
        $slots = foreach ($symbol in $symbols) {
            if ($symbol -cmatch '^\s*\d+:\s+\w+\s+8\s+OBJECT\s+GLOBAL\s+DEFAULT\s+\d+\s+(\w+)$') {
                $name = $Matches[1]
                if ("$name T" -cin $baselineExports -or "$name W" -cin $baselineExports) { $name }
            }
        }
        if (!$slots) { throw "No matching 64-bit Loader function pointer variables" }
        $slots | Sort-Object -CaseSensitive -Unique | Set-Content -Encoding ascii -LiteralPath (Join-Path $stage "shared-symbols.txt")
        Invoke-Checked $clang ($androidArgs + @(
            "-std=gnu17", "-O2", "-DNDEBUG", "-DIS_TEFKERNEL_BUILD=1", "-I$source/include", "-I$source/src",
            (Join-Path $kernel "tests/android_loader.c"), "-o", (Join-Path $stage "loader-binary-probe"), "-ldl"
        ))
    }

    if ($HostZig) {
        $zig = (Resolve-Path -LiteralPath $HostZig).Path
        $env:ZIG_LOCAL_CACHE_DIR = Join-Path $stage "zig-local"
        $env:ZIG_GLOBAL_CACHE_DIR = Join-Path $stage "zig-global"
        Invoke-Checked "cargo" ($cargoArgs + @("--target", "x86_64-pc-windows-gnu"))
        $hostArchive = Join-Path $rustTarget "x86_64-pc-windows-gnu/release/librusttef_kernel.a"
        $hostArgs = @("cc", "-target", "x86_64-windows-gnu")
        $sysroot = Invoke-Checked "rustc" @("--print", "sysroot")
        $hostRuntime = Join-Path $sysroot "lib/rustlib/x86_64-pc-windows-gnu/lib/self-contained"
        $hostLinks = @("-L$hostRuntime", "-lgcc_eh", "-lkernel32", "-lntdll", "-luserenv",
                       "-lws2_32", "-ldbghelp", "-lsynchronization")
        $probeC = Join-Path $stage "abi-probe-c.exe"
        $probeRust = Join-Path $stage "abi-probe-rust.exe"
        Build-Probe $zig $hostArgs $probeC ""
        Build-Probe $zig $hostArgs $probeRust $hostArchive $hostLinks
        $scratchC = Join-Path $stage "fixture-c"
        $scratchRust = Join-Path $stage "fixture-rust"
        New-Item -ItemType Directory -Path $scratchC, $scratchRust | Out-Null
        $traceC = @(Invoke-Checked $probeC @($scratchC))
        $traceRust = @(Invoke-Checked $probeRust @($scratchRust, "--read-saves", $scratchC))
        if (($traceC -join "`n") -cne ($traceRust -join "`n")) {
            throw "Legacy and Rust Loader fixture traces differ"
        }
        $traceRust | Set-Content -Encoding utf8 -LiteralPath (Join-Path $stage "fixture-trace.txt")
        $traceRust | Write-Host
        $faultDir = Join-Path $stage "fixture-faults"
        New-Item -ItemType Directory -Path $faultDir | Out-Null
        $faultTrace = @(Invoke-Checked $probeRust @($faultDir, "--faults"))
        $faultTrace | Set-Content -Encoding utf8 -LiteralPath (Join-Path $stage "fixture-faults.txt")
        $faultTrace | Write-Host
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $oldPackage = [IO.Compression.ZipFile]::OpenRead((Join-Path $stage $kernelAsset))
    try {
        $reader = [IO.StreamReader]::new($oldPackage.GetEntry("info.json").Open())
        try { $info = $reader.ReadToEnd() | ConvertFrom-Json -AsHashtable } finally { $reader.Dispose() }
    } finally { $oldPackage.Dispose() }
    $rustPackage = (Invoke-Checked "cargo" @("metadata", "--no-deps", "--format-version=1", "--locked",
                                            "--offline", "--manifest-path", $manifest) | ConvertFrom-Json).packages[0]
    $info["rusttefName"] = $rustPackage.name
    $info["rusttefVersion"] = $rustPackage.version
    $info["tefSourceCommit"] = $baseCommit
    $info["preview"] = $true
    $infoPath = Join-Path $stage "info.json"
    $info | ConvertTo-Json | Set-Content -LiteralPath $infoPath -Encoding utf8NoBOM

    $zipName = "$($rustPackage.name)-$($rustPackage.version)-Android-arm64-preview.zip"
    $zipPath = Join-Path $stage $zipName
    $package = [IO.Compression.ZipFile]::Open($zipPath, "Create")
    try {
        Add-ZipFile $package $infoPath "info.json"
        Add-ZipFile $package $candidate $libraryName
        Add-ZipFile $package (Join-Path $source "LICENSE") "notices/TEFKernel-AGPL-3.0.txt"
        Add-ZipFile $package (Join-Path $source "src/memdl/LICENSE") "notices/memdl.txt"
        Add-ZipFile $package (Join-Path $source "libs/libffi/LICENSE") "notices/libffi.txt"
        Add-ZipFile $package (Join-Path $source "libs/shadowhook/third_party/xdl/LICENSE") "notices/xdl.txt"
        Add-ZipFile $package (Join-Path $source "libs/shadowhook/third_party/lss/LICENSE") "notices/lss.txt"
    } finally { $package.Dispose() }

    $published = Join-Path $dist $zipName
    Copy-Item -LiteralPath $zipPath -Destination $published
    Write-Host "Kernel preview: $published"
    Write-Host "Build and test files: $stage"
    Get-FileHash -Algorithm SHA256 -LiteralPath $baseline, $candidate, $published
} finally {
    foreach ($name in $envNames) { [Environment]::SetEnvironmentVariable($name, $savedEnv[$name]) }
}
