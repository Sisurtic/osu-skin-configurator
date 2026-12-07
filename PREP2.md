# osu-skin-configurator GPUI 重构 · 第二阶段报告（PREP2）

- 日期：2026-12-07
- 依据：`PREP.md`（§2 布局草案、§1.7 壳盘点、§4 不确定项）、`GPUI-AUDIT.md`（B3/B4）
- 工作目录：`~/workspace/projects/osu-gpui-prep/`（本阶段全部产物；未向 GitHub 推任何东西，未改动 Tauri 仓库）
- 环境：Linux x86_64 虚拟机，Rust/cargo 1.90.0，CPU 配额约 1.5 vCPU

**一句话结论：工作区三层结构已搭好；使用模式里程碑的壳代码不只是骨架——它已经在本地通过了 x86_64-pc-windows-msvc 目标的全量类型检查（整个 workspace、--all-targets、零错误零警告）。没验证的是链接与运行时：真机构建（Run-GPUI.bat）是下一步。**

---

## 1. 版本组合（与 FlyingPan 完全一致）

根 `Cargo.toml` 的 `[workspace.dependencies]` 只钉大版本，解析结果与 FlyingPan 的 Cargo.lock 逐一对齐：

| 依赖 | 钉的约束 | Cargo.lock 解析 | 来源 |
|---|---|---|---|
| gpui | `0.2.2` | **0.2.2** | crates.io（与 FlyingPan 同） |
| gpui-component | `0.5.0` | **0.5.1** | crates.io（FlyingPan 锁的也是 0.5.1） |
| gpui-component-assets | `0.5.0` | **0.5.1** | crates.io |
| windows-sys（osc-platform 直接依赖） | `0.59` | 0.59.0 | 与原 src-tauri/Cargo.toml 一致 |
| winreg | `0.52` | 0.52.0 | 同上（它自带一份 windows-sys 0.48 传递依赖，与原版相同） |

GPUI API 用法全部对着 FlyingPan 的真实代码与本机缓存的 gpui-component 0.5.1 源码核对，没有凭记忆写的 API。

## 2. 工作区最终结构

```
osu-gpui-prep/
├── Cargo.toml / Cargo.lock     # workspace: members = crates/*, apps/*
├── .gitignore                  # /target
├── PREP.md / PREP2.md
├── Run-GPUI.bat                # 真机构建+启动脚本（见 §5）
├── crates/
│   ├── osc-core/               # ← 第一阶段的 core/ 原样迁入（见 §3.1）
│   └── osc-platform/           # 新建（见 §3.2）
│       ├── Cargo.toml          # 依赖只挂 cfg(windows)：windows-sys 0.59 + winreg 0.52
│       ├── icons/osp.ico       # 复制自 src-tauri/icons/osp.ico（file_assoc 嵌入用）
│       └── src/
│           ├── lib.rs
│           ├── foreground.rs   # 已实现（搬运）
│           ├── file_assoc.rs   # 已实现（搬运+签名改造）
│           ├── global_shortcut.rs  # 接口草案，未实现
│           └── single_instance.rs  # 接口草案，未实现
└── apps/
    └── osc-gpui/               # 新建（见 §3.3）
        ├── Cargo.toml
        ├── assets/locales/{en,zh-CN}.json   # 复制自原 renderer 语言文件
        └── src/
            ├── main.rs         # 启动流程 + 使用模式根视图（763 行）
            └── ui_text.rs      # UI 文案查表（键与原 renderer 完全一致）
```

## 3. 各 crate 职责与状态

### 3.1 osc-core（已验证）

- 从 `core/` 迁到 `crates/osc-core/`，内容零改动（examples/tint_bench 一并迁入）。
- 迁完在 workspace 下重跑：`cargo test -p osc-core` → **57 passed; 0 failed; 1 ignored**，与第一阶段一致（ignored 仍是原有的 golden 再生成用例）。
- Windows 目标下也通过 check（含在 §4 的全量检查内）。

