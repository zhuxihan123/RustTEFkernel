# RustTEFkernel 项目与编码手册

本仓库用 Rust 重写 TEFKernel，目标是在同一部安卓手机上继续使用 TEFManager、原引导、原版 LuaLoader 和旧 Mod。优先保护角色与世界。在玩法和存档正确的前提下，以同机帧时间、内存和启动耗时选择实现。首测为小米 15 Ultra、Android ARM64、Terraria 1.4.6（301763）。

**0.4.0-dev 用官方 LuaLoader 4.0.0.0 在手机独立进程中初始化了青帽测试员和创意菜单。** 测试使用本机游戏的 IL2CPP 和元数据，已读回全部 267 个导入地址。尚未从 Manager 进世界，保留原默认内核。详见[变更记录](CHANGELOG.md#未发布)。

## 代码边界

- 内核自研部分一律写 Rust，包含平台引导适配、SDK、组件和内容管理、存档。Cargo 直接生成内核动态库。仅 ShadowHook、libffi 等第三方依赖可使用其他语言。保留旧 C ABI 和旧文件格式。旧源码和旧调用方用于对照，不编入候选内核。
- Manager 负责选游戏、安装组件和启停 Mod。沿用其文件提供器与目录。外部 tefloader 装入内核，外部 LuaLoader 解释脚本。游戏由玩家自行准备，建议使用官方渠道。分发物不含游戏，兼容判断只看构建和能力，购买凭据和安装渠道不参与拦截。
- 先验收安卓单机。Windows 在独立验证引导、分配器和 ABI 后再列入支持范围。遇到回归时退出游戏，整包换回已验证的内核，恢复同一关闭时点的测试档。禁止同一进程混用两份内核。

| 调用路径 | 代码与所有权 |
| --- | --- |
| Android 进入游戏 | [android.rs](kernel/src/android.rs) 和 [storage.rs](kernel/src/android/storage.rs) 获取工作目录、文件及游戏初始化通知。[memdl.rs](kernel/src/memdl.rs) 负责原生库句柄。 |
| 发现并加载组件 | [enabled.rs](kernel/src/enabled.rs) 解析启用文件。[package.rs](kernel/src/package.rs) 读取组件包。[binding.rs](kernel/src/binding.rs) 在执行组件代码前校验导出变量和工厂。不能满足的依赖给出名字，禁止用空函数假装成功。 |
| Loader 生命周期 | [runtime.rs](kernel/src/runtime.rs) 管理插件、模块、Loader 的依赖关系。[lifecycle.rs](kernel/src/lifecycle.rs) 管理回调表、清单、字符串及清理顺序。运行期保持组件存活，尚未开放热卸载。 |
| 旧 SDK 与游戏 | [sdk](kernel/src/sdk) 维护调用方可见的容器布局。[il2cpp.rs](kernel/src/il2cpp.rs) 与 [arrays.rs](kernel/src/arrays.rs) 根据游戏实际导出绑定接口。[content.rs](kernel/src/content.rs) 借用原句柄，分配运行 ID，注销后停止访问。 |
| 附加档 | [save.rs](kernel/src/save.rs) 校验 TEFSAVE 并写新副本。LuaLoader 管理自己的 `.tef.ll`。在游戏存档往返通过前禁止覆盖原文件。 |

## 构建和复核

在仓库根目录运行 PowerShell 7，准备 Rust 2024 工具链、`aarch64-linux-android` 目标、Android NDK、CMake 和 Ninja。脚本接收包含 CMake 与 Ninja 的 bin 目录。默认从 ShadowHook 的同级目录 `libffi` 构建第三方 libffi，也可显式指定 `-LibffiSource`。可把这两个路径参数换成 `-TefSource` 指向 TEF-Project 的 Git 仓库，此时仅导出[固定提交](https://github.com/lzup333/TEF-Project/tree/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/libs/shadowhook)中的第三方目录。

```powershell
cargo fmt --manifest-path kernel/Cargo.toml -- --check
rustfmt --edition 2024 --check kernel/fixtures/legacy_loader.rs
cargo clippy --manifest-path kernel/Cargo.toml --locked --all-targets -- -D warnings
cargo clippy --manifest-path kernel/Cargo.toml --locked --all-targets --target aarch64-linux-android -- -D warnings
cargo test --manifest-path kernel/Cargo.toml --locked --all-targets

$env:TEF_LUA_SAMPLE = ./tools/get-lualoader.ps1
$env:TEF_AUDIT_DIR = Join-Path $PWD '临时文件/tefkernel/release-audit'
cargo test --manifest-path kernel/Cargo.toml --locked inspect_lualoader_sample -- --ignored --nocapture

$build = @{
    ShadowHookSource = $env:SHADOWHOOK_SOURCE
    NdkRoot = $env:ANDROID_NDK_HOME
    CMakeBin = $env:CMAKE_BIN
}
./tools/build-tefkernel-android.ps1 @build -TestOnly
./tools/build-tefkernel-android.ps1 @build
```

[下载脚本](tools/get-lualoader.ps1)固定 lzup333 发布的 ZIP 和内部包的 SHA-256。更新时同时比较发行包、默认分支源码和实际 ARM64 符号。相同版本号可能对应不同接口。新包用 `TEF_LUA_SAMPLE`，旧包和旧动态库分别用 `TEF_LUA_PACKAGE` 和 `TEF_LUA_ORIGINAL`。旧包仅作回归对照。

测试构建输出到 `target/tefkernel-android`。把 `kernel-tests`、新的 `fixture` 目录和已校验的包复制到手机独立临时目录。把上面的样本与审计路径改为手机路径，`TMPDIR` 指向该临时目录，`TEF_TEST_ROOT` 指向新复制的夹具。样本齐全时运行 `./kernel-tests --include-ignored --nocapture --test-threads=1 --skip real_lua_mods`。仅有新版时分别运行 `--ignored --nocapture` 加测试名 `inspect_lualoader_sample`、`real_loader_metadata`、`incomplete_sdk_is_rejected_before_dlopen`、`sdk_component_from_package`。元数据测试仅对可信样本调用工厂与信息接口。测试 Loader 的回调只能证明调度顺序。

### 安卓真机独立进程回归

完成 `-TestOnly` 构建后，在已安装原版 ARM64 游戏的测试机上单独运行以下命令。给出两个可信旧 Mod 所在的 Loader 目录，其中应有两个清单、两个 `lib` 目录和青帽测试员的 `Image`。脚本仅在手机临时目录内展开运行库和元数据，结束后清理本次目录。电脑保留本次导入和回调记录，路径为 `临时文件/tefkernel/live-*/`。

```powershell
./tools/test-lualoader-android.ps1 -Adb $env:ADB -ModRoot "$env:APPDATA/tefmanager/mods/lzup333.lualoader"
```

真实运行库与单元测试的模拟导出表必须分进程。真实进程通过 `Session::load` 读取启用清单，检查 Loader 成功持有两个 Mod、导入地址、运行 ID、对话、商品配置和清理。脚本额外检查 Loader 日志，因为 Lua 初始化报错时 `init_mod` 仍可能返回成功。运行库测试未启动 Unity 场景、Manager 引导或游戏存档流程。

## 接口与验收顺序

1. 新旧 Loader 按摘要分别保存。对照 `imports.txt` 和 `missing.txt`，按真实调用方区分依赖 IL2CPP 的接口、尚未实现的接口及允许为空的接口。当前默认拒绝任何缺项。只有旧调用方和实际二进制都支持缺项时才考虑放宽。
2. 对照旧声明、实现和使用点，补齐类型、集合及带签名的回调。优先在加载时绑定。新增饰品撤销接口须与槽位分配、纹理排队和写入一起验证，覆盖先卸载、重复撤销、同资源多槽位及写入后再撤销。现有资源仍由原所有者释放。
3. 分组接入游戏里的物品、NPC 与商店、合成、图格、Buff、弹幕、音频、语言、界面和触控。每批固定一个可观测行为。测试扩展需真正替换一次资源。验证启动失败、重试、组件销毁和重进世界后的订阅次数。
4. 用旧 SDK 的独立调用方验证布局、同一地址和释放方。通过 Manager 启动旧内核与开发内核，分别保存实际构建及进世界事件。按[旧 Mod 操作卡](CHANGELOG.md#旧-mod-样本与操作卡)验证青帽测试员和创意菜单。仅从系统图标打开游戏不计入结果。
5. 用只读原件派生测试副本，双向读回同批角色、世界和附加档。调换 Mod 顺序，停用、保存、重新启用，核对物品身份、位置和数量。覆盖中断、空间不足、损坏段与未知段，确保能整组恢复。
6. 做[同机性能对照](CHANGELOG.md#性能对照)。空载、代表性旧包、大包热机分别记录。兼容、读档、回退和性能全部有证据后，再提请切换默认内核。

## 后续每次提交的编码约定

- **按批实现，集中验收。** 赶工时先核对旧调用者，把同一批的正常路径、失败回滚、重试和对应回归用例一起写完，再集中跑新旧对照。遇到影响旧包行为或存档的取舍，带上具体样本和两种结果交给负责人决定。
- **动手前写明调用者。** 在任务或提交说明里列出旧源码的提交、文件、符号，哪个真实包用到了它，预期输入、输出、所有者和失败表现。找不到的接口标“待查”，先写能区分两种解释的用例。拟建的文件、类型、计数器要明确标为拟建。
- **先判定故障归谁。** 比如创意菜单点了却拿不到物品，依次核对脚本是否收到点击、Loader 是否找到该游戏构建的方法、内核是否交还了预期结果。在哪一层取得失败证据，就在哪一层登记问题。属于 Manager、脚本或游戏版本适配的问题各自处理。
- **遇到资料冲突，用一个小实验裁决。** 头文件说明接口形状，源码说明这个提交的实现，实际装入的二进制和真机操作才能证明这个玩家组合。旧问题单写着“已修”、脚本中出现某个函数名或新库打印了“初始化成功”时，继续验证这条调用是否发生、禁用后现象是否消失。构建号不明的字段偏移、常量和返回值一律保留为待核对项。
- **一次替换一个行为。** 说明哪个模块接管了哪项旧操作，以及选用这门语言能解决的具体问题。把游戏版本差异留在平台适配层。生命周期、内容、存档各自拥有自己的状态。先写具体类型和函数，出现真实的第二种实现或测得瓶颈再抽象。
- **把裸指针限制在可复核的边界。** 跨语言调用使用匹配旧头文件的 `extern "C"` 调用约定，对外的 Rust 结构采用核验过的 `#[repr(C)]` 布局。每处 `unsafe` 注明指针来源、对齐、有效期和释放方，回调注明允许的线程。可恢复的错误映射到旧接口约定的失败结果，panic 限定在 Rust 一侧，第三方异常不得穿越 FFI。卸载时先停止并等待在途回调退出，再释放对象。[Rust FFI 指南](https://doc.rust-lang.org/nomicon/ffi.html) · [Rust 类型布局](https://doc.rust-lang.org/reference/type-layout.html)
- **把每帧成本算给具体调用者。** 在加载时完成名称解析、订阅表和资源索引构建。帧内只分派已订阅的回调，保持旧调用顺序与同帧可见性。热循环中新增分配、锁、跨语言调用或日志时，提交前附同场数据，批处理也须验证玩法语义。
- **一项修复带一个能抓住它的回归用例。** 先证实旧问题，再记录改后的结果。纯 Rust 核心跑格式检查、Clippy 和相关单元测试。触及 ABI 要编译并运行旧 C 调用方，触及游戏行为要从 Manager 进游戏，触及存档要做双向读回。编译成功、测试夹具通过、游戏内通过、性能达标分别记录。
- **交接只报可复查的事实。** 成果放项目根目录，本机测试副本和原始采样放 `临时文件`。每次先读本文件与[验收及变更记录](CHANGELOG.md)，完成后把改动、实测和剩余问题记入“未发布”。默认内核、旧档格式或支持范围有变化时，把已有证据和备选处理交给负责人。
