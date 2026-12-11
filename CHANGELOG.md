# RustTEFkernel 兼容验收与变更记录

这里逐个记录旧 Mod 的操作结果、存档读回情况和同一台手机上新旧内核的性能。后续按版本归档“未发布”中的实际改动。[项目规划与编码实施手册](AGENTS.override.md)

## 未发布

### 2026-12-12　0.4.0-dev　新版 LuaLoader 装入两个旧 Mod

**小米 15 Ultra 的独立 ARM64 测试进程中，LuaLoader 4.0.0.0 构建 61 已读回 267/267 个 SDK 地址。** 两个原包均完成两轮加载、初始化与清理。测试进程使用本机 Terraria 1.4.6 构建 301763 的 IL2CPP 运行库和元数据。尚未从 Manager 启动 Unity 场景，维持原默认内核。

#### 原来缺的 180 项怎样核对

对照 [TEF-Project 147c843e 的 SDK 和实现](https://github.com/lzup333/TEF-Project/tree/147c843e20d3989f305fa98c859bf2bf2e317cbd/TEFKernel)、[LuaLoader 53a7f2f 的调用点](https://github.com/lzup333/TEFKernel-LuaLoader/tree/53a7f2f702e95cda12e5fae5d93b026d04e7b969/src)和 [v4.0.0.0 正式包](https://github.com/lzup333/TEFKernel-LuaLoader/releases/tag/v4.0.0.0)。正式包和旧包摘要见下方 0.3.0-dev 的样本表。内核自研代码使用 Rust。旧头文件用于核对 ABI，打包时从固定提交编入第三方 ShadowHook 和 libffi。

| 在手机上做的检查 | 结果 |
| --- | --- |
| 0.3.0-dev 脱离游戏的正式包检查 | 87/267，缺 180 项 |
| 0.4.0-dev 同条件检查 | 176/267，多出 89 项。脱离运行库时仍缺 91 项，常规装载在执行组件前拒绝缺项 |
| 0.4.0-dev 绑定本机游戏运行库 | [测试](kernel/src/runtime/tests.rs)走 `Session::load`，从已装入的 LuaLoader 逐个读回全部 267 个变量并核对地址。此项验证二进制绑定，玩法逐项另验 |

- [类型与集合](kernel/src/il2cpp/collections.rs)按 `api_patch_inspect.cpp` 的 `fill_type_vector` 接收托管 `System.Type`，避免重复转换。用真实托管对象复测泛型参数、二维数组双向扩容、整数列表和字典读写。用未上传 GPU 的纹理对象验证尺寸和 `Asset<Texture2D>` 引用读回。
- [通用与指定签名回调](kernel/src/il2cpp/hooks.rs)对照 `patchlib_install_prepost_hook` 和 `patchlib_install_typed_hook`。手机首次执行对话时复现 libffi 跳入不可执行堆页崩溃。改用独立可写页，准备完成后切换为只读可执行再发布。不能确定按值结构体布局时拒绝通用挂接。
- [组件回收](kernel/src/runtime.rs)在组件清理后核对回调所属的 ELF 可执行段。实测原包报告清理成功后，通用回调仍有 6 个，初始值为 5 个。释放动态库前停用遗漏的订阅并撤销对应的指定签名回调，撤销失败则保留库映射。修复后连续两轮均为 5 → 22 → 5，指定签名回调保持 1 个。停用的 libffi 跳板留到进程退出，测试只覆盖无游戏帧并发的启动与回收，未开放热卸载。
- [游戏接口](kernel/src/il2cpp/game)接入城镇 NPC、物品与饰品、合成、图格、Buff、音频、消息和界面。[饰品测试](kernel/src/il2cpp/game/items.rs)覆盖同一素材的多个待处理项与重复撤销，素材由 Loader 释放。[按钮](kernel/src/il2cpp/game/ui.rs)按作用域校验和注销，复制旧接口借用的 RGBA8 后翻转行序并预乘透明度。另测 PCM 混音和注销、消息长度、截断、取消订阅和本地分发。

#### 真机脚本和集中复测

1. [手机脚本](tools/test-lualoader-android.ps1)只使用本机的两份旧 Mod 副本，按启用清单顺序运行。未绑定游戏运行库的对照曾出现 `init_mod` 成功但脚本报告找不到游戏类型。现在同时检查同进程的错误日志、Mod 回执和清理记录。原始结果位于本机 `临时文件/tefkernel/live-5275fe5d073b40748c992644f5190abe/`，常规套件记录在 `临时文件/tefkernel/phone-suite.log`。手机测试目录已清理。
2. 青帽测试员 `efmod.test.town_npc` 1.0.1 注册 `town_probe`。登记时 ID 为 -1，初始化后按游戏的 NPC 数量分配为 697。未进世界时入住回调返回 false。在尚未生成到世界的托管 NPC 上调用 `GetChat`，两轮都得到 1、2、3、1。核对三件商品的物品 ID 和铜币价格为 (8, 50)、(28, 300)、(2350, 1250)，并核对头像回调与攻击配置。创意菜单 `lzup.lua.creativemenu` 1.2.0 两轮均返回“创造模式菜单已启用（拼音识别：全拼）”。
3. Windows GNU 主机 39 项通过。Android ARM64 常规 44 项通过，使用独立进程执行的真实运行库集成测试另 1 项通过。Rust 格式、夹具格式和两个目标的 Clippy 严格检查均通过。
4. [打包脚本](tools/build-tefkernel-android.ps1)校验 AArch64、16 KiB 段对齐、SONAME、依赖和入口。输出 `dist/RustTEFkernel-0.4.0-dev-Android-arm64.zip`，SHA-256 为 `b0ef517295b80f793f43f86c1c4bd83c852becaa9ce12411c2057870f7ddaede`，其中 `libtefkernel.android.arm64-v8a.so` 为 `efe00270c712dc9b784cc2c468dcf4f56b985f846c09ff1b17b2a31a0411dd3f`。包内仅有内核、版本信息和许可声明。保留 `compatibilityVerified=false`。

**还需验证**　上述测试运行的是内核测试二进制。发布库经 JNI 和 Manager 引导进入游戏、实际入住和商店交易、创意菜单触控和取物、完整内容表扩展、资源显示与声音、联机、真实存档回退和同机性能均未通过本轮验收。按钮仍采用固定布局和单指命中，布局持久化与多点触控尚未接入。未替换手机上的内核或读写玩家角色和世界。

## 旧版独立内核记录

### 2026-12-12　0.3.0-dev 独立 Rust 内核与 LuaLoader 新基线

**当前不能替换玩家内核。** 已验证 ARM64 组件加载和部分旧 SDK 指针。真实 LuaLoader 在常规启动路径仍因接口不全而被拒绝。未在 Manager 中进世界，未对玩家档写入，未测帧时间、长期内存和热机性能。默认版本未变。

#### 用实际发行文件识别 LuaLoader

本机旧样本与 [lzup333 最新正式包](https://github.com/lzup333/TEFKernel-LuaLoader/releases/tag/v4.0.0.0) 的 `ml_create → get_info` 均返回 `lzup333.lualoader`、4.0.0.0、构建 61、API 1。下表的接口数量只统计 ARM64 库里供内核写入的 SDK 函数指针变量，排除 Loader 自己实现的普通函数。两份源码分别编译，作为独立对照。

| 来源 | ARM64 动态库 SHA-256 | 接口数 |
| --- | --- | ---: |
| 本机旧安卓候选包 | `218908afc8a560d7468b22b1111a206b79b10f9ef9fbcc31b77ad0d3523d4a34` | 266 |
| GitHub 正式包中 `lualoader.tefpkg` 的槽位 1 | `dfa09ca8b478b6d508381e177fae62c1f75aa3426db06d639360e951d2ef5981` | 267 |
| [独立仓库默认分支 3.x](https://github.com/lzup333/TEFKernel-LuaLoader/commit/53a7f2f702e95cda12e5fae5d93b026d04e7b969) | `30fcbd32a9f3e0811562732f0065ca907f3be0c1b98d429c93e5dc555d8a6a40` | 267 |
| [TEF-Project 中的 LuaLoader](https://github.com/lzup333/TEF-Project/tree/147c843e20d3989f305fa98c859bf2bf2e317cbd/TEFKernel-LuaLoader) | `b258e6b530fc0393644cdce9ad6d305d3b52f1411044e3e517a6cbdc38c0b062` | 267 |

- [下载脚本](tools/get-lualoader.ps1)将官方 ZIP 缓存到 `临时文件/lualoader/v4.0.0.0-66a0861f`，核对 ZIP 的 SHA-256 `66a0861f18879ae214478185ab67bf2150b4b5c1aaada823ef6ff6bbba94aa8c` 和内包的 `319a6b2a16bf88a371821dbbac6bc1660e92dadf03d85493deef476841a253e5`。旧包的内包摘要为 `34b2030c2b84b4f0a6f5ae779e721d0d5e98e5a117483c603cb9b40ef70e13bd`。原文件保留为回归样本。
- [接口集合对照](kernel/src/binding.rs)确认正式包仅多出 `terraria_item_manager_cancel_accessory_texture`。[新版调用方](https://github.com/lzup333/TEFKernel-LuaLoader/blob/53a7f2f702e95cda12e5fae5d93b026d04e7b969/src/api/api_item.cpp#L963)在释放饰品资源前判断函数指针是否为空。[参考实现](https://github.com/lzup333/TEF-Project/blob/147c843e20d3989f305fa98c859bf2bf2e317cbd/TEFKernel/src/terraria/common/content/item_manager.c)移除同一资源全部待处理项并返回是否移除。该能力尚待实现。正式包已含这个指针，不能仅据[标签源码](https://github.com/lzup333/TEFKernel-LuaLoader/tree/88f724262f08c0bdf02317135e867af5e012a9fa)推定实际构建来源，也不能由此推定发行包包含后续多线程修复。

#### 哪些调用已经由 Rust 负责

- 旧行为对照 [TEFKernel 923fe11](https://github.com/lzup333/TEF-Project/tree/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src)。[构建脚本](tools/build-tefkernel-android.ps1)改用 Cargo 直接输出 `cdylib`。去掉内核 C 桥、C 测试源码和旧内核补丁。兼容头文件中的 C ABI 用 Rust 声明。CMake 仅构建第三方 ShadowHook，可直接传入其源码目录。
- [Android 入口](kernel/src/android.rs)适配 JNI、Manager 工作目录和文件提供器。[组件加载](kernel/src/runtime.rs)按 `runtime.c`、`mod_core.c` 及 `modloader/modloader_core.c` 的路径组织插件、模块和 Loader，核对 ELF 架构、工厂和可写指针变量。缺失 SDK 时在加载前报告错误。Rust 持有组件、路径和清单，保留两次 `init_ml` 通知。实际游戏初始化、第三方插件和模块组合未测。
- [容器](kernel/src/sdk)与[包格式](kernel/src/package.rs)提供旧 SDK 对应操作。用旧 C 调用方独立读取 Rust 生成的签名包，并核对原包提取内容。LZ4HC 写入目前使用兼容的普通 LZ4 块。本机同一条目从旧 HC9 的 1,055,732 字节增至 1,298,892 字节，约大 23%。这是压缩体积差异，未测游戏运行开销。
- [内容注册](kernel/src/content.rs)维护物品、NPC、Buff、弹幕和图格的句柄与 ID。已复现后一个类别越界时物品 ID 仍被提前写成 2147483647 的问题。现在先检查所有所需的 Count 和范围，缺字段或越界均不写回任何类别。尚缺游戏表更新、纹理、音频、界面、输入、事件回调等，登记成功不能证明游戏内可用。
- [存档](kernel/src/save.rs)按 `tef_save_format.c` 的 TEFSAVE 格式读写新副本。旧 C 写入样本在 Rust 无修改重建后字节相同，更新段 1、保留未知段 0xfd、新增段 7 后，旧 C 读取内容和 CRC 通过。安卓临时目录硬链接失败，改用 `renameat2(RENAME_NOREPLACE)` 后复测通过。验证文件在 `临时文件/package-verify`。真实角色、世界、缺 Mod 恢复和断电场景待验。

#### 实测范围

1. Windows GNU 主机 33 项通过。小米 15 Ultra 的 ADB 独立测试进程 38 项通过。均含外部样本测试，失败和跳过均为 0。Rust 格式、主机与 Android ARM64 的 Clippy 严格模式通过。主机结果仅用于开发验证。
2. 手机对四个真实动态库各自加载、写入和逐个读回 87 个 SDK 指针，调用工厂和信息接口。正式包脱离游戏还有 **180 项未解析**，旧包有 179 项。测试构建有意排除模拟的 IL2CPP 符号。旧 SDK 的类型、数组及方法等部分适配已写在 [il2cpp.rs](kernel/src/il2cpp.rs) 与 [arrays.rs](kernel/src/arrays.rs)，还需在实际游戏初始化后核对。手机 301763 构建的静态导出检查仅核对名字，两种 ELF 工具均报告版本表警告。
3. [独立测试 Loader](kernel/fixtures/legacy_loader.rs) 从测试包走真实组件路径。回执依次为 `init_ml`、按青帽测试员与创意菜单 ID 顺序调用两次 `load_mod`、`init_ml`、同序两次 `init_mod`、`cleanup_ml`。未执行真实 Lua 脚本。[常规路径拒绝缺项测试](kernel/src/runtime/tests.rs)和[独立元数据测试](kernel/src/lifecycle/tests.rs)各自运行。手机原始记录保存在 `临时文件/tefkernel/phone-*`。
4. 输出 `dist/RustTEFkernel-0.3.0-dev-Android-arm64.zip`，SHA-256 为 `4030856ad8d025a53050328f48754b7aa45455b62b6d476decf712af9b51d877`，其中 `libtefkernel.android.arm64-v8a.so` 为 `7a9a16a4b03af88457fa84d289987b95343fde85dfbde6f2196e529f801762e6`。仅供开发对照，标记 `compatibilityVerified=false`。不含游戏或 Loader，无默认安装和自动升级。

## 历史版本（混合构建）

以下为原 [0.2.0 提交](https://github.com/zhuxihan123/RustTEFkernel/tree/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87)及更早版本的测试记录。涉及 C 桥和补丁的命令只适用于当时的源码。

### 2026-12-12　独立仓库的构建验证

首次纳入 Git 后，原构建命令从临时源码目录向上查找到外层仓库，跳过补丁中的 8 个文件且返回成功。[构建脚本](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/tools/build-tefkernel-android.ps1)现将补丁工作目录固定到导出的 TEFKernel，统一补丁与导出源码的 LF 换行，并检查 CMake 中的 Rust 链接配置。文档中的上游源码链接改为固定提交。

从暂存区导出源码重新构建，8 个文件的反向补丁检查全部通过。ARM64 库含 `RustTEFkernel 0.2.0` 标识，与同源 C 构建的 1,670 个动态导出名称和类型一致。Windows 的 28 行对照记录与上次一致，三项故障回滚和重试通过。此次重建在独立目录中完成，手机测试记录对应下方原预览包。

### 2026-12-12　RustTEFkernel 0.2.0 安卓 ARM64 预览

内核预览 ZIP `dist/RustTEFkernel-0.2.0-Android-arm64-preview.zip` 已传到手机的 `/sdcard/Download/`。电脑和手机的 SHA-256 均为 `546bd6ae53a4c00e3fdf0b096c88e5e78e8fe9916f737b36055ab2e1c46b1c98`。预览包包含内核、`info.json` 和许可声明。固定源码的 TEFManager 通过“设置 → 关于 → 导入内核”读取 ZIP，界面版本沿用 `1.4.0`，候选库的游戏初始化日志标识为 `RustTEFkernel 0.2.0`。本轮在安卓独立测试进程中装载动态库。手机上的 Manager 3.0.0（2026111800）导入与游戏启动待测。

#### 接管的调用和故障回归

- [生命周期](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/src/lifecycle.rs)接入固定提交 `923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a` 的 `modloader_core.c`、`mod_core.c` 与 `runtime.c`。Rust 调度 Loader 装入、启动通知、重载、Mod 装入与初始化、逆序清理和重试。旧 SDK 计数 Loader 仍在装入、启动各收到一次 `init_ml`。C 保管旧容器和分配器，包交给原运行时关闭。`cleanup_ml` 返回后才释放目录，卸库前先移除共享库登记并核对依赖。[接入点](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/bridge/tefkernel.patch) · [Loader 资源](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/bridge/loaders.inc) · [Mod 资源](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/bridge/mods.inc)
- [故障注入](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/tests/mod_faults.c)暂缓真正释放内存，在旧版复制 Mod 路径失败和写入登记表失败两条路径各记录到 5 次重复释放尝试，涉及同一清单及 4 个字符串。新版先准备句柄和容量，装入成功后若登记失败，由待登记对象调用可用的 `unload_mod` 再释放。预留容量、复制路径、登记三项各为 0 次重复释放，另一个 Mod 可正常初始化，随后重试均成功。此处复现条件为主动注入失败。
- [物品接口](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/src/items.rs)按 Loader、Mod、内部名查重，调用原 C 排序后回填原句柄的运行 ID。排好序的表按名称二分查找，初次编号前和晚登记后顺序查找。原 C 继续持有登记表、处理注销和按运行 ID 直接查表。旧 SDK 测过同名不同地址、不同归属、晚登记、两种注销及重新编号。[内容测试](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/tests/content_probe.c)
- [附加档读取](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/src/save.rs)接入 `tef_save_file_open`，校验文件头、段范围和 CRC。旧 C 写入器生成角色与世界样本，并派生单段损坏、截断、坏头和越界偏移。两版读取相同 6 份文件，均跳过坏段并保留后续未知段，拒绝后三种坏档。文件 I/O、段内字段解析和写回由 C 负责，`.tef.ll` 由 LuaLoader 负责。

#### 电脑和手机实测

Windows x64 和小米 15 Ultra（25019PNF3C，Android 17，ARM64）各跑旧 C 与候选版[接口测试](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/tests/abi_probe.c)。两端的 28 行正常与重试记录逐行一致。两个样本 ID 由计数 Loader 消费。两端还测了按 Loader 清理、可空回调、重入和运行时退出。Windows 的并发用例另验证卸载会等待正在执行的重载回调退出。Rust 11 项单测、格式检查和 Clippy `-D warnings` 通过。两版构建均出现旧 C 的注释嵌套和丢弃 `const` 警告。

在手机独立进程中用[原二进制对照程序](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/tests/android_loader.c)打开内核和原版 LuaLoader，走 `tpf_init_libtefkernel`、`tpf_register_shared_plugin_library`，调用 `ml_create` 和 `get_info`。读到 `lzup333.lualoader` 4.0.0.0，构建 61，API 1，`reload_mod` 为空。原包 SHA-256 与基线清单一致，提取的 ARM64 动态库 SHA-256 为 `218908afc8a560d7468b22b1111a206b79b10f9ef9fbcc31b77ad0d3523d4a34`。

| 检查对象 | Manager 仓库附带的发行库 | 固定源码重编 C | RustTEFkernel 0.2.0 |
| --- | ---: | ---: | ---: |
| 动态导出符号数 | 2013 | 1670 | 1670 |
| 三版共同的 222 个同名指针指向对应内核函数 | 207 | 209 | 209 |
| 重编版与候选版共同的 266 个同名指针指向对应内核函数 | 其中 44 项缺同名函数 | 251 | 251 |
| ARM64 动态库字节数 | 1,175,800 | 1,129,784 | 1,132,256 |

重编版与候选版的动态导出名及类型逐项一致，系统依赖同为 6 项，3 个 ELF 加载段均按 16 KiB 对齐。两版有相同的 15 个指针在此阶段未绑定。下一轮先复核旧 LuaLoader 源码直接使用的 `patchlib_array_copy`、`patchlib_method_get_return_type`、`patchlib_type_is_same`，查明进游戏后是否另行绑定及实际调用结果。完整名单见绑定输出 `临时文件/tefkernel/run-f4f17442252b4faa85421ff178fcf958/loader-2-candidate.txt`。

在同一台手机上交替运行重编 C 库与候选库，每版 6 个独立进程，每个进程跑 6 轮，去掉各进程第一轮预热，各取 30 轮中位数。测试通过原 LuaLoader 已绑定的注册函数指针登记合成物品，查找时逐次核对句柄和运行 ID。结果只覆盖这两个操作。原始计时 `临时文件/tefkernel/run-f4f17442252b4faa85421ff178fcf958/device-items.csv`

| 操作 | 重编 C | RustTEFkernel 0.2.0 |
| --- | ---: | ---: |
| 逆序登记并编号 1,024 件物品 | 4.992 ms | 4.519 ms |
| 按名称查找 8,192 次 | 41.027 ms | 1.486 ms |

本次构建与原始输出在 `临时文件/tefkernel/run-f4f17442252b4faa85421ff178fcf958`。重建用下方 PowerShell 命令，加 `-HostZig` 指向 Zig，并用 `-AndroidLoader` 指向从原包提取的 ARM64 库。`abi-probe-c` 先在空目录生成样本，`abi-probe-rust` 使用另一个空目录并加 `--read-saves <旧样本目录>`。故障用例另取空目录加 `--faults`。`loader-binary-probe <内核库> <Loader库> <shared-symbols.txt>` 在独立进程核对绑定并计时，跨版本只比对共同指针时传入交集文件并加 `--bindings-only`。

**游戏内待验收。** 手机已识别 `com.and.games505.Terraria` 1.4.6（301763）。还需在有引导的隔离实例用 Manager 验证实际装入、原 LuaLoader 的 `init_ml`、青帽测试员商店、创意菜单发物、真实角色和世界的双向读回、同机 P99 帧时间与长帧占比。插件与模块、NPC、配方、图格等仍走旧实现。

### 2026-12-12　明确内核的语言分工与迁移验收

- 规划中补入 Rust、C、C++ 在同一内核中的选用依据，并为 Loader 失败重试、旧档损坏和同机慢帧写明判定条件。本次更新属于规划，旧 LuaLoader 和两份样本 Mod 的安卓游戏内对照、存档双向读回与性能仍待实测。[内核语言分工与迁移收益](AGENTS.override.md#内核语言分工与迁移收益)

### 2026-12-11　首个 Rust 内核预览 0.1.0

- Rust 接管 `mods/<loader>/enables.txt` 的逐条解析与启用顺序。保留旧版对空清单、注释、重复项、CRLF、原始字节及 255 字节分段的处理。打开文件仍走原内核的 I/O，Mod ID 的分配和释放继续由 C 负责。装入候选内核会在运行原 Android 内核初始化后输出构建标识。[Rust 实现](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/src/enabled.rs) · [C 调用点](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/bridge/tefkernel.patch)
- Windows 上用旧 SDK 编译计数 Loader，分别跑原 C 入口和 Rust 接入版。两版的启用名单和回调轨迹一致。测试覆盖两个已有 Mod 的 ID、一个拒绝加载的测试 ID，以及初始化、逆序卸载和清理。两版都复现了 `init_ml` 被调用两次，作为后续调度迁移的基线。四项 Rust 单元测试、格式与 Clippy 检查通过。[兼容夹具](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/kernel/tests/abi_probe.c)
- 成功重建固定源码的原版内核和 Rust 候选版，另编译两份 Android ARM64 夹具。新旧动态库的 1670 个动态导出符号和 6 项系统库依赖一致。调整链接顺序后，C 的函数继续由原系统库提供。候选动态库从 1,129,784 字节增加到 1,130,520 字节，三个 ELF 加载段均为 16 KiB 对齐。包内记录 Manager 兼容版本 `1.4.0`、RustTEF 版本和源码提交。ARM64 内核预览包 `dist/RustTEF-0.1.0-Android-arm64-kernel-preview.zip`
- ADB 在本轮未发现连接的安卓设备。真实 LuaLoader 装入、青帽测试员和创意菜单的游戏行为、读取测试存档和性能仍待真机对照。两份现成 Mod 的清单和脚本摘要已记录在本机 `临时文件/tefkernel/baseline-inventory.json`。

预览 ZIP 的 SHA-256 为 `e3baf0865cae298dca349330cd8b872fa6135b6fd6ae066280cb7973cf8ea09e`。编译产物、旧版内核 ZIP、导出检查和原始夹具轨迹在 `临时文件/tefkernel/run-93bcd7c9b72043c6a32a19f2b5bf08bb`。真机在测试配置中可用 TEFManager 的“设置 → 关于 → 导入内核”选择候选 ZIP。导入原版 ZIP 可选回原内核，两次分别留游戏进程日志及进世界回执。

在相邻目录准备 [TEF-Project](https://github.com/lzup333/TEF-Project) 源码仓库，确保它包含下文的固定提交。示例使用 `ANDROID_SDK_ROOT`，按实际安装目录填写 NDK 和 CMake 路径。用 PowerShell 7 执行以下命令可重建旧内核、候选内核、ARM64 夹具与预览 ZIP。加 `-HostZig` 和本机 Zig 路径可在 Windows 运行两版的夹具。旧源码从本地仓库的固定提交导出到临时目录。[构建脚本](https://github.com/zhuxihan123/RustTEFkernel/blob/6079b50a28d9334236f0dcd6d5a99bfda3f5ca87/tools/build-tefkernel-android.ps1)

```powershell
$tefAndroidSdk = $env:ANDROID_SDK_ROOT
.\tools\build-tefkernel-android.ps1 -TefSource '..\TEF-Project' `
    -NdkRoot "$tefAndroidSdk\ndk\android-ndk-r28" `
    -CMakeBin "$tefAndroidSdk\cmake\3.31.6\bin"
```

### 2026-12-11　改为用 Rust 重写 TEFKernel

- 完成项目重规划。首个工程目标是让已有 TEFManager、引导和 LuaLoader 在 Android ARM64 测试实例中使用逐项替换的内核。确定以旧包原样运行、存档双向读回、旧新版同机性能对照作为验收依据。
- 已静态核对 Manager 的安卓内核资源包、Java 引导读取的文件名、内核的 Loader 调用、LuaLoader 的防重逻辑和附加档格式。找到两个已经安装到电脑 Manager 的旧 Mod，读到运行清单与入口脚本，并为各自的实际功能写了验收卡。
- 本轮结果为文档、源码与本机文件核对。新内核代码、启用旧 Mod 的安卓基线、存档对照、兼容率和性能数值均待验证。

## 基线取自哪里

下表对应 [TEF-Project 的固定提交 923fe11](https://github.com/lzup333/TEF-Project/commit/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a)。源码提交、Manager 附带的发行包和手机实际装入的组件须分别登记，同一版本名可以对应不同文件。

| 已核对的对象 | 本轮读到的事实 | 开发时怎样复查 |
| --- | --- | --- |
| Manager 与安卓引导 | 安卓资源包 `tefkernel.zip` 有 `info.json` 和 `libtefkernel.android.arm64-v8a.so`。元数据为 1.4.0、构建 2026110100。Java 引导从 `eternal.future.tefkernel.fileprovider` 取库并调用 `System.load` | 归档 SHA-256 为 `5cace2ca1331bf029f13e058db38b0b4e1cce092b4d89784452a21a458e3c508`，包内动态库为 `778cd7b4830e719f8e9eb4471b649a468fa3dc47ddd2f07ab56c3498f5612c4b`。真机另取实际装入文件或可核对的构建回执。[Manager 安卓资源](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFManager/composeApp/src/androidMain/assets/tefkernel.zip) · [Java 引导](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/tefloader/android-java/src/eternal/future/tefkernel/Tefloader.java) |
| Loader 与原生扩展 | 旧内核从 Loader 取 `ml_create` 的函数表。模块和插件各有自己的入口。部分 SDK 符号是由内核回填的函数指针变量 | 把 Loader 实际消费的符号、签名、数据布局与生命周期记在同一行，并注明是否可空。LuaLoader 的 `reload_mod` 在该源码中为 `nullptr`。[Loader 头文件](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/include/modloader/modloader_core.h) · [SDK 函数声明](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/include/tef_api.h) · [插件符号绑定](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/tefplugin/tpf_core.c) |
| 重复初始化 | `modloader_core.c` 加载时调用 `init_ml`，`runtime.c` 启动时还有调用。LuaLoader 的 `g_ml_inited` 拦住重复初始化 | 核对这两处调用和 LuaLoader 的防重分支，再用计数 Loader 记录目标构建的调用次数、回调注册次数和次序。玩家可见的影响留待同一构建实测。[加载](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/modloader/modloader_core.c) · [启动](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/runtime.c) · [LuaLoader](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel-LuaLoader/src/core/core.cpp) |
| 启用清单与 Mod 路径 | 内核从 `mods/<loader>/enables.txt` 取启用顺序，把 `mods/<loader>/mod/<id>`、私有目录与日志目录交给 Loader。本机两份 Lua 清单的文件名就是 Mod ID | 夹具按这个真实目录摆放，保留原 ID、换行、顺序与私有资源。脚本运行格式由对应版本的 Loader 解释。[内核 Mod 加载](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/mod_core.c) · [Manager 的 Mod 目录](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFManager/composeApp/src/commonMain/kotlin/eternal/future/tefmanager/utils/addon/ModManager.kt) |
| 角色与世界附加档 | 内核格式标识为 `TEFSAVE`，当前头文件版本为 1，读写器在原存档路径后附加 `.tef`。LuaLoader 另管理 `.plr.tef.ll` 和 `.wld.tef.ll` | 复制原版 `.plr`、`.wld`，连同对应 `.tef`、`.tef.ll` 和该样本依赖的其他数据一起备份。标记每个文件属于哪个组件。[格式常量](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/internal/terraria/save/tef_save_format.h) · [内核读写器](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel/src/terraria/common/save/tef_save_format.c) · [LuaLoader 附加档](https://github.com/lzup333/TEF-Project/blob/923fe11bd5c9536cdb3e4603a8d18d1fcd9aec4a/TEFKernel-LuaLoader/src/core/companion_save.cpp) |

小米 15 Ultra 上先前读到的游戏是 `com.and.games505.Terraria` 1.4.6（301763）。单独检查过的 `TerrariaPaid` 安装包虽然显示相同版本与构建，包名、文件摘要不同。两者的兼容结论要分别取得。0.0.2 的启动器能调起现有游戏，只能作为系统启动入口的历史记录。

## 旧 Mod 样本与操作卡

这两份样本取自本机 TEFManager 的 `mods/lzup333.lualoader`。它们都在电脑的启用清单里，运行清单均声明 `schema_version=2`、`api_version=2`。核对出处是清单及 `private/<id>/lib/main.lua`。下面的安卓操作都是**待测**，先在旧内核上完成同一套动作。

| 样本 | 正常入口与对照动作 | 通过条件 |
| --- | --- | --- |
| 青帽测试员 `efmod.test.town_npc` 1.0.1，代码 2 | 从 Manager 启用。进入有合格住房的单人测试世界，切换“允许到访”。为对话和商店另用已住有测试员的存档副本，连续对话四次，再开商店、退出重进 | 到访资格随开关变化。三句对话按脚本顺序循环，第四次回到第一句。商店依次可核对火把、弱效治疗药水、回忆药水三项。重新进世界时资格按脚本复位。样本入口为 `private/efmod.test.town_npc/lib/main.lua`。 |
| 创意菜单 `lzup.lua.creativemenu` 1.2.0，代码 20261203 | 从 Manager 启用，在同一玩家位置用菜单选相同物品、输入固定数量、执行一次，然后关闭再打开。分别记录游戏实际发放的位置和数量。脚本按平台查找游戏方法，要保留安卓分支的结果 | 菜单可操作，发放结果与旧内核该安卓构建一致，只响应一次。禁用后再开游戏，菜单消失。此样本同时覆盖 Lua 界面与直接访问游戏方法的能力。样本入口为 `private/lzup.lua.creativemenu/lib/main.lua`。 |

本机另找到一个标为 LuaLoader 4.0.0.0（61）的安卓候选包，其 `lualoader.tefpkg` 的 SHA-256 为 `34b2030c2b84b4f0a6f5ae779e721d0d5e98e5a117483c603cb9b40ef70e13bd`。本机另有语言资源扩展的 `.tefpkg`，以及独立 RustLoader 导出 `ml_create` 的源码。后两项可扩充原生兼容样本，先核验安卓产物与旧版可用性。语言包显示实际替换的文字才算通过。本地核对文件为 `lua-package/Info.json` 和 `RustLoader/src/lib.rs`。

扩充样本时，覆盖普通 Lua 内容、直接调用游戏接口的 Lua、带原生库的包、资源模块和历史 Loader 版本。每个样本记录包 ID、版本、目标平台、所需 Loader 与测试数据。以该构建上旧版确认可玩的 N 个包作分母，报告候选内核**原包通过 P/N**，同时列出需要修改或重编、发生回归、尚未复测的数量。对每个通过项注明实际参与的内核模块及其实现语言，所用 Loader 单列。必须整包切回旧内核才能工作的样本记为候选失败。旧版本身失败、拿不到实物的样本另列，供排查和补测。

## 每步怎样验收

| 对应开发步 | 必留证据 | 失败时保住什么 |
| --- | --- | --- |
| 1．旧版基线 | 两个原样 Mod 各自和共同启用时的清单、组件及素材摘要、原始回调记录、可见操作和旧版表现 | 封存原始包与同批存档。旧版表现未知的项标待测 |
| 2．Rust 接入 | 对应目标上的 C/Rust 布局对照、实际旧 Loader 的装入结果、独立 Rust 内核的游戏进程构建标识、进入世界事件。按固定源码重建的旧内核和发行旧版分开记录 | 完整退出测试游戏，选回经核对的旧内核，重新进测试世界 |
| 3．启用列表 | 同一输入在两实现中的 ID、顺序、错误码。真机分别启用两个、一个、零个旧包后观察可见结果 | 退出后换回整份旧内核，原启用文件保持可用 |
| 4．生命周期 | 对照两次旧初始化通知的次序，分别记录 Loader 初始化失败、Mod 装入失败后的重试与卸载。核对每次取得和释放的资源、实际回调数及其他 Mod 的行为，附原包进退世界和同机慢帧对照 | 撤销本轮已完成的注册。切换实现要在新的游戏进程中完成 |
| 5．内容接口 | 固定旧 C 调用方验证句柄、回调、ID 的结果，另记游戏里的一次使用、物品与 NPC 可见行为及停用表现 | 保留上一个通过的内容实现，定位到具体接口再替换 |
| 6．附加存档 | 对照文件头 CRC 错误、单段内容 CRC 错误时的新旧读取结果。做旧写新读、新写旧读、换 Mod 顺序、缺 Mod 后恢复及写入中断测试，核对角色、世界、背包、箱子和脚本附加状态 | 从同一关闭时点的快照还原整组数据。恢复前另存当前测试进度 |
| 7．发布候选 | 固定样本通过表、同场景对照数据、首尾十分钟差异和切回旧包后读档结果 | 性能或兼容出现可重复的回归，默认版本仍用已通过的构建 |

记录每次测试时写明日期、测试人、设备与系统、游戏包名与构建、内核和 Loader 摘要、Mod 启用顺序、起始存档编号、操作与时长、预期、实测和原始文件位置。状态使用“源码核对、夹具通过、真机进入世界、真机行为通过、性能实测、失败、未测”中的合适表述。一次进入世界不代表这个世界里的所有 Mod 均可用。

## 性能对照

1. **先测旧内核的波动。** 以能运行这些包的旧内核为 A，候选为 B。固定一部手机、一份游戏、同一 Loader 和包顺序、每轮同一存档副本、画质、刷新率、亮度与充电状态。记录起始热状态，先重复 A 得到旧版波动，再交替 A/B 与 B/A。调试日志和跟踪配置两边一致。
2. **分开看启动和游玩。** 冷启动与已缓存重开分别记。空载和代表性旧 Mod 用于每次较小改动的短对照。变动到每帧回调时，测调用次数、耗时、分配次数和跨语言调用次数。针对某个 Mod 的耗时与整帧实际呈现分别报告。
3. **发行候选做热机对照。** 选择能在旧版重现的真实大包和战斗场景，留战前存档与固定操作路线。建议 A、B 各做三轮，每轮 30 分钟，单列头十分钟、末十分钟和最差一轮。另做连续进退世界十次，在同一静置点比较预热后的内存趋势。小米结果标小米机型，中端机的结论用对应设备另测。
4. **保留原始数据。** 取游戏画面实际呈现的帧间隔，统计 P95、P99。P99 表示约 99% 的帧间隔落在这个值以内。在 60 Hz 设置下另报超过 33.3 ms 的帧数、总帧数和占比。记录游戏与必要服务同一时刻的合计 PSS（按共享比例折算的内存）、热状态、异常退出和保存结果。采不到游戏画面呈现时间就标缺测，游戏线程 tick 另列。旧原型的 `frame-report` 可分析单一游戏画面层的 `present_ns` 序列。[Perfetto FrameTimeline](https://perfetto.dev/docs/data-sources/frametimeline) · [Android 内存观测](https://developer.android.com/tools/dumpsys#meminfo)
5. **按事先写下的口径判定。** 先用 A 的重复运行记录各指标的波动区间与测量精度，再跑 B。P99 或长帧占比在多数配对轮次恶化、幅度超过对应基线波动时，判为回归，复查热状态并定位到具体改动。差异落在波动内记为“本次未检出差异”。出现丢档、物品串号、重复触发或可重复崩溃时，直接退回上一个通过的候选。热机大包或目标机型缺测时，公布已有样本结果，保留该项性能结论。