### 3.2 osc-platform（已实现部分已验证；草案部分只有签名）

| 模块 | 状态 | 说明 |
|---|---|---|
| `foreground` | ✅ 已实现、已验证 | 逻辑与原 `foreground.rs` 逐行一致；唯一改动：`is_self_focused(_app: &AppHandle)` → `is_self_focused()`（原参数本就未使用，检查纯按 PID）。已在 windows-msvc 目标下真实编译通过——不只是 cfg 掉的空壳。 |
| `file_assoc` | ✅ 已实现、已验证 | 注册表逻辑逐行搬运。两处改造：① 原 `app.package_info()` 恒真空检查（意图是「仅打包时注册」）改为调用方参数 `register(enabled: bool)`，壳决定是否启用；② `osp.ico` 改为嵌入本 crate 的 `icons/osp.ico`。windows-msvc 目标编译通过。**注意：壳目前还没有调用它**（何时启用属壳生命周期设计，见 §6）。 |
| `global_shortcut` | 📝 接口草案 | 只有类型与签名：`HotkeyBinding{id, vk, modifiers}`、`HotkeyEngine::{start, reload, shutdown}`，函数体 `unimplemented!()`。模块文档写清了真实实现要做的四件事（RegisterHotKey 线程+消息泵、回调只传 id、reload 全量替换语义、Drop 清理），以及业务逻辑（扫绑定、foreground 门、编辑模式门）不在引擎内。 |
| `single_instance` | 📝 接口草案 | `try_acquire(callback) -> AcquireOutcome::{Primary(guard), Forwarded}`，函数体 `unimplemented!()`。模块文档写清要复刻的语义（命名 mutex + 命名管道转发 argv、冷启动自扫 argv、`.osp` 解析 helper 的归属）。 |

Linux 上 `cargo check -p osc-platform` 通过（Windows 代码 cfg 掉，只剩非 Windows 存根）。

### 3.3 apps/osc-gpui（代码完成，Windows 目标类型检查通过；运行时未验证）

启动流程照 PREP §1.7 第 11 条复刻 Tauri 顺序：

```
migrate_to_data_dir(data_dir, legacy_dir) → config_store::load
→ i18n::init() + 按 config.locale set_locale
→ osu_path 缺失时 auto_detect() 并回存 config
→ scan_skins → 预选 last_skin（不存在则第一项）→ load_skin
```

- 配置目录由壳按 Tauri 的 identifier `com.citrusis.osu-skin-configurator` 自行推导（Windows：`%LOCALAPPDATA%\<id>` 为现行目录、`%APPDATA%\<id>` 为迁移源），与 PREP §1.4 的调用方义务对齐，老用户 config.json 能被找到。Linux 分支是 XDG 推测映射，只为本地 check，不影响 Windows。
- 窗口：1280×800 居中、最小 1140×638（对齐 tauri.conf.json），标题取 `app.title` 文案（"osu! Skin Configurator"），深色主题，字体照 FlyingPan 的结论钉 `Microsoft YaHei UI`。
- 文案：`ui_text` 模块直接加载原 renderer 的 `en.json` / `zh-CN.json`（复制进 `assets/locales/`），键名与 JS 版完全一致；语言状态由 osc-core 的 i18n 持有，查表顺序 当前语言 → 英文 → 键本身（按任务要求缺键回退英文）。其余四种语言的字典是纯数据补充，后续放文件即可。

## 4. 本地验证记录（命令与结果原文口径）

| 检查 | 结果 |
|---|---|
| `cargo test -p osc-core`（Linux） | ✅ 57 passed; 0 failed; 1 ignored |
| `cargo check -p osc-platform`（Linux） | ✅ Finished（存根编译） |
| `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（MSVC 垫片环境） | ✅ **Finished，零错误、零警告** |
| `cargo check -p osc-gpui`（Linux 目标） | ❌ 卡在依赖层，未到达本 crate（见下） |

Windows 目标检查的方法与边界（如实记录）：

- 方法：复用 FlyingPan 批次验证用的假 MSVC 垫片（`~/workspace/.msvc-shims-backup/` 的 cl.exe/lib.exe，只生成空对象文件）+ `CC/CXX_x86_64_pc_windows_msvc` 指向垫片 cl.exe；`CARGO_TARGET_DIR` 与 `TMPDIR` 必须指向真实磁盘（本机 /tmp 是 512MB tmpfs，第一次尝试就因写满导致链接器 Bus error 和 rmeta 写失败，属环境问题）。
- 垫片下第一轮还卡在传递依赖 `psm 0.1.32` 的 build script（它用宿主 `cc` 去汇编 Windows 目标的 .s 文件而失败）；把 `CC_x86_64_pc_windows_msvc` 指到垫片 cl.exe 后通过。
- 第一轮本 crate 报错 5 个，已全部按编译器提示修掉：缺 `gpui::prelude::FluentBuilder` 导入（`.when` 不可用，4 处）、`Button::new` 的 id 不能用 String（改用 `(&str, u64)` 元组——编译器列出的合法 From 实现之一）。修后复检全绿，且已对新代码跑 `cargo fmt`。
- **边界**：`cargo check` 不做链接，且垫片下 C/汇编依赖（sqlite3、psm 等）产出的是空对象——所以「Rust 代码类型正确」是真验证，「能链出 exe、能跑起来」不是。真机构建才是链接与运行时的验收。

Linux 目标 check 的原文报错（依赖层，与本项目代码无关）：

```
error[E0425]: cannot find value `ENOATTR` in crate `libc`
  --> xattr-0.2.3/src/sys/mod.rs:12:56
error: could not compile `xattr` (lib) due to 1 previous error
```

`xattr` 是 gpui 的 Linux 侧依赖（文件对话框栈），与本机 libc 0.2.191 不兼容；Windows 构建根本不编译它。按任务要求未在 Linux 上继续强凑。

## 5. Run-GPUI.bat

已放在工作区根目录，仿 FlyingPan 的 Run.bat：切到 `apps\osc-gpui` 执行 `cargo build`（增量，保证启动的不是旧构建），失败停住报错，成功后 `start` 工作区根 `target\debug\osc-gpui.exe`。CRLF 行尾。

## 6. 使用模式里程碑功能对账

以原前端 `app.js` / `preset-selector.js` 与审计 B3 为据，逐条对账：

| 原版使用模式功能 | 本阶段 | 说明 |
|---|---|---|
| 皮肤列表（名称、预设数、自然排序） | ✅ 已实现 | scan_skins 原样提供排序与计数 |
| 预选上次皮肤、切换皮肤全量刷新 | ✅ 已实现 | 切换时写回 config.last_skin（对齐 Tauri 的 setLastSkin 语义） |
| 刷新/重扫按钮 | ✅ 已实现 | 重扫列表并重载当前皮肤 |
| 预设/分组交错树（层级缩进） | ✅ 已实现 | 按 rootChildren 递归展开，与原版同构 |
| 分组折叠/展开 | ⚠️ 部分 | 可折叠，初值取存储的 collapsed；**折叠状态不回写** config.osp（原版经 groups_set_collapsed/set_table_state 持久化） |
| 预设选择 | ⚠️ 部分 | 点击切换多选已实现；原版区分普通单选与表格组勾选两种选择模型，本阶段未区分 |
| 行激活（重算、锁定/禁用目标、高亮与来源标记） | ❌ 未做 | 算法只有 JS 版（computeActivationTargets），待移植；核心库存储层（table_activations、remap）已就位 |
| 预览图（悬停/选中、单图/动图/序列帧） | ❌ 未做 | 下一阶段（见 §7） |
| 应用：单个预设 | ✅ 已实现 | apply_preset，状态行显示 INI/文件/染色计数 |
| 应用：多个预设 | ✅ 已实现 | apply_multiple_presets |
| 应用：整个分组 | ✅ 已实现 | 分组行内 Apply 按钮 → apply_group（自身动作+全部子预设） |
| 应用确认对话框（动作计数、警告分组展示） | ❌ 未做 | 本阶段直接应用；警告只在状态行计数（apply.appliedWithWarnings），不展开明细 |
| 应用结果反馈 | ✅ 已实现 | 状态行文字（成功摘要/警告计数/失败原因，后端错误串走 i18n） |
| 全局热键触发应用 | ❌ 未做 | 引擎为草案（§3.2） |
| 每皮肤强调色、自定义文本/链接卡片 | ❌ 未做 | scan_skin 已带出 accentHue/customText/skinLink，未渲染 |
| 语言切换入口 | ❌ 未做 | 语言状态与字典已接通（中英），缺切换 UI |
| osu! 路径手动设置（选文件夹对话框） | ❌ 未做 | 仅自动检测+读配置；路径缺失时只有提示文案 |
| 模式切换（使用/编辑） | ❌ 未做 | 编辑模式不在本里程碑 |
| 交互音效/音量 | ❌ 未做 | 审计 B4-4，后续引入 Rust 音频库时再做 |

## 7. Windows 首构建风险清单

类型检查已过，风险集中在链接与运行时，按可能性排序：

1. **链接阶段未验证**：真机构建是第一次真实链接（含 sqlite3/psm 等 C/汇编依赖的真编译）。这些都是 gpui 0.2.2 生态的常规依赖、FlyingPan 已在真机验证同组合，出问题概率低，但若报错先看是不是某个 C 依赖的工具链问题，不要怀疑壳代码。
2. **AssetSource 形态**：壳直接用 `gpui_component_assets::Assets` 作唯一资源源；FlyingPan 用的是自家图标 + 组件资源的 CompositeAssets。若启动时 gpui-component 组件因缺资源 panic/空白，按 FlyingPan 的 `ui/assets.rs` 改成复合源。
3. **默认标题栏手感**：本里程碑用 GPUI 默认标题栏（非原版 decorum overlay 自绘），窗口拖拽/最大化/Snap Layout 的实际手感要真机对照原版（审计 B4-2 的平台层风险仍未消除，只是从编译问题变成了验收问题）。
4. **字形覆盖**：行首的 ▸/▾ 与选中标记 ✓ 依赖系统字体（Segoe UI / Microsoft YaHei UI 均有），真机扫一眼即可确认。
5. **同步应用的卡顿**：apply 在 UI 线程同步执行，文件多的大预设可能让窗口短暂无响应；真机若明显，照 FlyingPan 的模式把 apply 挪到 `background_executor`。
6. **file_assoc 未接线**：`register(enabled)` 已备好但壳未调用——真机构建后决定启用时机（建议：打包构建首帧后调用，dev 构建传 false）。

## 8. 下一步建议（按序）

1. **真机构建修错**：用户在 Windows 跑 Run-GPUI.bat，把首构建输出与启动后的窗口截图/现象回传，按报错逐个修（重点盯 §7 的 1、2 两条）。
2. **行激活算法移植**：把 `computeActivationTargets`（preset-selector.js，纯函数部分）逐行移植成 Rust（放 osc-gpui 的状态层或新开 osc-selector 小模块），连同视觉高亮与来源标记一起做；这是使用模式与原版差距最大的一块。
3. **预览图显示**：先静态图（GPUI img 元素按路径加载，天然绕开 A3 的 base64 问题），再按审计 B4-3 路线做动图帧解码（序列帧轮播先行，APNG/WebP 单文件随后）。
4. **补齐使用模式边角**：折叠状态回写、确认对话框（含警告明细）、语言切换入口、路径设置对话框、每皮肤主题色。
5. **编辑模式**：按审计路线 ini → file-copy → layer → tint → preset（拖拽与激活绑定 UI 最后）。
