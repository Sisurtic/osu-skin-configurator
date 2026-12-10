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

---

## 布局修复（第 1 轮）

真机首跑反馈：界面布局全乱。本轮目标经用户追加要求改为**按原 Tauri 版使用模式的布局规格复刻**（不再是自由发挥的树列表）。规格来源（只读）：原仓库 `src/renderer/css/variables.css`、`css/layout.css`、`css/components.css`、`index.html`、`js/components/preset-selector.js`、`js/components/skin-list.js`。

### 关键核对结论（与任务预设不同的一点）

原版使用模式右侧**不是卡片网格**。`preset-selector.js` 的 render 结构是：选择器头部（标题+提示 / 皮肤元信息卡）+ 列表区，列表是「分组标题行 + 预设行」的分区结构：普通分组递归渲染（`renderGroupTree`），预设行（`renderPresetRow`）由**单选圆点（radio）+ 名字 + 快捷键徽章**构成，点击在组内单选并由工具栏的「应用」按钮统一应用；表格组是另一套「标签 + 选项片」渲染（`renderTableGroup`）。本轮按此同构复刻普通分组路径；表格组与 hover 预览浮层列入无法等价项。

### 原版布局规格表（数值出自上述 CSS，代码逐项对齐）

| 元素 | 原版数值 | 出处 | GPUI 实现 |
|---|---|---|---|
| 全局工具栏 | 高 48px，bg-secondary，底部 1px border，padding 0 16px，gap 12px | layout.css `.toolbar` / variables `--toolbar-height` | 顶栏 `h(48)`、`px_4`、`gap_3`，flex_none |
| 工具栏路径文本 | 12px，text-muted，max-width 400px，省略截断，左侧 1px 分隔线（margin-left 8 / padding-left 10） | layout.css `.toolbar__path` | `max_w(400)` + truncate + `border_l_1` |
| 应用按钮 | `.btn--secondary .btn--sm`：bg-tertiary、1px border、text-primary、padding 4px 10px、12px、圆角 4px；禁用 opacity 0.4 且 pointer-events:none；带 ▶ 图标 | index.html `#btn-apply-preset` / components.css | 同数值 div 按钮；禁用时 `opacity(0.4)` 且不挂 on_click |
| 侧栏 | 宽 280px（min 200），bg-secondary，右 1px border | variables `--sidebar-width` / layout.css `.sidebar` | `w(280)`、`flex_none`、bg-secondary |
| 侧栏小节标题 | padding 10px 14px，11px，600，大写，字距 0.5px，text-muted | layout.css `.sidebar__header` | 同数值；大写在渲染时对文案做 uppercase |
| 皮肤行 | padding 8px 10px，gap 10px；名字 13px 600、单行省略；选中 bg = accent-bg 且文字 accent 色；hover bg-hover | components.css `.skin-item` | 行高 34px（= 8+18+8），名字 truncate |
| 皮肤计数徽章 | 仅 count>0 显示；11px，bg-tertiary，text-muted，padding 1px 7px，圆角 10px（pill），文案 `{count} preset(s)` | components.css `.skin-item__badge` / skin-list.js | 同数值 pill |
| 选择器容器 | padding 24px 16px | components.css `.preset-selector` | 头部 `pt(24) px_4`，列表 `pb(24)` |
| 选择器头部 | h3 16px（文案 `selector.heading` = “Presets”）+ 提示 12px text-muted；与内容间距 16px | preset-selector.js render / `.preset-selector__header` | 同数值两行文本块 |
| 列表区 | flex-1 独占滚动，padding 8px 12px 8px 0 | `.preset-selector__list` | 滚动元素 flex_1/min_h_0，内层 `pt(8) pl_4 pr(28)`（多出的右边距给滚动条让位，见无法等价项） |
| 分组块 | margin-bottom 4px | `.preset-group` | 分组行 `mt(4)`（首行除外）+ 列表 gap 2px 近似行间距 |
| 分组标题行 | padding 8px 8px 6px，gap 8px；caret 图标；标签 10px/500/text-muted/字距 0.5px；计数 `[n]` 12px text-muted；底部 2px 主色渐变下划线（色相随深度 +25°），折叠时不画下划线 | `.preset-group__header` / `__label` / `__count` / `__header-underline` | 行高 28px + 2px 实色 accent 条（色相 = 140 + depth*25） |
| 分组子容器 | padding-top 4px；背景逐层压暗：黑 veil (depth+1)*17%，层层叠加 | `.preset-group__children` | 扁平行为每行算等效实色 `depth_shade(depth)`：L = 10% * Π(1-(d+1)*17%) |
| 预设行 | padding 6px 8px，margin 1px 0，gap 8px，圆角 4px；hover bg-hover；选中（editing）bg accent-bg | `.preset-group__item` | 行高 28px，左右以 margin 模拟（ml = 缩进、mr 2），圆角 4px |
| 单选圆点 | 16×16，圆，2px border；选中 border+bg 均为 accent，带辉光 | `.preset-radio` | 同数值（辉光未做，见无法等价项） |
| 预设名 | 12px，flex-1，单行省略 | `.preset-group__name` | `flex_1 min_w_0 truncate`，12px |
| 快捷键徽章 | 10px，色相 +20° 的 shortcut 色，bg 同色 15%，1px 边框同色 45%，padding 1px 6px，圆角 4px | `.preset-group__shortcut` | 同数值（分组与预设行都支持，数据来自 Row.shortcut，本轮新增字段） |
| 居中卡片（空状态） | max-width 520，bg-secondary，1px border，圆角 12，padding 32；标题 16px，描述 13px text-secondary；外层 padding 40 居中 | layout.css `.card` / `.centered-view` | 同数值（卡片顶部 48px 图标未做，见无法等价项） |
| 颜色变量 | text 91/69/44（灰阶明度）；bg 10 / secondary 240-5-15 / tertiary 240-8-20 / hover 240-6-22；accent hsl(140,60%,65%)，accent-bg 同色 10%；border 240-4-24；danger 0-80-65；success 120-80-65 | variables.css | main.rs 内 `hsl()/hsla()` 调色板函数逐项对齐，**不再使用 gpui-component 主题色画主体**（主题仅剩字体与 Button 基础设施） |
| 圆角 | radius 8 / sm 4 / lg 12 | variables.css | 按钮与行 4，卡片 12 |

### 截图 4 个问题的根因与修法

1. **顶栏重叠 / 幽灵「应用」**：根因有二——(a) 第二阶段把工具栏放在右侧列内、且分组行自带「应用」按钮，与原版入口位置不符，首个分组行被滚动区上沿裁掉一半时它的按钮就成了浮在内容区的重影；(b) 行高被内容撑大后滚动几何错位（见问题 2 的机制）。修法：按原版改为全局工具栏（48px、flex_none、不参与滚动）独占顶部，应用按钮只在此一处；右侧列改为「选择器头部（flex_none）+ 列表（flex_1/min_h_0 独占滚动）」；分组行不再画应用按钮（`apply_group` 保留待表格组里程碑，已标 dead_code 并注释）。
2. **皮肤列表行高不一、折行挤压、计数贴边**：根因是名字容器只有 `overflow_hidden`、没有 nowrap——文本折成多行后，`items_center` 的 flex 子项按内容定高，超出行高（30px）的文字直接画到相邻行上；计数是无固定宽的普通文本，被长名字挤压。修法：按原版规格，名字 `flex_1 + min_w_0 + truncate()`（gpui Styled 的 truncate = overflow hidden + whitespace nowrap + text ellipsis，与 CSS 的 text-overflow 三件套等价，FlyingPan 列表行同款用法），行固定 34px + `flex_none + overflow_hidden`；计数改原版 pill 徽章（固定内边距、nowrap、仅 count>0 显示）。
3. **预设树行距/缩进乱、文字被裁、摘要贴边**：原版根本没有「动作摘要」列——那是第二阶段自创的，摘要文本无 nowrap 在 30px 行内折行外溢是裁切主因。修法：删摘要列，回到原版三元素行（radio + 名字 + 快捷键徽章）；缩进改为每级 24px 的左 margin（原版靠 children 容器嵌套 + 行 padding 8px，本扁平实现以 ml 等效）；行高统一 28px（原版 6+16+6）+ flex_none + overflow_hidden，分组标题行按规格表复刻（10px 标签、[n] 计数、2px 下划线、逐层压暗背景）。
4. **选中态**：保留整行高亮的做法，但按原版对齐具体样式——皮肤行选中 = accent-bg + accent 文字；预设行选中 = accent-bg + radio 实心 accent。所有行高固定且高亮只改背景/边框色，不改尺寸，无布局跳动。

### 无法等价项（与最接近做法）

| 项 | 差异 | 本轮做法 |
|---|---|---|
| CSS grid | 原版编辑器大量用 grid；使用模式主体是 flex，无 grid 依赖 | 无影响，不涉及 |
| 分组下划线渐变 | CSS linear-gradient（accent → accent 深色） | GPUI 背景渐变 API 未在 FlyingPan 代码中验证过，用同色相实色 2px 条，色相随深度 +25° 与原版一致 |
| 逐层压暗 | CSS color-mix 黑 veil 叠加（半透明合成） | 扁平行列无法嵌套容器，改为逐行算等效实色（公式见规格表），视觉等价 |
| hover 预览浮层 + 预览面板 | 原版右侧有可拖拽分隔的预览区，hover 预设显示预览图 | 本期不做（与第二阶段范围一致）；列表因此占满原版 body 宽度，与原版「无预览时」的布局一致 |
| 表格组渲染 | 原版是「行标签（60px）+ 选项片换行排布」的表格形态 | 本轮按普通分组渲染（标题+子行）；选项片形态列为下一里程碑，需先移植行激活算法 |
| 选择语义 | 原版点击 = 组内单选（radio），多组各保留一个 active | 本轮保留第二阶段的多选切换语义（点选可叠加/取消），仅视觉复刻 radio；语义对齐需与行激活一起做，列入下一里程碑 |
| 滚动条 | 原版隐藏滚动条（scrollbar-width:none） | gpui-component 滚动条始终可见；列表右边距加大到 28px 避免压字 |
| 图标 | 原版 SVG sprite（文件夹、caret、play 等） | caret/play 用文本字形（▾/▸/▶）；文件夹图标与卡片 48px 图标未做（需 SVG 资源管线） |
| radio 辉光 | CSS box-shadow 辉光 | 未做（GPUI 阴影与 CSS 语义不同，收益低） |
| 状态反馈 | 原版 toast 浮层 | 以工具栏内状态文本近似（成功绿 / 失败红 / 右对齐截断） |
| 皮肤元信息卡 | 头部右侧两行自定义文本 + 链接竖条 | 未做（第二阶段已列未做项，数据在 skinMeta，本轮不扩范围） |

### 验证

- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同 §4，另需把垫片目录加入 PATH 并设 `AR_x86_64_pc_windows_msvc` 指到垫片 lib.exe）：**零错误、零警告**（一度出现的 Row 未读字段警告已通过给 `has_actions` / `ini_count` / `file_count` 加 `#[allow(dead_code)]` 并注明用途清除——这三个字段是为应用对话框与表格组里程碑保留的行模型数据，原版行上本就不显示）。
- 功能行为未动：皮肤列表、预选、重扫、分组折叠、预设多选、三条应用路径的调用代码（apply_selected / apply_group / summarise）与 i18n 反馈均保持，仅 UI 入口位置按原版调整（应用统一到工具栏；分组应用按钮移除，函数保留）。
- 未做链接与真机运行验证：仍需用户在 Windows 上跑 Run-GPUI.bat 验收本轮布局。

---

## 布局修复（第 2 轮）

真机第二跑反馈：「界面差很多」。本轮拿到了原版同皮肤（TeR）截图做对照，并逐条回 CSS/JS 查根因。凡任务描述与原版源码冲突处，**数值以 CSS 为准、结构以 preset-selector.js 的 render 输出与原版截图为准**，冲突点在下文逐条标注。

### 逐条记录（原版依据 → 旧写法问题 → 新写法）

**1. 皮肤名「居中 + 偏粗」**
- 依据：`components.css .skin-item`（padding 8px 10px、gap 10px、13px、color text-secondary）、`.skin-item__name`（**font-weight: 600**、flex 1、省略三件套）、`.skin-item__icon`（无独立规则，吃 `.icon` 的 1.15em 与 currentColor）。skin-list.js 第 61–64 行：行结构 = 文件夹图标 + 名字 + 徽章。
- 旧写法问题：字重 600 其实与 CSS 一致（任务描述的「常规字重」与 CSS 冲突，以 CSS 为准保留 600）。「居中感」经对 GPUI 截图逐行量测证伪：多行文字首个亮像素 x≈18（150% 缩放下 ≈ 逻辑 12px = 左 padding 10px + 边框），本就是左对齐；观感来自 (a) 缺文件夹图标，左侧没有视觉锚点；(b) 皮肤名多以 `-`、《 等细笔画装饰字开头，主体字形起点天然靠右。
- 新写法：行首补原版文件夹图标（16px，颜色随行状态：未选 text-secondary、选中 accent），对齐代码不动；行高按 CSS 重算为 36px（8 + 13×1.5 + 8 ≈ 35.5）。

**2. 预设行变黑色圆角块**
- 依据：`components.css .preset-group__item`（padding 6px 8px、**margin 1px 0（仅垂直）**、gap 8px、圆角 4px、**background 透明**，hover 才 bg-hover，选中 `--editing` 才 accent-bg）；压暗在 `.preset-group__children` 容器上（黑 veil (depth+1)×17% 叠加），不是每行一块底色。
- 旧写法问题：第 1 轮把 depth_shade 当每行底色，又加了列表 gap 2px 与行左右 margin（ml 缩进、mr 2），行与行之间露出 bg-primary，于是每行成了一块悬空的深色块；且 24px/级缩进是自创的——量测原版截图证实普通分组树**没有横向缩进**（STD 展开符与子分组 Cursor 标记的 x 起点仅差 ≈3px），层级只靠压暗表达。
- 新写法：行全宽无左右 margin、无列表 gap；每行外层 = 全宽 div（底色 = 该行所在区域的等效压暗实色、上下各 1px padding 还原 margin 1px 0 的节奏），内层 = 高 30px（6+12×1.5+6）、padding 0 8px、圆角 4px 的透明行，hover/选中才上 bg-hover/accent-bg。缩进全部删除。

**3. 分组下划线过艳**
- 依据：preset-selector.js 第 1380 行：`linear-gradient(90deg, hsl(H+depth*25, 60%, 65%), hsl(H+20+depth*25, 60%, 45%))`，H = 当前皮肤 accentHue；`.preset-group__header-underline` 高 2px。
- 旧写法问题：第 1 轮用渐变**起点**的亮色（65% 明度）做全宽实色，等于把整条线按最亮端铺满。
- 新写法：实色取渐变中点 `hsl(H+depth*25+10, 60%, 55%)`（色相为两端中点、明度为两端均值），仍是 2px。
- 出现范围的更正：任务描述称「只有顶层分组画线」。查 renderGroupTree：下划线对**任意深度展开的普通分组**都渲染（第 1380 行 `!isCollapsed` 即画，与深度无关）；原版截图里只有 STD 一条，是因为其余顶层分组当时都折叠。本轮按 JS 行为实现（展开的普通分组都画、折叠不画、表格组不画），与截图表现一致。若用户希望只限顶层，再按此条改。

**4. 整体背景过黑**
- 依据：`variables.css`：--bg-primary hsl(0,0%,10%)、--bg-secondary hsl(240,5%,15%)、--bg-tertiary hsl(240,8%,20%)；压暗公式同第 2 条（基于 bg-primary 的 10% 明度叠 veil）。
- 旧写法问题：调色板数值本身没错；过黑来自第 2 条的几何错误——每行底色被画成独立块后，深层行（depth 3 的等效明度 ≈2.7%）以大面积纯色块出现，且块间缝隙露出 10% 底色，对比之下更显黑。原版同一深度同样暗，但那是连续容器的渐进压暗、且行本身透明，视觉上是「一片渐暗的区域」而非「一堆黑块」。
- 新写法：随第 2 条改为连续区域后解决；depth_shade 公式不变（L = 10% × Π(1−(d+1)×17%)，它就是原版 veil 叠加的等效实色）。

**5. 「预设选择」标题区**
- 依据：preset-selector.js 第 238–241 行：h3（`selector.heading`）+ 其下 12px text-muted 的 hint；`components.css .preset-selector__header h3`（16px、margin 0 0 4px）、base.css h3（600）；`.preset-selector` padding 24px 16px、头部 margin-bottom 16px、align-items flex-end。
- 旧写法问题：数值第 1 轮已对齐（16px/600），但头部处在内容列里、与列表的间距靠列表内边距凑，和原版「头部 flex-end 对齐 + 元信息卡同排」结构不同。
- 新写法：结构按原版重排（见第 9、11 条），数值保持 16px/600 + 4px 行距 + 头部下 16px。

**6. 工具栏构成**
- 依据：index.html 第 101–117 行 + `layout.css .toolbar/.toolbar__left/.toolbar__path/.toolbar__icon-btn`：左侧依次是语言、音量、快捷键、颜色变量、刷新五个幽灵图标按钮（padding 5px、图标 16px、组内 gap 4px），然后是路径；右侧是「▶ 应用」（btn--secondary --sm）+ 模式切换按钮。`.toolbar__path` 是 **纯文本 span**（12px、text-muted、max-width 400px、左分隔线），不是输入框。
- 旧写法问题：第 1 轮只对齐了「48px 全局顶栏」，内容构成不对：刷新做成了右侧文字按钮、路径占位在未设置时显示空串、没有模式切换按钮、左侧图标组缺失。
- 新写法：按 index.html 顺序全量重排；图标用原版 sprite 的原始 SVG（见第 8 条）；语言/音量/快捷键/颜色变量四个按钮与模式切换按钮本期为占位（形态一致、无动作，模式切换在原版截图中是「✎ 编辑模式」图标+文字形态，按截图取 `mode.edit` 文案）；刷新接 rescan；未设置路径时显示 `app.pathUnset` 文案。状态文本仍保留在工具栏中段（toast 的替代，见无法等价项）。

**7. 侧栏头部、搜索框、徽章文案**
- 依据：index.html 第 125–133 行（头部 = 文件夹图标 + 「皮肤列表」，右 `#skin-count`；其下 `.search-input`）；layout.css `.sidebar__header`（10px 14px、11px、600、大写、text-muted、space-between）；components.css `.search-input`（margin 8px；input：padding 6px 10px、bg-primary、1px border、圆角 4px、12px、placeholder text-muted）；skin-list.js 第 64 行徽章文案 = i18n `skinlist.presetCount`（「{count} 预设」）。
- 旧写法问题：第 1 轮头部只有左标签（计数被拼进标签文本里）、漏了搜索框、徽章位置对但头部结构不对。
- 新写法：头部改 space-between（左图标+标签、右 `(101)` 形式计数）；补搜索框并接上真实过滤（gpui-component InputState + Change 订阅，按名字不区分大小写子串过滤，与原版 skin-search 行为一致）；徽章文案本来就走 `skinlist.presetCount`，保持。

**8. 图标管线（新增）**
- 依据/做法：把 index.html sprite 中 10 个 symbol（lang、volume-3、keyboard、palette、refresh、play、edit、folder、caret-down、caret-right）按原始路径数据提取为 `apps/osc-gpui/assets/icons/*.svg`，用 FlyingPan 的 CompositeAssets 模式（rust-embed 内嵌 + 回退 gpui-component 资源）加载，`svg().path(...).text_color(...)` 渲染——与 FlyingPan `ui/icons.rs` 的 `app_icon` 同款。caret-right 的原版图元本身就是一根粗横线（sprite 里 points 为水平线），与原版截图中折叠分组的「小横条」标记完全吻合；展开用 caret-down 的 chevron。

**9. 主区域左右分栏 + 提示区**
- 依据：`components.css .preset-selector__body`（flex、gap 0）、`__list`（flex 1、padding 8px 12px 8px 0）、`__divider`（宽 4px、bg border、圆角 2px、margin 8px 0、可拖拽）、`preset-preview-panel`（flex 0 0 40%、padding 20px）、`__empty`（13px、text-muted、居中、margin auto）；文案 = preset-selector.js 第 49 行的五个 i18n 键（hoverHint / hoverHint2 / 空行 / clickSelect / rightClickShortcut / ctrlMulti），GPUI 词典中均已存在。
- 旧写法问题：第 1 轮列表占满 body，没有分栏与提示区（当时列为无法等价项的「预览面板未做」，本轮按用户要求补结构）。
- 新写法：body = 列表（flex 1、内边距 8/12/8/0）+ 分隔条（4px 实色，静态不可拖）+ 提示面板（宽 40%、padding 20、五段文案居中）。预览图与 hover 切换仍留下里程碑。

**10. 每皮肤主题色**
- 依据：app.js 第 450、750 行（applyAccent 把 scan 结果的 `accentHue` 写进 `--accent-hue`，全套 accent 派生色随之变）；preset-selector.js 第 105 行（下划线渐变同样读 skinMeta.accentHue）；osc-core `preset_manager.rs` 第 1393 行：scan_skin 返回值顶层即带 `accentHue`（及 customText1/2、skinLink）。
- 旧写法问题：第 1 轮把色相写死 140（默认绿），TeR 这类皮肤应是黄色（原版截图中选中行与下划线都是黄/黄绿）。
- 新写法：load_skin 时读 `accentHue` 写入视图状态，全局 accent、accent-bg、快捷键徽章（+20°）、下划线、选中态全部由该色相派生；无值回退 140。

**11. 头部右侧皮肤元信息**
- 依据：preset-selector.js 第 246–261 行 + `.preset-selector__skin-meta` 系列 CSS：数据是工具自身的每皮肤元信息 customText1/customText2（经 skin-meta 对话框设置、存 config.osp、scan 时带出），**不是 skin.ini 的 Author/Version**（任务描述此处有误，按源码实现）；形态 = 两行右对齐小字（12px、600、text-secondary、行高 1.5）+ 右侧 3px 竖条（bg border、圆角 2px），max-width 40%。
- 新写法：load_skin 时从 scan 结果读 customText1/2，非空才渲染该块（竖条宽 3px、与文本 gap 8px；max-width 以 480px 近似原版 40%）。链接点击（skinLink）未做，列入待补。

**12. 层级标记类型（逐项核对 render 输出）**
- 普通分组标题（renderGroupTree）：展开符（caret-down chevron）/ 折叠符（caret-right 横条）+ 10px 标签 + `[n]` 计数（12px、text-muted、含方括号）；标签**不做大写变换**（原版无 text-transform，「Cursor」保持原样——第 1 轮的 to_uppercase 是错的，已去掉；侧栏头部的大写是 CSS text-transform，只作用于头部）。
- 表格组标题（renderTableGroup）：形态是 item 行（radio + `.preset-group__label` 标签 + `[n]`，计数 = 全部后代预设 + 1（组算自身一个），已同步修正 build_rows 的计数：第 1 轮少了表格组的 +1 与其对祖先计数的贡献）。
- 预设行（renderPresetRow）：radio + 12px 名字（+ 快捷键徽章）。
- 表格组展开后的「标签 + 选项片」内容仍未渲染：展开表格组时其子项暂按普通行显示（沿用第 1 轮近似），选项片形态待表格组里程碑（需先移植行激活）。表格组在原版的展开跟随激活状态，本轮一律以折叠为初始态。

### 无法等价 / 待确认（本轮新增与保留）

| 项 | 状态 |
|---|---|
| 窗口标题栏圆点 + 自定义标题栏 | 原版是 Tauri decorum 的 36px 自定义标题栏（bg-secondary、accent 圆点、13px 标题）；GPUI 本轮仍用系统标题栏（标题文案一致）。FlyingPan 有自绘标题栏的成熟模式，列为后续里程碑，本轮未动窗口装饰层 |
| 下划线渐变 | 仍以渐变中点实色近似（本轮已按真实色标修正，不再是起点亮色） |
| 分隔条拖拽 | 静态 4px 条，未实现拖拽改比例 |
| hover 预览图 | 提示面板已就位，预览图与 hover 切换留下里程碑 |
| 元信息卡链接点击、渐变文字 wipe 动效 | 未做（数据 skinLink 已在 scan 结果中，待补） |
| 字距 letter-spacing（0.5px） | GPUI 0.2.2 文本样式无对应项，标签字距未还原（影响极小） |
| 状态反馈 | 仍以工具栏状态文本代替 toast |
| 滚动条 | 仍常显（原版隐藏）；本轮列表右内边距恢复原版 12px，滚动条悬浮其上 |

### 验证

- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同第 1 轮）：**零错误、零警告**；另跑 `cargo fmt --all` 统一格式后复检通过。
- 功能行为未变：皮肤预选、重扫、三条应用路径与 i18n 反馈的调用代码未动；新增行为只有搜索过滤（原版同款）与主题色/元文本的读取显示。
- 链接与真机布局仍需用户跑 Run-GPUI.bat 验收；建议与原版截图同窗口尺寸并排对照。

## 修复（第 3 轮）：性能 + 按钮/快捷键失效

用户真机反馈（第 2 轮构建）：① 界面卡顿「性能很差」；② 按钮和快捷键都用不了。本轮只动事件、状态缓存与构建脚本，布局/样式零改动。

### 一、性能：根因按贡献排序

1. **【主因】Run-GPUI.bat 是 debug 构建。** 旧脚本第 8 行 `cargo build`（无 `--release`），启动的是 `target\debug\osc-gpui.exe`。GPUI 的 debug 构建在文本塑形（text shaping）与绘制上比 release 慢约一个数量级——这是 GPUI 应用的已知性质，第 2 轮用户实际一直在用 debug 版验收，卡顿主因在此，与布局代码无关。**修法**：脚本改走工作区 Cargo.toml 新增的 `release-fast` 配置（`cargo build --profile release-fast`，启动 `target\release-fast\osc-gpui.exe`）：继承 release 的 opt-level 3，但保留 debug-assertions 为开。为何不用 stock `--release`：gpui 0.2.2 在 debug-assertions 关闭时要在构建期用 fxc.exe 预编译 DirectX 着色器（build.rs 的 `compile_shaders` 与 directx_renderer.rs 的 `include!(shaders_bytes.rs)` 都以 `#[cfg(not(debug_assertions))]` 门控），找不到 fxc.exe（不在 PATH、且只探一个写死的 SDK 10.0.26100.0 路径）就直接 panic；断言开启时改走运行时编译着色器——正是第 1/2 轮 debug 版在用户机器上已跑通的路径。另：`RUSTFLAGS=-C debug-assertions=on` 方案实测失败（gpui_macros 的一个过程宏以宿主 debug_assertions 门控，RUSTFLAGS 对宿主/目标设置不一致，报 E0433），profile 则对宿主与目标一致生效。代价：断言开启使 `windows_subsystem` 属性不生效，启动时带控制台窗口（与此前 debug 版相同）。若用户机器装了 fxc.exe（或设 GPUI_FXC_PATH），可自行改回 stock `--release`。
2. **render() 每帧重算搜索过滤。** 旧 render() 侧栏循环里对全部皮肤逐个执行 `skin.name.to_lowercase().contains(&query)`，且 `query` 本身每帧 `trim().to_lowercase()` 一次；每次按键（InputEvent::Change → cx.notify()）都触发一次全量重渲染，过滤成本随之每帧重复。**修法**：新增 `filtered_skins: Vec<usize>` 状态缓存与 `refilter()`，只在皮肤列表变化（启动/重扫）或查询变化（Change 订阅）时重算；render() 只读缓存。行数据（`self.rows`/`build_rows`）第 1 轮起就已是缓存，本轮未动。
3. 其余逐行成本（`depth_shade` 的浮点幂乘、行元素构建）量级很小，release 下不可感知，未做微优化。

### 二、按钮用不了：逐项核对结果

| 控件 | 第 2 轮状态（代码证据） | 第 3 轮修法 |
|---|---|---|
| 工具栏·语言 | `toolbar_icon_btn` 只画图标，全工程无 on_click | 挂真实处理：zh-CN ↔ en 切换（osc-core i18n 状态）、持久化 cfg.locale、搜索框 placeholder 同步重设 |
| 工具栏·音量 / 快捷键 / 颜色变量 | 同上，死按钮 | 挂处理：点击在状态区显示「GPUI 版尚未实现此功能」（新 i18n 键 `toast.notImplemented`，中英双语） |
| 工具栏·刷新 | 已挂 `rescan`（唯一活按钮） | 未动 |
| 编辑模式按钮 | div 无任何 handler | 挂 not-implemented 反馈（编辑模式仍是后续里程碑） |
| 应用按钮 | 链路完整：预设行 on_click → `toggle_preset` → `selected_presets` 非空才启用 → on_click → `apply_selected` → core apply；**但禁用态时 handler 根本不存在**，点之毫无反应，与死按钮无异 | handler 改为无条件挂载：无选中时 `apply_selected` 本就会回「请先在左侧选择要应用的预设」状态文本；透明度 0.4 只保留视觉禁用感 |
| 预设行 / 分组行 / 表格组行点击 | on_click 均已挂（`toggle_preset` / `toggle_group`），代码核对无误 | 未动。第 2 轮「点了没反应」的主观感受主要来自 debug 卡顿下点击反馈延迟 + 应用按钮禁用态无反馈两点，已分别由主因 1 与上行修复覆盖 |

### 三、快捷键用不了：原版语义查实与实现范围

原版两类键盘行为（app.js + shortcuts.js 源码核对）：

- **应用内程序快捷键**（shortcuts.js DEFAULTS，绑定存 config 的 shortcut_bindings，可自定义）：use 模式只有三条——`refresh` = Ctrl+R、`toggle-mode` = Ctrl+E、`apply` = Space；外加 app.js 里 use 模式的分层 Escape（清快捷键录制选区 → 清预设选区 → 取消皮肤选择）。**本轮已实现**：根视图 `track_focus` + `on_key_down` 路由（焦点句柄在视图创建时 `window.focus`，对应原版的 document 级监听）；匹配逻辑复刻 keyToString/normalize（顺序/大小写不敏感），绑定优先读 cfg.shortcut_bindings、缺省用默认值；护栏复刻原版：未选皮肤时程序快捷键整体失效、搜索框聚焦时 Space/Ctrl+E 让行（isInput 守卫）、Ctrl+R 不受输入聚焦影响；Escape 在搜索框聚焦时不动（原版 focusable-target 守卫）。Ctrl+E 与工具栏按钮一致，给出未实现反馈（编辑模式未到）。
- **预设/分组徽章上的快捷键 = OS 级全局热键**，原版经 Tauri 插件注册（`api.bindGlobalShortcutBatch` / `reloadGlobalShortcuts`），在应用失焦时也生效。GPUI 版依赖 osc-platform 的 `global_shortcut` 引擎，该模块目前仍是接口草案——**本轮未实现，是已知缺口，不是故障**。徽章本身照常显示（数据来自 scan 结果）。

### 四、仍未实现清单（已知缺口）

- 全局热键（预设/分组徽章键的实际触发）——待 osc-platform global_shortcut 引擎落地。
- 编辑模式（含 Ctrl+E 的真实切换、全部 edit 模式快捷键 Ctrl+S/N/G 等）。
- 音量、快捷键设置页、颜色变量三个工具栏按钮背后的功能本体（本轮仅保证点击有明确反馈）。

### 五、验证

- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**（首轮有一处 `Entity::update` 闭包签名错误已按编译器提示修正）；改动前已跑 `cargo fmt --all`。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`（新 Run-GPUI.bat 的实际构建配置）：**零错误、零警告**。
- 附带记录：stock `--release` 在本 VM 上无法完成 check——gpui 的 build.rs 只在构建脚本运行于 Windows 宿主时才生成 `shaders_bytes.rs`，Linux 宿主交叉检查时该文件不存在（directx_renderer.rs 的 release 专属 include 报错）。这是交叉检查环境的限制、非代码问题；但也印证了 stock release 对 fxc.exe 的硬依赖，故最终选择 release-fast。
- 链接与真机流畅度仍需用户跑新版 Run-GPUI.bat 验收（首次 release-fast 构建耗时较长，属正常）。

## 修复（第 4 轮）：SVG 图标缺失 + 列表虚拟化

用户真机反馈（第 3 轮构建）：① 性能还是很差；② SVG 图标都没有。逐项查实结果如下。

### 一、图标：断点是两个 SVG 文件本身畸形，与管线无关

**先排除管线**：把 `apps/osc-gpui/src/assets.rs` 与 FlyingPan 的 `apps/flyingpan/src/ui/assets.rs` 逐段对照——`CompositeAssets` 结构、`#[folder = "assets"] #[include = "icons/*"]`、`Application::new().with_assets(assets::CompositeAssets)` 注册（main.rs `fn main`）、`svg().path("icons/{name}.svg")` 拼法，与 FlyingPan 的已验证实现完全同构。且用户截图里工具栏 5 个图标（lang/volume/keyboard/palette/refresh）与应用按钮的 play 图标实际都渲染出来了——管线是通的。缺失的只有 folder（皮肤行 + 侧栏头部）与 edit（编辑模式按钮）两个图标，且其布局位置留有正确的空白（图标盒在场、只是没画出像素）。

**实证定位**：GPUI 的 svg 元素在 `paint` 里调 `window.paint_svg(...).log_err()`——出错只记日志、静默不画（gpui-0.2.2 `src/elements/svg.rs`）。其 `SvgRenderer`（`src/svg_renderer.rs`）用 usvg 0.45 解析、resvg 光栅化后只取 alpha 通道作遮罩、再用元素文字色着色。用与 gpui 0.2.2 完全同版本的 usvg 0.45.1/resvg 0.45.1 写了独立复现程序，对 `assets/icons/` 全部 10 个文件逐个解析+光栅化统计 alpha 覆盖：

| 文件 | 结果 |
|---|---|
| folder.svg | **PARSE ERROR**: `expected 'path' tag, not 'svg' at 1:262` |
| edit.svg | **PARSE ERROR**: `expected 'path' tag, not 'svg' at 2:183` |
| 其余 8 个 | 正常，alpha>0 像素 96–480 / 1024 |

**根因**：folder.svg 与 edit.svg 的最后一个 `<path>` 标签没有闭合——文件尾是 `fill="currentColor"></svg>`，少了自闭合的 `/`（应为 `fill="currentColor"/></svg>`），XML 嵌套畸形，usvg 直接拒绝解析（十六进制转储已核对文件尾字节）。这两个文件是第 2 轮从原版 sprite 提取时手工落盘的产物，提取时丢了闭合斜杠；其余 8 个文件是合规的，所以只有这两个图标在真机上从来没显示过。路径数据本身无误。

**修法**：只补闭合斜杠，路径数据逐字不动。修复后同一复现程序重跑：10/10 全部解析成功（folder alpha 555/1024、edit 333/1024，其余不变）。

### 二、性能：两个列表全量渲染 → 虚拟化

第 3 轮已排除 debug 构建（主因）与搜索过滤（次因，已缓存）。本轮攻渲染量本身：

**改动前**：皮肤列表把 `filtered_skins` 全部行（101+）构建成 flex 子元素挂在滚动容器里；预设列表把 `build_rows` 的全部行同样全量构建。GPUI 对滚动容器内的全部子元素逐个塑形/布局/绘制，皮肤名含大量生僻 Unicode（上标数字、CJK、装饰符号），Windows 字体回退塑形昂贵——每帧对上百行重复全量塑形是最可能的剩余卡顿源。

**改动后**：

| 列表 | 虚拟化手段 | 每帧构建行数 |
|---|---|---|
| 皮肤列表 | gpui `uniform_list`（行高统一 36px，沿用第 2 轮规格；用法照 FlyingPan `pages/conflicts.rs` 的 `cx.processor` + `.track_scroll(handle.clone())` + `.size_full()` 先例） | 仅可见行（800px 窗口约 20 行）+ 测量行 |
| 预设列表 | gpui-component `v_virtual_list`（逐项可变高） | 仅可见行（约 25 行） |

- 预设行有四种高度（间隔带 4px、折叠分组 29px、展开分组 29+2px 下划线、预设/表格行 32px），不满足 uniform 前提，故用可变高的 `v_virtual_list`：新增 `row_height()` 给出每行精确槽高，`rebuild_rows()`（由原 `build_rows` 调用点收敛而来：load_skin / toggle_group / deselect_skin 三处统一走它）同时产出 `row_sizes: Rc<Vec<Size<Pixels>>>`。行渲染本体抽成 `render_skin_row()` / `render_preset_row()` 两个方法，内部写法与虚拟化前逐字一致（仅入口形式不同），功能与事件行为未变。
- 滚动条：虚拟列表不能再用 Div 的 `.overflow_y_scrollbar()`（`ScrollableElement` 只实现于 Div），改用 FlyingPan 同款做法——把 handle 存进视图字段（`skin_scroll: UniformListScrollHandle` / `preset_scroll: VirtualListScrollHandle`），在相对定位的包装层右缘叠加 `gpui_component::scroll::Scrollbar::vertical(&handle)`（16px 条带，与 FlyingPan 诊断列表的已验证写法一致）。

**虚拟化导致的等价调整（如实记录，布局规格其余部分未动）**：

1. 皮肤列表旧容器上下各 4px padding：上 4px 保留在包装层；`uniform_list` 没有滚动末尾 padding，底部 4px 去掉（列表滚到底时最后一行贴边，相差 4px）。
2. 预设列表旧容器 padding（上下 8px、右 12px）原在被滚动的内容上，现移到不滚动的包装层：静止时几何一致；滚动时 padding 固定不动、行从其下方穿过（旧行为是 padding 随内容滚走、行可顶到容器上缘）。视觉上更接近固定内边距，分隔效果无实质差异。

**持续重绘源排查（阴性）**：全量搜 `apps/osc-gpui/src` 的 `cx.notify` / `cx.spawn` / 定时器——notify 全部由点击、按键、搜索输入 Change 事件触发，无一无条件或循环调用；唯一的 spawn 是启动时开窗。搜索框光标闪烁由 gpui-component 的 InputState 实体自理，不触发本视图重渲染。本轮未发现需要改的条件触发。

**无法在 VM 证实的嫌疑**：字体回退塑形的绝对成本只能真机验证——虚拟化把每帧塑形量从「全部行」压到「可见行」后，若真机仍卡，下一步嫌疑是可见行内的生僻字形塑形与纹理上传，需要真机数据再定位。

**用户真机复测口径**（跑新版 Run-GPUI.bat，release-fast）：分别感受三个场景——① 滚动皮肤列表（长列表快速拖动滚动条到底）；② 滚动预设列表（选一个预设多的皮肤，展开多个分组后滚动）；③ 在搜索框连续打字（观察输入跟手程度）。并确认皮肤行文件夹图标、侧栏头部文件夹图标、编辑模式按钮的铅笔图标已出现。

### 三、验证

- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`（Run-GPUI.bat 的实际构建配置）：**零错误、零警告**。
- 改动前已跑 `cargo fmt -p osc-gpui` 并在修复过程中复跑。
- 图标解析的 usvg/resvg 同版本复现程序结果见上表（修复前后各跑一次）。
- 链接与真机流畅度、图标真机显示仍需用户跑 Run-GPUI.bat 验收。

## 对照修复（第 5 轮）：整行绘制 + 系统性并排对照

用户真机反馈（第 4 轮构建，截图 `image-367612d4.png`）：「为什么行只画到内容结束而不是整行，其他继续对照吧」。本轮先修整行绘制，再按清单把当前实现与原版（原版截图 `image-39c4ff11.png` + CSS 三件套 + preset-selector.js / skin-list.js / index.html）做了一遍系统性并排对照。两张截图同为 1924×1247（1280×800 逻辑 @150%），量测可直接互比。

### 一、整行绘制：根因在 uniform_list 的条目尺寸

**像素实证**：选中皮肤行底色（accent-bg，两图同为 RGB(54,54,47)）的横向范围——原版 x=2→420（贯通 280px 侧栏全宽）；GPUI 版只到 x=331（逻辑 ≈220px，即「内容宽 + 行 padding」）。根因：`uniform_list` 按条目自身尺寸排版，行根 `div` 没有声明宽度时按内容收缩（shrink-wrap），hover/选中底色便只覆盖内容。预设列表的 `v_virtual_list` 会把条目拉伸至列表宽（截图中下划线与 veil 实际已全宽，量测 x=445→1290 与原版一致），未受影响，但其内层交互行（预设行/表格行/分组标题行）同样补上 `w_full` 作保证——GPUI 块级子元素默认拉伸虽已成立，不依赖该默认行为更稳妥。

**修法**：`render_skin_row` 行根、预设行/表格行/分组标题行的内层行根，全部加 `.w_full()`。其余几何未动。

### 二、对照表（原版依据 / 旧值 / 修后值 / 状态）

| # | 项目 | 原版依据 | 旧值 | 修后值 | 状态 |
|---|---|---|---|---|---|
| 1.1 | 标题栏形态 | layout.css `.titlebar`：36px、bg-secondary、下边框；自绘（decorum 注入窗口按钮） | GPUI 原生标题栏（系统图标+标题+系统按钮，另占一行） | 自绘标题栏：窗口改 `appears_transparent: true`，render 首行复刻 .titlebar | 已修 |
| 1.2 | 标题黄点 | `.titlebar__dot-core`：8px 圆、background: var(--accent)（随皮肤色相） | 无 | 8px 圆、`accent(accent_hue)`，随选中皮肤变色 | 已修 |
| 1.3 | 标题文字 | `.titlebar__title`：13px、600、text-secondary、gap 8px、左 padding 12px | 原生标题（系统字体） | 13px/SEMIBOLD/text-secondary、gap 8、pl 12 | 已修 |
| 1.4 | 窗口按钮 | decorum：46×36px 热区；hover 底色 overlay-hover、关闭 hover 红底 | 系统按钮 | 46×36 区域 + 自绘字形（14px），命中走 GPUI `WindowControlArea::{Min,Max,Close}` → OS 的 HTMINBUTTON/HTMAXBUTTON/HTCLOSE，拖拽/贴靠/双击最大化由系统非客户区机制完成（Drag 区同理）；最大化时 Max 区字形自动换 restore | 已修（附带差异见下） |
| 1.5 | 窗口按钮 hover 高亮 | decorum CSS hover（关闭=红底） | — | 非客户区命中不经 GPUI，hover 样式不触发，无法复刻 | 已知差异（后续若必须复刻，需改走 FlyingPan 的全手动 Win32 消息方案） |
| 1.6 | 更新提示白点脉冲 | `.titlebar__dot--update` 状态 | — | 属更新检查功能，本期无此功能 | 已知差异（功能缺失，非样式差异） |
| 2.1 | 工具栏结构/高度 | `.toolbar` 48px、bg-secondary、padding 0 16px、左右组 gap 4px | 同 | 同 | 已对齐（前轮） |
| 2.2 | 图标按钮 | `.toolbar__icon-btn` padding 5px、图标 16px；`.btn--ghost:hover` 底 bg-hover 且 color → text-primary | hover 只有底色，图标恒 text-secondary | 按钮加 group，图标 `group_hover` → text-primary | 已修 |
| 2.3 | 路径文字 | `.toolbar__path`：12px、text-muted、max 400px、ml 8/pl 10/左分隔线 | 同 | 同 | 已对齐（前轮） |
| 2.4 | 应用/模式按钮 | `.btn--secondary.btn--sm`：padding 4px 10px、12px/500、gap 6px、bg-tertiary、border、hover bg-hover+border-light；图标 1.15em≈14px | padding/字号/间隙/底色/边框同；hover 边框不变 | 同左（hover 边框 border-light 未复刻，1px 边框色微差） | 已对齐（hover 边框色为已知微差） |
| 2.5 | 禁用态 | `.btn:disabled` opacity 0.4 | opacity 0.4 | 同 | 已对齐（前轮） |
| 3.1 | 侧栏头 | `.sidebar__header`：padding 10px 14px、11px/600/uppercase、letter-spacing 0.5px、text-muted；左图标+标签、右 (n) | 同（字距除外） | 同 | 已对齐（letter-spacing GPUI 无对应项，已知差异，前轮已记） |
| 3.2 | 搜索框 | `.search-input` margin 8px；input padding 6px 10px、bg-primary、border、radius 4、12px、placeholder text-muted；focus 时边框变 accent | 几何/颜色同；focus 边框不变色 | 同左 | 已对齐（focus 边框色为已知微差：gpui-component Input 关闭外观后无焦点边框钩子） |
| 3.3 | 皮肤行 | `.skin-item`：padding 8px 10px、gap 10px、13px、text-secondary、名 600、行块全宽；图标 1.15em≈15px | 行高 36（8+8+名行高≈20 等效）、gap 10、px 10、名 600；图标 16px；**行宽收缩** | 行根加 w_full 整行绘制；图标改 15px | 已修 |
| 3.4 | 选中行底色 | `.skin-item--active`：accent-bg（hsla(H,60%,65%,0.10)）叠 bg-secondary | 同公式 | 截图量测两图同为 RGB(54,54,47) | 已对齐（像素验证） |
| 3.5 | pill 徽章 | `.skin-item__badge`：11px、bg-tertiary、text-muted、padding 1px 7px、radius 10px | 11px、bg-tertiary、text-muted、px 7/py 1、rounded_full | 同（radius 10 与全圆在 ~15px 高徽章上视觉等价） | 已对齐 |
| 4.1 | 预设区头部 | `.preset-selector` padding 24px 16px；`__header` items-end、gap 16、mb 16；h3 16px/600（base h3 600 + 覆盖 16px） | 同 | 同 | 已对齐（前轮） |
| 4.2 | 副标题 | JS 内联样式 12px、text-muted，与 h3 同列、h3 margin-bottom 4px | 12px、text-muted、列 gap 4 | 同 | 已对齐（前轮） |
| 4.3 | 元信息 | `.preset-selector__skin-meta`：max-width 40%、gap 8；文字 12px/600/text-secondary、line-height 1.5（=18px）；右竖条 3px、radius 2、bg border | max-width 固定 480px；余同 | max-width 改 relative(0.40)；余同 | 已修 |
| 4.4 | 元信息链接 hover | is-link 时文字 accent 渐变扫入、竖条变 accent | 无（链接点击本身未实现） | 无 | 已知差异（皮肤链接功能未实现，前轮已记） |
| 5.1 | 分组标题行 | `.preset-group__header`：padding 8px 8px 6px（槽高 29 = 8+6+标签行高 15）；标签 10px/500/text-muted、letter-spacing 0.5px；hover 标签 → text-primary | 槽高 29、10px/MEDIUM、group_hover 变亮 | 同（字距除外，已知差异） | 已对齐 |
| 5.2 | 展开下划线 | `__header-underline`：left 0/right 0（贯通全宽）、height 2px；渐变 hsl(H+d·25,60%,65%)→hsl(H+20+d·25,60%,45%) | 全宽 2px、渐变中点实色 hsl(H+d·25+10,60%,55%) | 同；截图量测：原版在 x=700 处 RGB(194,208,92)、GPUI (186,209,71)，为渐变沿程色差 | 已对齐（渐变以中点实色近似，已知差异） |
| 5.3 | 预设行 | `.preset-group__item`：padding 6px 8px、margin 1px 0、gap 8px、radius 4（槽高 32 = 1+6+内容 18+6+1）；名 12px；选中（JS 加 `--editing` 类）底 accent-bg；hover bg-hover | 槽 32（py 1 + 行 30）、名 12px、选中 accent-bg、hover bg-hover、radius 4 | 同；本轮内层行补 w_full 保证底色整行 | 已对齐 |
| 5.4 | radio | `.preset-radio`：16px、2px border；选中 border+bg accent 并带 6px 光晕；hover border accent-dim | 16px、2px border、选中同（无光晕） | 同 | 已对齐（光晕阴影未复刻，已知差异，前轮已记） |
| 5.5 | 计数 [n] | `.preset-group__count`：12px、text-muted | 同 | 同 | 已对齐 |
| 5.6 | 快捷键徽章 | `.preset-group__shortcut`：10px、色 hsl(H+20,60%,75%)、bg hsla(H+20,60%,65%,0.15)、border 同色 0.45、padding 1px 6px、radius 4 | 同 | 同 | 已对齐（前轮） |
| 5.7 | veil 压暗 | `.preset-group__children`：黑 veil (depth+1)·17% 逐层叠加于 bg-primary(10%) | depth_shade 同公式 | 截图量测 depth1 处两图同为 RGB(21,21,21)（=25×0.83） | 已对齐（像素验证） |
| 5.8 | 层级缩进 | 原版普通分组树无横向缩进（第 2 轮量测证伪后已删） | 无缩进 | 无 | 已对齐（前轮） |
| 5.9 | 分组间距 | `.preset-group` margin-bottom 4px + `__children` padding-top 4px → 4px 间隔带（带所属层 veil 色） | Spacer 行 4px 同处理 | 同 | 已对齐（前轮） |
| 5.10 | 表格组行 | 原版为 header + 标签/选项片（行激活里程碑内容） | radio 行近似（槽高 32，原版 header 槽 29） | 同左 | 已知差异（待行激活里程碑，前轮已记） |
| 6.1 | 分栏比例 | `.preset-selector__body`：list flex 1 + divider 4px + panel flex 0 0 40% | list flex_1 + 4px + w 40% | 截图量测分隔位置两图同为 x=1311–1316 | 已对齐（像素验证） |
| 6.2 | 分隔线 | `__divider`：宽 4、bg border、radius 2、上下 margin 8；hover/active → accent | 4px、border 色、radius 2、py 8；无 hover | 加 hover → accent(hue)；拖拽改宽未实现 | 已修（hover）；拖拽为已知差异 |
| 6.3 | 提示文字 | `__empty`：13px、text-muted、居中、margin auto 0（垂直居中）；行序 hint/hint2/空行/三行操作说明；行高 = body 1.5 → 19.5px | 13px、muted、居中、空行 20px；行高为 GPUI 默认（≈1.3） | 每行加 line-height 1.5（19.5px） | 已修 |
| 7.1 | 列表滚动条 | 两处列表均隐藏（`.sidebar__list` 与 `.preset-selector__list`：scrollbar-width none + ::-webkit-scrollbar display none） | 第 4 轮加了 16px gpui-component Scrollbar 浮层（截图右缘可见滑块） | **移除两处浮层**，与原版一致隐藏；列表内部滚动不受影响 | 已修 |
| 7.2 | 全局滚动条样式 | base.css `::-webkit-scrollbar` 6px、thumb border-light/radius 3（作用于其他可滚区域，如编辑模式） | 本期无对应区域 | — | 已知差异（本期无其他滚动区，出现时再对照） |
| 8.1 | 窗口底色 | --bg-primary hsl(0,0%,10%) | hsl(0,0%,10%) | 截图量测两图同为 RGB(25,25,25) | 已对齐（像素验证） |
| 8.2 | 侧栏/工具栏底色 | --bg-secondary hsl(240,5%,15%) | 同 | 两图同为 RGB(36,36,40) | 已对齐（像素验证） |
| 8.3 | 内容区底色 | .main-content = bg-primary | bg-primary | 同 8.1 | 已对齐（像素验证） |
| 8.4 | 边框色 | --border hsl(240,4%,24%) | 同 | GPUI 分隔条量测 RGB(59,59,64) 与公式一致 | 已对齐（像素验证） |

### 三、本轮新图标的解析验证

自绘标题栏新增 4 个字形图标（win-min / win-max / win-restore / win-close，简单几何线条、自绘非提取）。用第 4 轮同法（usvg 0.45.1 + resvg 0.45.1 独立复现程序）对 `assets/icons/` 全部 14 个文件重跑解析+光栅化：**14/14 全部成功且 alpha 像素 > 0**（win-min 32、win-max 112、win-restore 144、win-close 132，其余 10 个与第 4 轮一致）。

### 四、验证

- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 改动前已跑 `cargo fmt -p osc-gpui`。
- 功能与事件行为未变：仅动行宽、滚动条浮层、标题栏、hover 样式、元信息宽度与提示行高。
- **真机注意**：本轮窗口改走透明标题栏 + 自绘标题栏，链接与运行时（拖拽、贴靠、双击最大化、三键功能、窗口缩放边框）必须由用户跑 Run-GPUI.bat 验收；若该路径在真机出现异常，回退方案为把 `appears_transparent` 改回 `false` 并删除 render 中的 titlebar 元素（一处开关 + 一行）。

## 修复（第 6 轮）：标题栏三键/拖拽失效——改走 FlyingPan 普通回调方案

**起因（用户真机反馈）**：第 5 轮的透明标题栏方案在真机上全灭——最小化/最大化/关闭三键点不动、标题栏拖拽移动无效。用户随后补充了关键诊断信息：**窗口左/下/右边缘的拖拽缩放全部正常，只有标题栏区域全灭**。即平台的边缘命中是通的、单独标题栏这条路断了。本轮按「功能优先于外观」处理，且第 5 轮的其他成果（整行 w_full、滚动条移除、工具栏 hover 变亮、元信息 40%、分隔条 hover、提示行高 1.5、文件夹图标 15px）全部保留，未回退任何一项。

### 一、对照 FlyingPan 的定位结论

FlyingPan（`apps/flyingpan`）在用户同一台机器上标题栏工作正常，其实现与我们第 5 轮写法的差异如下（逐项核对源码）：

| 维度 | FlyingPan（真机可用） | 我们第 5 轮（真机全灭） |
|---|---|---|
| 窗口选项 | `appears_transparent: true` + 真实 title（`main.rs` open_window） | 同左（此项无差异，不是病因） |
| 三键命中机制 | **不用 `WindowControlArea`**。三键是普通 `div`（46×36）+ `.on_click(...)` 元素回调（`ui/titlebar.rs`） | 三键与拖拽区全部用声明式 `.window_control_area(...)` 命中盒，元素本身无任何 GPUI 鼠标处理器 |
| 窗口动作实现 | 回调里调 Win32 **异步**消息：最小化 `ShowWindowAsync(SW_MINIMIZE)`、最大化切换直读 `IsZoomed` 后 `ShowWindowAsync(SW_MAXIMIZE/SW_RESTORE)`、关闭 `PostMessageW(WM_CLOSE)`（`ui/backdrop.rs` 的 `native_minimize`/`toggle_native_maximize`/`native_close`）；HWND 经 `raw-window-handle` 的 `HasWindowHandle` 取得 | 无动作实现，依赖 OS 把命中盒当非客户区按钮（HTMINBUTTON 等）自行处理 |
| 拖拽触发 | 拖拽区 `on_mouse_down(Left)` → `handle_titlebar_mouse_down`：自维护双击判定（平台 `click_count == 2` 或 450ms/8px 内连点）→ 双击切换最大化；单击 → `start_native_drag`：`ReleaseCapture` + `PostMessageW(WM_NCLBUTTONDOWN, HTCAPTION)` 发起原生标题栏拖拽（Aero Snap、最大化下拉还原均为系统行为）；右键另挂 `WM_POPUPSYSTEMMENU` 弹原生系统菜单 | 拖拽区只有 `.window_control_area(Drag)`，同样依赖平台回调把命中转成 HTCAPTION |
| 边缘缩放 | 另装窗口子类（`WM_NCHITTEST` 补顶部缩放区、`WM_NCCALCSIZE` 等）增强无边框窗口 | 依赖 GPUI 平台自身的 `DefWindowProcW` 边缘路径——用户实测左/下/右缩放正常，证明这条路在本机是通的 |

**对 gpui 0.2.2 源码的复核**（registry 内的 gpui-0.2.2）：平台 `WM_NCHITTEST` 处理（`platform/windows/events.rs::handle_hit_test_msg`）先取走注册的 `hit_test_window_control` 回调，回调（`src/window.rs`）遍历 `rendered_frame.window_control_hitboxes` 并要求当前 `mouse_hit_test.ids` 含该命中盒 id，命中才返回 HTCAPTION/HTMINBUTTON 等；未命中才落到后面的 `DefWindowProcW` 边缘缩放路径。这一结构与用户现象完全吻合：边缘缩放走后一条路所以正常；标题栏走前一条回调路，在本机/本应用组合下始终未返回任何区域，于是标题栏整片落回 HTCLIENT，而我们的元素又没有任何鼠标处理器——表现为全灭。回调为何始终不命中（`mouse_hit_test` 的时序/命中盒 id 对应关系）未能从源码静态定位到确凿的一行，**如实记录为未定位**；疑似 gpui 0.2.2 Windows 透明窗口下该回调路径未生效。鉴于 FlyingPan 的普通回调方案同机已验证，本轮不继续赌声明式路径。

**遮挡排查（阴性）**：我们的标题栏是根 `v_flex` 的第一个子元素，其后没有任何同级元素与之重叠；`gpui_component::Root` 的浮层（对话框/通知）在空闲时不绘制全窗拦截层；根视图的 `track_focus`/`on_key_down` 只处理键盘。故不存在上层元素遮挡或拦截标题栏鼠标事件的路径，普通元素处理器在本应用内已被工具栏按钮等反复验证可用。

### 二、最终方案（方案 A：普通回调，保留自绘外观）

未回退系统标题栏。`appears_transparent: true` 保持不变（与 FlyingPan 相同），自绘标题栏的视觉（36px 高、bg-secondary、主题色 8px 圆点随皮肤色相、13px/600 标题、46×36 三键与 14px 字形）全部保留，机制整体换成 FlyingPan 同款：

- **新增 `apps/osc-gpui/src/window_native.rs`**：FlyingPan `ui/backdrop.rs` 的对应子集，逐函数同构——`get_hwnd`（raw-window-handle）、`start_native_drag`（ReleaseCapture + PostMessageW WM_NCLBUTTONDOWN/HTCAPTION）、`is_native_maximized`（IsZoomed 直读）、`toggle_native_maximize` / `native_minimize`（ShowWindowAsync）、`native_close`（PostMessageW WM_CLOSE）、`show_native_system_menu`（PostMessageW WM_POPUPSYSTEMMENU）；非 Windows 构建回退到 GPUI 自带 `start_window_move`/`zoom_window`/`minimize_window`/`remove_window`。所有动作均为异步投递，不在鼠标处理器借用期内进入同步模态循环。`Cargo.toml` 新增 `[target.'cfg(windows)'.dependencies] raw-window-handle = "0.6"`（解析为 0.6.2，与 FlyingPan 工作区同一版本线）。
- **三键改普通元素**：`win_caption_btn(id, icon, close, action: fn(&Window))`——带 id/group 的 `Stateful<Div>`，`.on_click(...)` 直接调 `window_native::{native_minimize, toggle_native_maximize, native_close}`；最大化键字形按 `is_native_maximized(window)` 在 win-max/win-restore 间切换（原用 GPUI 的 `window.is_maximized()`，改直读 Win32 与 FlyingPan 一致）。
- **附带修复第 5 轮已知差异 1.5**：按钮回到客户区后 hover 样式生效——普通键 hover 底色 `--overlay-hover`（hsla(0,0%,100%,0.08)）、关闭键 hover 底色 `--danger-important`（hsl(0,90%,55%)），图标均经 `group_hover` 亮至 text-primary（原版 `button.decorum-tb-btn:hover` / `button#decorum-tb-close:hover`）。新增调色板助手 `overlay_hover()` / `danger_important()`。
- **拖拽区改普通元素**：品牌区（圆点+标题）与中间弹性区都加 id 并挂 `on_mouse_down`：左键 → `UseModeView::handle_titlebar_mouse_down`（与 FlyingPan 同算法：未最大化时顶部 7px 放行给平台边缘缩放；`click_count == 2` 或自维护 450ms/8px 连点判双击 → 切换最大化；否则记录时刻并 `start_native_drag`）；右键 → 原生系统菜单。新增视图字段 `last_titlebar_click: Option<(Instant, Point<Pixels>)>`。

### 三、第 5 轮方案为什么失败（结论）

第 5 轮把三键与拖拽完全押在 gpui 0.2.2 的 `WindowControlArea` 声明式命中上：该路径要求平台在 `WM_NCHITTEST` 时调用 GPUI 注册的回调、且回调内 `rendered_frame.window_control_hitboxes` 与 `mouse_hit_test` 的 id 集合恰好对应。在用户机器上该回调始终未给出区域（标题栏全灭、而与之独立的 `DefWindowProcW` 边缘路径正常，即左/下/右缩放可用，两路分离与源码结构互证）。具体断点未能静态定位到确凿代码行，如实记为：**未能定位，疑似 gpui 0.2.2 Windows 透明窗口的命中测试回调未生效**。新方案不依赖该路径：按钮与拖拽都是普通客户区元素事件（本应用工具栏已反复验证可用）+ 异步 Win32 窗口消息（FlyingPan 同机已验证），两条腿均为已证实可用的机制。

### 四、验证

- `cargo fmt --all` 已跑。
- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 链接与真机行为仍需用户跑 Run-GPUI.bat 验收：重点确认三键可点、标题栏可拖（含贴靠与双击最大化）、右键系统菜单、且边缘缩放不回归。

## 修复（第 7 轮）：标题栏单击即最大化——补上 FlyingPan 子类的 WM_NCLBUTTONDOWN 拦截

### 一、根因（证实，非推测）

用户真机现象：第 6 轮新标题栏上**单击一下就直接切换最大化**，100% 复现。根因在 gpui 0.2.2 平台源码里有实证（`gpui-0.2.2/src/platform/windows/events.rs`）：

- 第 63 行：`WM_NCLBUTTONDBLCLK | WM_NCLBUTTONDOWN => self.handle_nc_mouse_down_msg(...)`——GPUI 的窗口过程把非客户区左键按下当作一条应用级鼠标按下处理；
- `handle_nc_mouse_down_msg` 内先 `click_state.update(button, physical_point)`（共享点击计数自增），再把一条完整的 `MouseDownEvent` 派发进应用。

于是每次物理单击的时序是：

1. 物理按下（客户区 `WM_LBUTTONDOWN`）→ 派发 `MouseDownEvent(click_count=1)` → 本应用 handler 判非双击 → 记录 `last_titlebar_click` → `start_native_drag` 投递 `WM_NCLBUTTONDOWN/HTCAPTION`；
2. 投递的消息到达 GPUI 窗口过程 → 被再次派发为第二条 `MouseDownEvent`，且位置相同、计数已自增为 **2**；
3. handler 二次进入：`ev.click_count == 2` 与自维护判定（间隔≈0ms、位移≈0px）**同时**满足双击 → 清状态并 `toggle_native_maximize`。

单击变最大化是这条链的必然结果，与点击速度、位置无关。

### 二、任务给的嫌疑逐条核对

- **嫌疑 1（嵌套冒泡重复调用）：证伪。** 第 6 轮的 `tb-brand` 与 `tb-drag` 是 flex 行内的**同级不重叠**元素，GPUI 按命中路径派发，任一物理按下至多命中其中一个的 handler，不存在一次点击两次调用。真正的二次调用来自平台对投递消息的再派发（见上）。
- **嫌疑 2（状态初值）：证伪。** `last_titlebar_click` 初始化为 `None`（视图构造处），不存在「启动后第一击落入 450ms 窗口」。
- **与 FlyingPan 的真实差异：** 其 `handle_titlebar_mouse_down` 与本应用**逐行相同**（含 450ms/8px 自维护判定、`platform_click_is_double` 本身就是 `click_count == 2`、初值同为 `None`、触发后清状态）。它不出问题的原因不在算法，而在它多装了一层：第 6 轮只搬了它的「普通回调 + 异步消息」一半，漏了 `ui/backdrop.rs` 的窗口子类 `resize_subclass_proc`——其中 `WM_NCLBUTTONDOWN if wparam == HTCAPTION || (HTLEFT..=HTBOTTOMRIGHT).contains(&wparam) => DefWindowProcW(...)` 一臂在 GPUI 窗口过程**之前**截走该消息（子类过程先于原窗口过程执行），GPUI 永远看不到这条投递消息，其注释原文即「直通 DefWindowProcW，跳过 GPUI 无效命中」。本应用第 6 轮的 `window_native.rs` 是「同构子集」，恰好把这一臂排除在外。

### 三、修法

- **window_native.rs**：新增 `ensure_titlebar_subclass(window)`（对应 FlyingPan 的 `ensure_window_subclass` 入口，静态 `AtomicIsize` 保证每 HWND 只装一次），子类过程 `nc_down_subclass_proc` 只移植上述一臂：`WM_NCLBUTTONDOWN` 的 HTCAPTION/缩放热区直通 `DefWindowProcW`，其余消息原样走 `DefSubclassProc`；`WM_NCDESTROY` 时自卸子类（与 FlyingPan 同臂处理一致）。子类 ID 取本应用独立值 `0x4F53_4307`。FlyingPan 子类的其余臂（`WM_NCCALCSIZE` 顶线修复、`WM_NCHITTEST` 顶部/角热区、`WM_MOVE` 拖拽期合并）与本问题无关，未搬，避免引入未验证行为。
- **main.rs**：`UseModeView::new` 里在窗口聚焦后调用一次 `ensure_titlebar_subclass`；顺带按 FlyingPan 的挂载结构收敛——品牌区与拖拽区合并为**单一元素**（`tb-drag`，含圆点+标题视觉子元素）承载唯一的 Left/Right `on_mouse_down`，三键仍是其同级元素、在拖拽面之外，按钮按下不可能进入拖拽 handler。
- **双击状态机未动一字**（本就是 FlyingPan 算法）：单击→记录+原生拖拽；真双击（平台第 2 击或自维护判定）→切换最大化并立即清状态，第三击是新一轮单击序列，不连环触发。右键系统菜单、未最大化时顶部 7px 放行边缘缩放均不受影响。

### 四、与 FlyingPan 的一致性

判定算法、状态字段、初值、清状态时机：与 FlyingPan 逐行一致（第 6 轮已如此，本轮未改）；消息截获：本轮补齐后与 FlyingPan 同机制、同消息、同去向（`DefWindowProcW`）；挂载结构：单一拖拽元素 + 按钮在外，与 FlyingPan 同构。两条腿（客户区普通事件、子类截获后的平台默认处理）均为已在该用户机器上证实可用的机制。

### 五、验证

- `cargo fmt --all` 已跑。
- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 真机验收口径（跑新 Run-GPUI.bat）：标题栏单击只拖动不最大化；双击切换一次最大化/还原；连点第三下不连环切换；右键仍弹系统菜单；顶部 7px 与左/下/右边缘缩放不回归。

---

## 量测（第 8 轮）：字号是不是不一样——像素量测审计

用户看着第 7 轮后的真机截图问「字号是不是不一样」。本轮不凭观感：拿原版截图（`image-39c4ff11.png`）与 GPUI 版截图（`image-18c45eaf.png`）做像素量测，逐项对 CSS 应有值与代码设定值。

### 一、定标（两图缩放系数）

| 锚点 | CSS 逻辑值 | 原版量测（设备 px） | GPUI 量测（设备 px） | 结论 |
|---|---|---|---|---|
| 侧栏宽（含 1px 边框） | 280 | 421 | 420 | 两图缩放系数均为 **1.5**（280×1.5=420） |
| 标题栏+工具栏高 | 36+48=84 | 带底边 y=127 | y=126 | 84×1.5=126 ✓ 两图一致 |

两图可直接比设备像素字形墨迹高（ink height：给定阈值下墨迹的纵向范围），再 ÷1.5 归一。同一元素在两图用同一阈值量测，阈值带来的 ±1px 晕染误差对两边同等作用，不影响比值结论。

### 二、量测表（设备 px 墨迹高/宽；字号为逻辑 px）

| 项目 | CSS 应有 | main.rs 设定 | 原版量测 | GPUI 量测 | 判定 |
|---|---|---|---|---|---|
| 标题栏标题 | 13 / 600 | 13 SEMIBOLD | 「Configurator」113×20 | 126×22 | 名义一致；拉丁墨迹 +2（见根因二） |
| 工具栏路径 | 12 / 400 | 12 | 主簇 287×18 | 318×18 | 高一致；宽 +11%（根因二） |
| 工具栏按钮（应用/编辑模式） | 12 / 500（`.btn--sm`） | 12 MEDIUM | 应用 35×18、编辑 72×18 | 35×18、72×18 | **完全一致** |
| 侧栏头部「皮肤列表」 | 11 / 600 | 11 SEMIBOLD | h16 | h17 | 一致（±1 为阈值噪声） |
| 侧栏计数 (101) | 11 / 600（继承头部） | 11 SEMIBOLD | 括号簇 h15 | h15–17 | 一致（括号字形度量微差） |
| **搜索框文字** | **12 / 400** | 包装 div 12，**Input 内部默认 14** | 占位符 h18 | 占位符 h21 | **GPUI 偏大 +16.7%，真错误（见根因一）** |
| 皮肤名 | 13 / 600 | 13 SEMIBOLD | 字簇 h15（上伸高） | 字簇 h16–17 | 名义一致；拉丁墨迹 +1~2（根因二） |
| 皮肤徽章「183 预设」 | 11 / 400 | 11 | 数字 h12、汉字 h15 | 同代码路径（汉字已证一致） | 一致 |
| 预设标题「预设选择」 | 16 / 600 | 16 SEMIBOLD | h24 | h24 | **完全一致** |
| 副标题 | 12 / 400 | 12 | h18 | h18 | **完全一致** |
| 元信息（@Citrusis / Thanks…） | 12 / 600 | 12 SEMIBOLD | 「Thanks」簇 57×14 | 64×16 | 名义一致；拉丁墨迹 +2、宽 +12%（根因二） |
| 分组名（STD） | 10 / 500 | 10 MEDIUM | 27×11 | 27×11 | **完全一致** |
| 分组计数 [n] | 12 / 400 | 12 | h16 | h17 | 一致（方括号字形度量微差） |
| 预设名 | 12 / 400 | 12 | 字簇 h11、小写 x 高 h8 | h11–12、h8 | 一致 |
| 提示文字（右栏五行） | 13 / 400 | 13 | h19–20；宽 175/155/156/214/124 | h19–20；宽 176/155/156/214/126 | **像素级一致** |

### 三、根因

**根因一（唯一的真字号错误）：搜索框被组件默认字号顶掉。** 原版 `.search-input input` 是 12px；本应用在搜索框包装 div 上写了 12px，但 gpui-component 的 `Input` 在自己的根元素上又施加了 `input_text_size(Size::Medium)` = `text_sm` = 0.875rem = **14px**，离文字更近，包装层的 12px 落空。量测：占位符墨迹高 21 vs 原版 18，比值 1.167 = 14/12，严丝合缝。

**根因二（用户观感的主来源）：拉丁字形度量差，不是字号差。** 除搜索框外，所有元素的设定值与 CSS 逐项相等（上表），字重也逐项对应（600→SEMIBOLD、500→MEDIUM，无错位）。但 GPUI 版拉丁字母/数字的墨迹系统性比原版高 1–2 设备 px、宽约 +8–12%：原版字体栈（base.css）是 `"Segoe UI", "Microsoft YaHei", …`，拉丁字形由 Segoe UI 渲染；GPUI 侧全局只设了单一字体 `Microsoft YaHei UI`，其拉丁字形按设计就比 Segoe UI 帽高更高、字进更宽、观感更厚——同为 13px，看起来就是「大了一号」。**汉字不受影响**：两版汉字分别由 Microsoft YaHei（浏览器回退）与 YaHei UI 渲染，度量相同——提示文字五行在两图里高、宽都像素级一致，「预设选择」标题 24=24，是最硬的证据。

**为何不直接把全局字体换成 Segoe UI：** GPUI 主题只有一个 family 旋钮，换成 Segoe UI 后全部汉字要走 GPUI 的系统回退，而 FlyingPan 在同机同栈实测过该回退会把汉字渲染成假粗体模糊（其 main.rs 注释明载「避免 Segoe UI 回退假粗体模糊」，本应用当初正因此与它一致地钉住 YaHei UI）；GPUI 0.2.2 虽有显式 `font_fallbacks`，但没有全局设置入口，gpui-component 的 Theme 也不支持。为拉丁的 ±1px 墨迹差换上汉字假粗体，是拿小差异换大缺陷。本轮保留 YaHei UI，取舍在此明记，留待用户裁决（若用户更在意拉丁观感，可接受汉字风险再换）。

### 四、修法

只修根因一：`main.rs` 搜索框的 `Input` 元素上直接加 `.text_size(px(12.))`。依据 gpui-component 0.5.1 源码（input.rs）：组件的 `input_text_size` 施加在前，用户样式经 `.refine_style(&self.style)` 在后施加（render 链第 381 行），同属性后者胜——所以设在 Input 本体上能覆盖组件默认 14px，设在包装 div 上不能。已加注释说明此顺序关系，防止后人「简化」回包装层。未动任何布局尺寸、字重、字体与功能。

### 五、附带发现（非本轮范围，留给后续轮次）

量测时注意到 GPUI 版皮肤名文字在行内呈**居中**排布（短名如「test」明显居于行中央，原版为左对齐贴在图标后），且搜索框占位符左起点比原版右移约 19 设备 px（Input 组件内部 padding）。两者均属布局层、与字号无关，本轮按约束未动，建议后续单开一轮对照 skin-list 的行结构处理。

### 六、验证

- `cargo fmt --all` 已跑，跑后复检。
- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 真机验收口径：重跑 Run-GPUI.bat 后，搜索框占位符「搜索皮肤...」应与原版同大（明显小于本轮截图里的样子）；其余文字大小不应有变化（本轮只动了搜索框这一处）。拉丁字母看起来仍会比原版略大一点点——这是根因二的字体度量差，已在第三节明记，等用户裁决是否换字体。

---

## 修复（第 9 轮）：皮肤名「居中」与搜索框占位符右移

处理第 8 轮第五节的两个附带发现。方法同前：先像素量测定位，再回原版 CSS 对照，只动 `apps/osc-gpui/src/main.rs` 两处。

### 一、皮肤名居中：根因是名字里的空白run，不是布局

第 8 轮以为是行内居中排布，本轮量测证伪了「布局居中」并找到真因：

- **量测（GPUI 截图，设备 px）**：每行首字形「-」的墨迹恒在 x=56–62（与 CSS 应有位置严丝合缝：左 padding 10 + 图标 15 + gap 10 = 35 逻辑 px = 52.5 设备 px，加字形左轴承 ≈56）——文字本身就是左对齐起笔的。但「-」之后的正文起点逐行漂移：238 / 128 / 116 / 125 / 125 / 116 / 98 / 93 / 96 / 90 / 76 / 76 / 76 / 76 / 76 / 70。正文越短、漂移越大，短名（如「test」）看起来就像居中。
- **间隙量子化**：正文起点减「-」终点的间隙（逻辑 px）约为 117 / 44 / 36 / 42 / 42 / 36 / 24 / 21 / 23 / 19 / 9 / 9 / 9 / 9 / 9 / 5，可分解为 ≈4.7（ASCII 空格步进）与 ≈13（全角空格 1em）的整数组合——即**皮肤文件夹名里普遍夹着成串的 ASCII 空格与全角空格（U+3000）填充**（osu! 玩家为在游戏内皮肤列表里对齐/定位而加的填充，在资源管理器里也可见）。
- **原版为何紧贴**：原版截图 17 个可见行逐行量测，「-」后下一墨迹恒在 x=68（= 一个折叠后的空格；少数 77–79 的行是「《」字形墨迹内缩所致，文字起点仍是 68）——浏览器按 CSS 空白处理规则把**整串空白折叠成一个空格**，填充在原版里根本不显形；GPUI 不做空白折叠，按全宽逐字塑形，于是填充变成真间隙，把正文推右。

**修法（仅显示层）**：`render_skin_row` 里为显示单独算一份 `display_name = name.split_whitespace().collect::<Vec<_>>().join(" ")`（把所有 Unicode 空白run折叠为单个 ASCII 空格、去掉首尾空白，与浏览器渲染一致），行文字改用它渲染；点击处理与路径解析仍用原始文件夹名，行为不变。代码处有注释写明来由。

**量测自证（修后预期）**：修后每行正文墨迹起点应恒定回到「-」后一个空格处，即与原版同法量测的 x=68（设备 px，±2 阈值噪声）；短名不再居中。需真机重跑截图复测确认（VM 无法运行 GUI，此项为口径而非已验证结果）。

### 二、搜索框占位符右移：组件自带 input_px 叠加

- **量测**：两图搜索框左边界同在 x=14（设备 px）；占位符墨迹起点原版 x=30（距框外缘 17 设备 px = 11.3 逻辑 px ≈ 边框 1 + padding 10 + 字形轴承），GPUI x=49（24 逻辑 px），**多出 ≈13 逻辑 px（≈19 设备 px）**，与第 8 轮估计一致。
- **根因**：本应用的包装 div 已按原版 CSS 给了 px(10)（`.search-input input` 的 padding 6px 10px），但 gpui-component 的 `Input` 根元素还按 `Size::Medium` 施加了自带的 `input_px` = **12px**（styled.rs `Size::input_px`），两者叠加成 22px + 轴承 ≈ 24。没有前缀图标位的问题（本应用未设 prefix）。
- **修法**：在 `Input` 本体上加 `.px(px(0.))` 把组件自带水平 padding 归零（用户样式经 `refine_style` 在组件样式之后施加，与第 8 轮 text_size 的覆盖同一机制），只留包装层的 10px。修后占位符起点预计回到 ≈11–13 逻辑 px（与原版差 ≤2 逻辑 px，为 YaHei UI 与 YaHei 的字形轴承差，属第 8 轮根因二的已知噪声带）。

### 三、附带观察（非本轮范围，未动）

GPUI 搜索框整体高度 46 逻辑 px vs 原版 ≈29：组件 `input_h`（Medium = h_8 = 32px）固定高 + 包装层 py(6)×2 所致。本轮按约束只对齐水平起点，高度差在此明记，留待用户裁决是否单开一轮处理（改法：给 Input 设 `.h(px(17.))` 量级或换 Size::Small，但会同时动到组件字号/py，需单独评估）。

### 四、验证

- `cargo fmt --all` 已跑，跑后复检。
- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 真机验收口径：重跑 Run-GPUI.bat 后——① 皮肤名应全部左对齐紧贴图标（短名如「test」不再居中），正文墨迹起点与原版同法量测应恒在 x≈68（设备 px）；② 搜索框占位符左起点应左移约 19 设备 px、与原版基本齐平；③ 搜索框高度仍比原版高（第三节附带观察，未动），其余布局与功能不应有变化。

## 修复（第 10 轮）：搜索框高度对齐原版

处理第 9 轮第三节的附带观察（GPUI 搜索框总高 46 vs 原版），用户已确认单开一轮。只动 `apps/osc-gpui/src/main.rs` 一处。

### 一、46 的构成账（GPUI 侧）

| 构成 | 值 | 出处 |
|---|---|---|
| Input 根固定高（Size::Medium → `input_h` = h_8） | 32 | gpui-component 0.5.1 styled.rs `StyleSized::input_h` |
| 包装 div 的 py(6) ×2 | 12 | main.rs 搜索框包装层（按原版 padding 设的） |
| 包装 div 的 border_1 ×2 | 2 | main.rs 包装层 |
| **合计** | **46** | 与第 9 轮量测一致 |

注：Input 根另有 `input_py`（Medium = 8px），但根高已被 `input_h` 固定，py 不再叠加进总高，只影响内部排版。

### 二、原版依据（CSS 侧，总高 32）

`.search-input input`（components.css）无显式 height，只有 `padding: 6px 10px`、`border: 1px solid`、`font-size: 12px`。总高由内容行盒决定：base.css 的 `body { line-height: 1.5 }`，input 的 line-height 继承之（base.css 只对 input 重置了 font-family/font-size，未动 line-height），故行盒 = 12 × 1.5 = **18**；总高 = 18 + 6×2 + 1×2 = **32 逻辑 px**。第 9 轮截图量测的 ≈29 是墨迹阈值法的近似值，本轮按任务要求以 CSS 推导的 32 为准。

巧合值得记一笔：组件 Medium 的 `input_h` = 32 恰好等于原版的**总高**——第 9 轮的结构等于把原版总高当成了内容高，再叠上包装层的 padding 与边框，才多出 14。

Size 档位核对（styled.rs `input_h`）：Large = h_11 = 44、Medium = h_8 = 32、Small = h_6 = 24、XSmall = h_5 = 20。换档方案被否：Small/XSmall 都到不了目标内容高 18，且换档会连带改 `input_text_size`（Small → text_sm = 14px，破坏第 8 轮的 12px 对齐；XSmall 虽为 text_xs = 12px，但总高仍差 2px 且 input_px/py 一并变化），不如直接设高干净。

### 三、修法

在搜索框的 `Input` 本体上加 `.h(px(18.))`：18 正是原版的内容行盒，包装层继续提供 padding 6×2 与边框 1×2，合计 18 + 12 + 2 = **32 = 原版总高**。覆盖机制与第 8/9 轮同源——input.rs 的 render 把 `.refine_style(&self.style)` 放在组件自有样式（`input_h` 等）之后，用户高度胜出。改动只限这一个 Input（应用内目前唯一的输入框），未动全局、未换 Size 档位。代码处有注释写明 32 的构成与来由。

一点内部细节：组件根的 line-height 是固定 `LINE_HEIGHT = 1.25rem = 20px`（input.rs），比 18px 的根高多 2px；根为 `items_center` 且无 overflow 裁剪，单行文字垂直居中渲染，2px 对称溢出落在包装层 padding 区内，不产生可见差异。真机若发现文字垂直位置异常，先查这一条。

### 四、第 8/9 轮成果复核（防回归）

- 字号：`.text_size(px(12.))` 仍在 Input 本体，未动。
- 占位起点：水平方向只由包装 px(10) + Input `.px(px(0.))` 决定，本轮未触碰水平样式，占位起点应保持 ≈11–13 逻辑 px。
- 垂直居中：修后内容高 18 = 行盒名义值，`items_center` 居中，占位文字应在框内垂直居中（见第三节的 20px line-height 说明）。

### 五、验证

- `cargo fmt --all` 已跑，跑后复检。
- `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`（假 MSVC 垫片，方法同前）：**零错误、零警告**。
- `cargo check --workspace --all-targets --profile release-fast --target x86_64-pc-windows-msvc`：**零错误、零警告**。
- 修后预计总高 32 逻辑 px（= 48 设备 px @1.5 缩放），较修前 46 减少 14。真机验收口径：重跑 Run-GPUI.bat 后量测搜索框总高（框外缘上下，设备 px）应 ≈48；占位符左起点应维持 x≈30（设备 px，与原版同值）；占位文字垂直居中；皮肤列表位置随之上移 14 逻辑 px 属预期，其余布局与功能不应有变化。VM 跑不了 GUI，以上均为口径，需真机量测复核。

## 里程碑：行激活移植

把原版 JS 的行激活重算算法移植到 osc-core（新模块 `crates/osc-core/src/row_activation.rs`），并接进 GPUI 使用模式（含表格组的原始形态）。未推 GitHub。

### 一、原版语义与数据流（五个问题，逐条作答）

**① 激活状态有哪几档**
分两个层面。行级：行被某条已触发的 `select` 边锁定时进入「锁定」态——该行的 `sel` 归激活边管，用户点击整行被拦截（preset-selector.js:728），seed 兜底也豁免锁定行（由重算器 (d) 步的 `!actRows.has` 保证）。option 级（类名在 renderTableGroup，preset-selector.js:1345-1368；色值在 variables.css）：

| 态 | 类 | 视觉 |
|---|---|---|
| 选中 | `--selected` | 底 `--accent-bg-strong` = hsla(H,60%,65%,0.2)，字 `--accent` = hsl(H,60%,65%) |
| 被强制选中（activated） | `--activated` | 底 `--accent-dim` = hsl(H,80%,75%)，字 `--on-accent` = hsl(0,0%,10%)，字重 600，cursor default（设计文档 §11 写「红色高亮待定」，落地实现是浅强调色+深字，并非红色） |
| 激活源（source） | `--source` | 底 `--source` = hsl(H−20°,80%,75%)，字 `--on-accent`，字重 600——「我这一选触发了绑定」的那个已选 option |
| 禁用 | `--disabled` | opacity 0.4，pointer-events none |
| 组标签展开 | `--group-tag--expanded` | 子表格组 option 被选中且已展开：同选中的强调底/字；未选中时组标签底为 `--overlay-soft` = hsla(0,0%,100%,0.05) |

另有一次性动画（lock-pulse / disable-pulse / enable-pulse）：GPUI 无 CSS 动画对应物，本里程碑不做，只做静态态。

**② 重算规则**
核心是 `runActivationFixedPoint`（preset-selector.js:1165）的不动点循环（上限 60 轮），每轮依次：
1. `computeActivationTargets`（:1102）纯计算：收集当前可见行（`collectTableRows` 按 expanded 展开）；**源触发条件 = 任一可见行的 `sel` 值字符串形式命中 `activations[scopeGid]` 的键**（注意：不绑定源行——同一个源 option 键只要有任何可见行选中它就触发；存储注释亦明言「a preset appears in exactly one table group」，故源键按 option id 唯一）。目标行必须也在可见行集合内才生效（§5「仅对展开行生效」）。
2. (a2) 当前选择被 `disable` 边单独禁用的行：清 `sel`（若清掉的是 group 选择，同步从 owner 的 expanded 移除该子组），等 seed 重填。
3. (b) 上一轮锁定、本轮不再锁定的行：**保留其当前 sel 与展开态**，仅退出锁定集（落地行为；设计文档 §6 第三步草图写的是「回退到左起第一项」，实现时被明确改掉，代码注释 (b) 说明理由——「released target should hold its option」）。
4. (c) 强制目标 = 当作一次用户点击：写 `sel[dstRowKey] = dstOption`，并在 owner（`parseOwnerGid` 解析的直属表格组）的 expanded 上做互斥：目标是 group → owner 的 expanded 只保留该子组；目标是 preset → 清空 owner 的 expanded。
5. (d) seed + 展开派生：无选择且未被锁定的行，填左起第一个**未被禁用**（不在 singles 也不在整行 disabled 集）的 option；凡 `sel` 为 group 的行，确保该子组在 owner 的 expanded 里（展开是选中的派生，无独立展开操作）。

多源命中同一目标行：后写赢（按可见行自上而下扫描的触发顺序）。循环到无变化为止。

**③ 激活如何影响应用**
前端不传过滤后的清单给后端展开，而是反过来：前端维护 `activePresets`（每顶层组 = 各可见行当前选中预设 id 的派生数组，点击时由 `deriveActivePresets` 重算）与 `activeTableGroups`；`actionApply`（app.js:1262）组装 `ApplyDialog.showMulti({ presetIds: loose, groupIds: activeTableGroups })`，其中 loose = 所有 activePresets 拍平后**减去** `collectApplyUnits(活跃组)` 覆盖的预设（防双重应用）。对话框再调 `applyMultiplePresets(loose)` + 逐组 `applyGroup(gid)`（apply-dialog.js:334/343）。**后端 `apply_group` 自己从已持久化的 `tableRowSelection` 展开行**（前端每次表状态变化经 `saveTableState` 防抖 500ms 落盘，preset-selector.js:2356）。所以激活影响应用的唯一通道 = 被强制写进 `tableRowSelection` 并落盘的 sel 值；后端对「用户点的」和「边锁的」不可区分（设计 §2.2）。

**④ 表格组与普通预设行的区别**
表格组（`group.type === "table"`）是唯一带「选择+应用」语义的组：标题行 = radio + 名 + `[countAllPresets+1]` + 快捷键徽章，点击标题 = 激活/停用（普通点击 = 全局单选语义，Ctrl+点击 = 独立切换），**激活 ⇔ 展开**强制绑定，没有独立的折叠箭头。展开后主体是扁平表格：一行 = 固定 60px 标签（子普通组名，12px/600）+ 可换行的 option 片（12px，padding 2px 8px，圆角 3px，行内间隔 12px/4px）。每行单选：`sel[rowKey]` 恰为一个 option；option 两类——预设片（预设名）与组标签片（子表格组名，选中即展开、其子行以完整路径 rowKey 拼接在该行之后，视觉上不缩进、同一容器）。结构严格交替：表格组→（普通组行 | 直属行）→子表格组→…。普通预设行则是树里的叶子，点击走 activePresets 的单选/Ctrl 多选，不带行内联动。

**⑤ 跨最外层表格组绑定（v2 项）的落地程度**
原版**未落地**：编辑器 `findOptionContext`（preset-editor.js:496-503）明确把绑定限制在「包含源 option 的最外层表格组」内（scope），跨 scope 的边在数据层就不存在；设计文档 §12.2 也把它列为 v1 限制。本里程碑**不包含**它（复刻已落地行为）；核心 API 全部按 scope gid 键控，将来放开只需允许 activations 桶的源/目标跨 scope，不影响现有函数签名。

**附带更正**：`preset_manager.rs` 里 `Config::table_activations` 的旧注释写的是设计文档的列表形格式，与落地格式不符，已改正（存储本体一直是 Value，未受影响）；设计与落地的其余差异：落地多了 `disable` 效果与 needsReset、group option 可作源/目标（设计 §12.1 曾建议 v1 拒绝，未采纳）、释放行保留 sel（见 ②-3）。

### 二、移植的规则清单（osc-core `row_activation.rs`）

| JS 出处 | Rust | 内容 |
|---|---|---|
| `collectTableRows` :995 | `collect_table_rows` | __direct__ 行 + 标签行 + 展开拼接，rowKey 全路径前缀 |
| `collectAllRowsFor` :2485 | `collect_all_rows` | 全展开子树（scope 判定用） |
| `isScopeTable`（preset-editor.js:507） | `is_scope_table` | 无其他表格组以其为 option 的表格组才是 scope |
| `parseOwnerGid` :1290 | `parse_owner_gid` | 自倒数第二段起回扫最近的表格组段 |
| `optionKey` :1051 | `OptKey` | Preset(i64) ↔ 数字，Group(i64) ↔ 'group:<gid>'；`key_string` = JS `String(sel值)` |
| `computeActivationTargets` :1102 | `compute_activation_targets` | 纯函数：触发判定、select 锁定+兄弟禁用集、disable 单禁集、needsReset 集、已触发源集 |
| `runActivationFixedPoint` :1165 | `run_activation_fixed_point` | (a2) 清理被禁选择 → (c) 强制（含 owner 互斥）→ (d) seed+展开派生，60 轮上限 |
| header `restoreExpanded` :466 | `seed_table_defaults` | 缺失/失效选择回填左起第一项 + group 选择派生展开 |
| `collectApplyUnits` :2444 | `collect_apply_units` | **按后端语义移植**（见下方注） |

类型：`Activations / ExpandedMap / SelMap / SelBuckets` 均为解码后的强类型 map，配 `*_from_value / *_to_value` 与持久化 JSON 互转（effect 缺省 = Select，往返稳定）。

注：`collect_apply_units` 故意不逐字复刻 JS 版——JS 版递归时按 per-gid 桶取 sel，漏掉拼接进祖先表格的子行选择（其 sel 在 scope 桶里以全路径 rowKey 存储）；后端 `collect_units`（preset_applier.rs:1796）用单根桶+路径前缀遍历，那才是实际被应用的集合。本移植随后端语义，保证壳算出的「覆盖集」与后端实际应用集一致、不双重应用。

### 三、测试矩阵（`cargo test -p osc-core`：75 passed / 0 failed / 1 ignored，原有 57 无回归，新增 18）

| 用例 | 规则出处 | 期望 |
|---|---|---|
| collect_rows_direct_and_labeled | collectTableRows | 直属/标签行构成与顺序、rowKey、labelId |
| collect_rows_splices_expanded_child | 同上 | 展开子组行以 `1:100:101` 拼接、depth+1；收起消失 |
| compute_select_locks_row_and_disables_siblings | compute + 设计 §13 场景1 | Style=C → LN 锁 C，D/S 进禁用集，源集含 "10" |
| compute_no_fire_when_source_not_selected | compute | 源未选中 → 无锁定 |
| compute_disable_effect_and_needs_reset | compute | disable 只禁单项；当前选择被禁 → needsReset |
| compute_target_skipped_when_row_not_rendered | 设计 §5/场景4 | 选 B 时 A 的目标行不在渲染集 → 不锁；选 A → 锁 |
| fixed_point_seeds_and_forces | fixed point + 场景1 | 空态 seed 左起第一项后触发联动，目标被强制 |
| fixed_point_switch_source_relocks | 场景2 | 源 C→D，目标重锁 D，C 恢复可用 |
| fixed_point_release_keeps_selection | :1184 (b) | 源停触发 → 目标保留 sel、退出锁定 |
| fixed_point_needs_reset_reseeds_first_enabled | (a2)+(d) | 被禁选择清空后 seed 重填第一个未禁项 |
| fixed_point_group_target_mutex_expands | (c) | 强制 group 目标 → owner expanded 只剩该子组 |
| fixed_point_reexpand_relocks | 场景5 | 残留错误 sel 在重算时被覆盖回锁定值 |
| seed_defaults_repairs_stale_and_expands | restoreExpanded | 失效 id 回填；group 选择派生展开并 seed 子行 |
| apply_units_follow_backend_traversal | 后端 collect_units | 嵌套选择按全路径计入；选直属预设时子组不应用 |
| scope_detection | isScopeTable | 表格内嵌套非 scope；普通组内表格仍是 scope |
| owner_gid_resolution | parseOwnerGid | 三种 rowKey 形状的 owner |
| activations_json_roundtrip / sel_and_expanded_json_roundtrip | 存储格式 | 数字/'group:' /effect 往返一致 |

### 四、GPUI 接入点（apps/osc-gpui/src/main.rs）

- 状态：视图持有解码后的 `table_expanded / table_sel / table_activations`、`active_tables`（会话级，load 时清空）、合并后的 `row_vis / src_options / locked_rows`（`refresh_activation_view` 在每次表状态变化后重算，对应原版的 render 前刷新）。
- 渲染：`build_rows` 遇表格组不再树遍历其子级——标题行照旧；活跃时 `emit_table_body` 用 `collect_table_rows` 生成 TableRow（标签 60px/600 + 芯片流式换行），芯片按 CSS 类优先级着色（source > activated > selected/tag-expanded > tag 底），disabled 40% 透明；行底边框最后一行去掉。行高为估算值（`estimate_table_row_height`：按 YaHei 12px 字宽估算芯片宽、按列表宽折行；列表宽在 render 中由 viewport 宽度推导并在变化时重建行表）——这是虚拟列表必须先知高度的固有约束，真机若发现个别多行行高不准（重叠/留白），属此估算误差，报回来调常数。
- 交互：标题行点击 = `toggle_table`（普通 = 单选语义/唯一时停用，Ctrl = 独立切换；激活走 `activate_table` = seed + 不动点）；芯片点击 = `click_chip`（锁定行/禁用片直接返回；预设片互斥收起同行组展开，组标签片选中+展开，之后跑不动点）；普通预设行点击同步改为原版单选/Ctrl 语义，与表格共用同一选择模型。Esc 第一层同时清 loose 与活跃组。
- 落盘与应用：每次表状态变化即 `persist_table_state`（原版为 500ms 防抖，结果一致）；`refresh_apply_units` 维护 Apply 计数（loose 去覆盖 + 各活跃组单位数）；`apply_selected` 先落盘，再 loose 走 apply_preset/apply_multiple_presets、活跃组逐个 apply_group，结果聚合为一条状态。激活时跑不动点是与原版的唯一有意偏差（见 §一③后的说明：消除原版激活直后「显示已锁、应用未锁」的窗口，使「界面未激活者不被应用」恒成立）。

### 五、未包含项

- 跨最外层表格组绑定（v2）：原版亦未落地，见 §一⑤。
- 一次性动画（lock/disable/enable pulse、行进出场动画）：GPUI 无对应 CSS 动画机制，静态态已齐。
- 激活绑定的编辑 UI（拖拽绑定）：属编辑模式里程碑，本期只移植重算与使用模式呈现。
- 应用确认对话框：沿用此前里程碑的既定状态（未做），应用仍为工具栏点击直执。

## 修复：预设列表无法滚动

用户真机反馈：预设列表滚不动——底部行被裁切后无法继续向下滚（MNA 表格组展开时最明显）；同屏的皮肤列表可滚。根因不在高度链、不在尺寸数组、不在事件遮挡，而是**滚动句柄没有持久化绑定**。

### 根因（代码证据）

1. gpui-component 0.5.1 的 `v_virtual_list` 构造函数（`src/virtual_list.rs` 的 `virtual_list()`）在**每次调用时新建**一个 `VirtualListScrollHandle::new()`，并把内部 base div（`overflow_scroll`）`track_scroll` 到这个临时句柄上。
2. gpui 0.2.2 的 `Interactivity::request_layout`（`src/elements/div.rs`）：**只要元素 track 了句柄，滚动偏移就只从句柄读**（`self.scroll_offset = Some(scroll_handle.0.borrow().offset.clone())`）；无句柄时才走按元素 id 持久化的 element-state 回退路径。base div 永远 track 着句柄，回退路径永远不会生效。
3. 滚轮事件处理（同文件 paint 阶段）把 delta 累加进该偏移并 `cx.notify(current_view)` 触发重绘；重绘时 `v_virtual_list(...)` 再次被调用 → 新临时句柄偏移为 (0,0) → `VirtualList::prepaint` 按偏移 0 计算可见范围并钳制。结果是每帧都回到顶部，用户看到的是「完全滚不动」。
4. 组件自身的标准用法（gpui-component `src/list/list.rs`）：`ListState` 把一个 `VirtualListScrollHandle` 存为字段（构造时创建一次），渲染时在 `v_virtual_list(...)` 结果上链 `.track_scroll(&scroll_handle)` 覆盖临时句柄，`Scrollbar` 也绑同一个句柄。
5. 本壳现状：`main.rs` 全文没有任何 `ScrollHandle`/`track_scroll`（grep 为空）——视图没有句柄字段，`v_virtual_list` 调用只链了 `.size_full()`。第 5 轮移除第 4 轮的滚动条浮层时，视图里唯一的句柄也随之去掉；而滚轮路径自始未绑持久句柄。

### 对照排除的嫌疑

- **高度约束链**：根 → 选择器列 → body → 列表包装层的 `flex_1 + min_h_0/min_w_0` 完整，`v_virtual_list` 又链了 `.size_full()`，容器高度没有被内容撑开。
- **尺寸数组一致性**：`rebuild_rows()` 从同一份 `rows` 派生 `row_sizes`（`rows.iter().map(|r| size(px(0.), px(r.slot)))`），一一对应；`VirtualList::request_layout` 在 `item_sizes` 变化时会重算 sizes/origins/content_size，表格展开/折叠后的总高更新没有问题。
- **事件遮挡**：分隔条与提示面板是列表的同级 flex 子元素、不重叠；行内元素无滚轮监听。
- **皮肤列表为何能滚**：gpui 核心 `uniform_list` 不 track 句柄，其偏移走 element-state 回退路径、按元素 id 跨帧持久化——与虚拟列表的差异正在于此。

### 修法（`apps/osc-gpui/src/main.rs`）

- `UseModeView` 新增字段 `preset_scroll: VirtualListScrollHandle`（构造时 `VirtualListScrollHandle::new()` 创建一次），字段注释写明上述机制与「必须持久绑定」的原因。
- 渲染时在 `v_virtual_list(...)` 上链 `.track_scroll(&self.preset_scroll)`，与组件 `List` 的标准用法一致；未绕开虚拟化、未加额外滚动容器。
- `load_skin` 开头把偏移复位到 (0,0)：换皮肤后列表回顶部，与原版换皮肤重渲染的行为一致（其余 `rebuild_rows` 调用点不复位，折叠/展开时滚动位置由组件钳制保持）。

### 自查与验证

- 滚动范围：偏移钳制上限由 `VirtualList::prepaint` 按 `content_size`（全部行 slot 高之和）计算，修后滚轮 delta 累积在持久句柄上，可达最后一行。
- 表格展开/折叠：`row_sizes` 变化触发 sizes/origins/content_size 重算，偏移超限自动钳制，不回归。
- 应用/行点击：未触碰事件与应用路径；仅新增句柄绑定与载入时复位。
- `cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast` 均**零错误、零警告**。链接与真机滚动手感仍需用户跑 Run-GPUI.bat 验收。

## 里程碑：预览图（2026-12-09）

使用模式右侧面板从纯提示块做成真预览：悬停/选中预设（或分组）时显示名字、描述、预览图与变量区，语义逐条对齐原版 `preset-selector.js`。渲染路径照 FlyingPan 真机已验证写法（`apps/flyingpan/src/ui/wallpaper.rs`），不自创。

### 原版规格（出处：`osu-cleanup-src/src/renderer/js/components/preset-selector.js` 与对应 CSS）

- **面板构成**（`.preset-preview-panel`，`components.css`）：flex 0 0 40%、min-width 200px、padding 20px、纵向、align center、gap 12px、overflow hidden。自上而下：名字（14px/600 居中）、描述（12px 次色、行高 1.6、pre-wrap、居中，无描述不渲染）、图片区（flex:1，图 contain 居中，圆角 --radius-sm=4px）、底部变量区（全宽）。无图时图片区位置显示 12px muted 文字：未加载/无预览路径 = `selector.noPreview`（「暂无预览图」），文件缺失 = `selector.previewMissing`（「预览文件缺失」）。空状态（无悬停无选择）= 原五段提示文字居中。
- **悬停时序**：mouseenter 立即 `showPreview`，按 `lastPreviewId` 去重（同目标不重入）。未缓存单图：先渲染占位，200ms 后才发起加载（快速划过不发请求），加载失败/文件缺失记缓存 `false` 并显示缺失文字；缓存命中即时出图。序列（sequence）：先占位渲染，100ms 后加载首帧并显示，其余帧后台加载齐后才开始轮播，间隔 = 1000/fps（fps=-1 时 1000/帧数）；坏帧被过滤，不中断整体。
- **离开与恢复**：mouseleave 后 1000ms 定时器恢复到 `showSelectedPreview`；指针停在面板上且当前预览有媒体（有 previewPath）时保持不恢复，无媒体的悬停不被面板保持。`showSelectedPreview` 取首个顶层/普通组作用域里第一个有效预设出图，变量取该作用域全部已选预设；只有表格组选择时落回空状态。点击预设行也调用它（原版注释：悬停路径在指针仍在行上时优先——其 DOM 重渲染会让新行元素重新触发 mouseenter，等效于「点击只在未悬停时刷新面板」）。
- **悬停目标**：预设行、普通组标题、表格组标题、表格选项片（预设片→该预设、组标签片→子组）、带 data-group-id 的表格行标签（普通子组行；`__direct__` 行标签不绑）。
- **预加载**：换皮肤时全部预设 + 分组的 previewPath 入 LRU-60 缓存（键 = 相对路径，三态：未加载/加载中或失败/数据），`preloadedPaths` 保证被淘汰的条目也不重复取；换皮肤清缓存与 lastPreviewId。
- **变量区**（`buildVarsHtml` + `color-vars-manager.js` 的 `collectVarRefs`）：标题 `vars.previewHeading`（11px/600、大写变换）；引用计数扫描 actions 的 `skinIni[].value`、`fileTints[].color`、`fileLayers[].layers[].color` 三处 `var:` 引用；行按变量列表原序过滤已引用者，rgb/rgba 在前、分隔线（`.cvm__divider`：1px、margin 6px 2px）、tint 在后。行构成（`.cvm__*`）：色块 18×18 圆角 3px 带边框、类型标签 10px muted（rgb/rgba 显示 RGB/RGBA，tint 显示模式名）、名字 14px（base 字号）、refs>1 时显示 `vars.refs`。原版此区**可编辑**：色块点开取色器、tint 行带模式下拉——属颜色变量管理器范畴。
- **染色与预览的关系（关键裁定）**：原版使用模式面板从不给预览图染色——面板显示的是预设自带的静态 previewPath 图；WebGL 染色预览（`gl-preview.js`）只存在于编辑模式的染色页。故本里程碑面板传 `tint=None` 保持忠实；解码管线预留 `Option<&TintOp>` 并在给定时调用 osc-core `apply_tint_stage1`，供编辑模式里程碑直接复用。
- **染色算法对应**（`gl-preview.js` 着色器 vs `tint-pipeline.js` 的 `TINT_MODE_IDX` vs osc-core `apply_tint_stage1`）：15 种模式（枚举 0–14）一一对应，`replace` 为 CPU 默认臂/着色器 else 支；`parseColorUniforms` 与 core 的 `parse_color` 同规则（缺分量→0、alpha 缺省 255、clamp、round），强度 t=alpha/255，hue-shift 偏移 /360、/100、/100 两边一致。差异：着色器 f32 + 纹理双线性采样（crop 重映射时）vs CPU f64 逐像素（CPU 结果由 golden 测试与 JS 对齐固定）；overlay 阈值着色器 px<0.5 vs CPU p<128（半步边界差）；源像素 a==0 时着色器输出透明黑、CPU 跳过保留原像素（a>0 时两边都保留源 alpha）；着色器单 pass 含 crop+darken，CPU 分阶段执行。

### 实现映射（`apps/osc-gpui`）

- 新增 `src/preview.rs`：`PreviewTarget{key,name,desc,kind,path,frames,fps,var_ids}` 与 `preset_target()`/`group_target()`（从当前 scan 数据现场构造，悬停进入时才建，删掉的预设不会被显示）；`decode_preview_image(abs, Option<&TintOp>)`——先 exists + `path_matches_case` 检查（与原版缺失判定一致），再解码、缩略到最长边 1024、可选 stage1 染色、R/B 通道互换成 BGRA 后包 `RenderImage`（FlyingPan wallpaper.rs 同款：`image` crate 解码 → `to_rgba8` → 通道互换 → `RenderImage::new(SmallVec::from_elem(Frame::new(..), 1))`，渲染 `img(..).object_fit(ObjectFit::Contain)`）。依赖新增 `image="0.25"`、`smallvec="1"`（与 FlyingPan 同版本）。
- `UseModeView` 预览状态：`pv_target/pv_media{Placeholder,Image,Missing}/pv_seq+pv_seq_ix/pv_vars/pv_hover/pv_panel_hover/pv_gen/pv_restore_seq/pv_cache+pv_cache_order/pv_requested/pv_vars_cache`。方法组：`show_preview`（去重比较 key+var_ids——原版只比 key，壳里多比变量集，因为选择变化可保持目标不变而扩大变量区）、`start_image_load`（200ms 延迟）、`start_sequence_load`（100ms 延迟）、`restore_selected_preview`/`selected_preview_target`、`schedule_restore`（1000ms，含面板保持判定）、`hover_enter`/`hover_leave`（按 key 防陈旧 leave）、`panel_hover`、`preload_previews`、`reset_preview`。
- 悬停挂载：`preview_hover()` 构造函数——照 FlyingPan workshop 卡片的写法（普通闭包捕获 `Entity` handle 后 `entity.update`，不用 `cx.listener`）；挂在预设行、普通组标题行、表格组标题行、选项片、表格行标签（非 `__direct__` 行，gid 取 row_key 末段）上。纯 `Div` 没有 `on_hover`，标签与面板都先 `.id()` 成 Stateful（编译器报错后按 FlyingPan 元素形态修正）。
- 面板渲染 `render_preview_panel()`：空状态保留原五段提示；有目标时名字/描述/图片区/变量区按上表规格；变量区 `render_vars_section()` 只读渲染（色块由 `gpui::Rgba` 转 `Hsla` 上色；标题无 text-transform 可用，直接对本地化字符串 `to_uppercase()`，中文无影响）。`load_skin` 时 `reset_preview()` + `preload_previews(cx)`，与原版换皮肤清缓存一致。
- 变量行计算 `compute_var_rows()`：在后台执行器上跑（原版是 IPC 往返），按皮肤缓存结果；计数规则、排序（rgb/rgba 前、tint 后，稳定分区）、色块值解析（分量 <3 → 全 0；alpha = 第 4 分量/255，缺省 1）均按原版。

### 缓存与异步设计

- 图片缓存：LRU 容量 60（与原版同值），键 = 皮肤内相对路径，三态条目（Loading/Ready/Missing）；`pv_requested` 集合保证被淘汰条目不被预加载重复取（对应原版 `preloadedPaths`）。换皮肤整表清空。
- 异步：全部解码/染色/变量计算走 `cx.background_executor().spawn`，UI 线程只做状态写入；`pv_gen` 代数守卫——目标切换即自增，迟到的解码结果与序列轮播 tick 比对代数后丢弃，不会旧图盖新图。序列轮播用后台 timer 循环推进帧索引（间隔下限钳 5ms 防 fps 异常值空转）。
- 解码上限：最长边 1024（原版存全分辨率 dataURL；面板显示区远小于此，取舍记入差异）。

### 已知差异

1. **动画图**：GIF/APNG/WebP 的普通单图预设只显首帧（原版靠浏览器自动播放）；sequence 类预设已按原版轮播语义实现（GPUI 无现成动画支持，不自写帧引擎——sequence 的轮播是原版自己的逻辑，故照做）。
2. **序列坏帧**：原版逐帧过滤坏帧、用剩余帧轮播；壳里任一帧解码失败整组按缺失处理。且壳里全部帧解码完才开始轮播（原版首帧先行）——帧多时首帧出现略慢。
3. **变量区只读**：原版色块可点开取色器、tint 行有模式下拉；壳里只读，待颜色变量管理器/编辑模式里程碑。
4. **变量区出现时机**：原版等变量数据就绪后名字+图+变量一次写齐；壳里名字与图先行、变量算好后补入（本机文件读，通常同帧感知不到；慢盘上可能闪一下）。
5. **恢复预览的取预设**：原版按作用域顺序取首个作用域的第一个预设、变量只取该作用域；壳的选择是平坦集合，取最小 id、变量取全部已选——单选（绝大多数情况）完全一致，多作用域多选时变量集合略宽。
6. **解码分辨率**：壳缩略到 1024，原版全分辨率；在面板 contain 显示下肉眼无差，极端放大场景不适用（面板无放大功能）。
7. **表格行标签悬停**：用 row_key 末段数字作 gid 近似原版 data-group-id（嵌套子组行）；`__direct__` 行不绑，与原版一致。

### 验证

- `cargo test -p osc-core`：**75 passed / 0 failed / 1 ignored**，无回归。
- Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：均**零错误、零警告**（`cargo fmt --all` 已跑）。首轮 4 个编译错误（StyledImage 未导入、纯 Div 无 on_hover、像素迭代类型歧义）均按 FlyingPan 实际代码/gpui 0.2.2 源码修正，无编造 API。
- 边界照旧：check 不链接不运行，垫片下 C 依赖为空对象——真机验收（Run-GPUI.bat）口径：① 悬停/点击切换预设时预览跟随速度（预加载后应即时）；② 大图预设悬停是否卡顿（解码在后台，应不卡 UI）；③ sequence 预设轮播是否正常起播；④ 预览缺失/无预览路径预设的占位文字是否正确；⑤ 变量区色块颜色、refs 计数、tint 分隔线位置与原版并排对照；⑥ 指针从行移到面板上停留，预览是否保持、移开 1 秒后是否恢复到选中预设。

## 里程碑：编辑模式（2026-12-09）

最后一个大里程碑。本节先盘点原版编辑模式的全部功能面（逐项带出处），再拆分期，最后落第一期。原版出处根目录 `osu-cleanup-src/src/renderer/`，下文 `js/…` 均指 `src/renderer/js/…`。

### 一、原版规格盘点

#### 1. 模式切换与整体布局

| 项 | 原版规格 | 出处 |
|---|---|---|
| 切换入口 | 工具栏 `#btn-toggle-mode` 按钮（图标+文字随目标模式换：去编辑显示 edit 图标+「编辑模式」）；快捷键 Ctrl+E（两模式）；无皮肤时点击无效 | `index.html:118`、`js/shortcuts.js:5`、`js/app.js:1190,1344` |
| 脏守卫 | edit→use 且 `presetDirty` → 三选对话框（保存并切换／不保存／取消，`dialog.unsavedSwitch`，分组时文案换 `dialog.unsavedSwitchGroup`）；保存失败中止切换；use→edit 无守卫。进 edit 时清使用模式选择状态防旧 id 串扰；后端另有 `set_edit_mode(on)` 通知 | `js/app.js:1193-1229,891-893`、`js/tauri-api.js:103` |
| 切换动画 | 侧栏双层（use/edit 两层叠放）交叉滑动＋主区标签/内容淡入淡出，两段 `MODE_PHASE` 串行；切换中禁用按钮 | `index.html:127-167`、`js/app.js:118-188` |
| 编辑布局 | 侧栏编辑层＝「当前皮肤」头（文件夹图标＋皮肤名）＋「预设」区（计数＋预设树＋底部动作区）；主区＝`#view-editor`（编辑器）。编辑模式下 rescan 禁用、刷新动作直接返回（编辑假定磁盘上皮肤稳定） | `index.html:143-184`、`js/app.js:1383-1384`、`actionRefresh` |
| 皮肤元数据 | 点侧栏「当前皮肤」名打开元数据对话框：主题色相（滑杆拖拽实时全 UI 变色、取消回滚）＋自定义文字两行＋皮肤链接 → `skin_set_meta` 落盘 | `js/components/skin-meta-dialog.js:1-9`、`js/app.js`（updateSkinHeader） |

#### 2. 预设树／分组树（编辑侧栏，`js/components/preset-list.js`）

| 项 | 原版规格 |
|---|---|
| 树渲染 | `rootChildren`＋`groups` 递归；组头＝折叠箭头＋名＋子项计数，预设行＝名；层级缩进 |
| 选择模型 | 单击单选（`selectedPreset`／`selectedGroup` 互斥）、Ctrl 切换、Shift 范围选（`js/components/selection.js`）；恰好单选才载入编辑器，多选（>1）时编辑器整体锁定（标签禁用＋内容不可交互） |
| 折叠 | 点箭头切换（`setGroupCollapsed` 落盘）、Shift 递归展开/折叠；右键组头＝折叠切换（屏蔽系统菜单） |
| 底部动作区 | 「+ 新建预设」「+ 新建分组」「+ 新建复选组」「保存」（主按钮，未脏禁用，文案随脏态/选中类型变）＋虚线红框删除区（拖拽目标） |
| 新建预设 | 先过脏守卫；父级推导：选中分组→其子级、选中预设→其同级、无选择→根；以 `__new__` 打开空表单（保持原选中高亮作参照）；保存得新 id 后 `movePresetGroup` 移入目标父级并选中它 |
| 新建分组/复选组 | 无选择→名称弹窗后 `addGroup(名, 父=null, kind)`；有选择→`createGroupWithSelected(kind)`：命名→在共同祖先层建组→选中项整体移入；表格嵌套冲突时有拍平规则（见下） |
| 表格行 | 表格组头旁有「+ 新增行」：在表格组下建普通子分组即一行 |
| 拖拽排序/移动 | 预设行与组头均可拖；落点三区：上 40%＝之前、下 40%＝之后、中 20%＝嵌套（仅组头）；同父排序走 `reorderChildren` 原子全序 API，跨父先 `move*` 再 reorder；拖到列表空白＝移到根层末尾；表格约束在 drop 时校验：行内禁再嵌普通组（`group.cannotNestInTableRow`）、表格组嵌套深度超限须拍平（`needsFlattenBeforeNest`→`group.flattenConfirm` 对话框→`flattenGroupSubgroups`） |
| 删除 | 拖到删除区即删（无确认框）：预设 `deletePresets` 批量；分组 `deleteGroupRecursive` 递归并回报删除计数；删后 id 紧凑化、重注册全局快捷键、清预览缓存 |
| 复制 | Ctrl+Shift+C → `duplicateSelected`：预设原地深拷贝（名加后缀「 - 副本」）；分组整棵子树深拷贝（逐组/逐预设新建＋`cloneTableStateForGroups` 按 id 映射复制表格状态与激活边） |
| 脏切换守卫 | 点任何新选择前 `confirmSwitchIfDirty`：未保存的新预设（`__new__`）静默丢弃；其余弹三选（保存并切换／不保存／取消），保存失败中止切换 |

#### 3. 编辑器（`js/components/preset-editor.js`）

| 项 | 原版规格 |
|---|---|
| 标签页 | 基本信息／INI／文件／图像／图层 五页，滑动下划线指示器；Shift+滚轮切页、数字键 1–4、Tab 键序定制；切页关取色器 |
| 空状态 | 五标签（禁用貌）＋`editor.emptyHint` 长帮助文（新建流程、嵌套、表格语义、快捷键一览） |
| 分组差异 | 普通分组只有基本信息可用（其余标签禁用）；表格分组与预设五页全开（表格组有自有 actions）；编辑数据统一走 `editData{kind, meta, actions, _preview*, _groupId, _isTableGroup, _originalName}` |
| 基本信息 | 名称（标签带 `[#id]` 调试图标）、描述（多行）；名称/描述在 change（回车/失焦）时写回 editData，脏标记由容器 input 委托在首次真实输入时置位（checkbox 除外） |
| 预览图槽 | 基本信息内嵌 `preview-upload.js`：点选文件→写入并设路径；kind＝image/sequence；sequence 可改 fps（−1＝1 秒播完所有帧）；可移除；预设走 meta.preview*、分组走 `setGroupPreview`，同一组件 |
| 激活绑定槽 | 基本信息内、仅当当前项是某最外层表格组内的选项时出现（`findOptionContext`）：拖另一选项入投放区＝绑定激活（select），Shift+拖＝禁用（disable）；合法目标＝不同顶层行、或源的自身后代（`topRowOf`/`isAllowedTarget`）；同一行内 select 与 disable 互斥；绑定行可多选、拖到删除区解绑；存储 `tableActivations[srcGid][srcOptionKey]=[{dstRowKey,dstOption,effect}]`（消费端已在行激活里程碑实现） |
| 保存 | Ctrl+S／侧栏保存按钮→`doSave`：先 blur 当前字段提交在途值、关取色器浮层；预设走 `savePreset`（meta 组装规则：kind≠image 才存 previewKind、sequence 才存 frames/fps、image 时显式删除残留 sequence 字段）；分组走 `doSaveGroup` 四段：改名才 `renameGroup`＋`setGroupDescription`＋`setGroupPreview`＋（仅表格组）`setGroupActions`；成功后重扫、清预览缓存、清脏、把编辑器重载为落盘态 |
| 单删 | `doDelete`（确认框＋`deletePreset`）存在于模块 API，但当前 UI 无入口调用它——删除一律走侧栏拖拽删除区（盘点备注，非遗漏） |

#### 4. 动作编辑（`actions = { skinIni, fileCopies, fileDeletes, fileTints, fileLayers }` 五数组，`preset-editor.js:7,142`）

| 类 | 编辑器 | 规格要点 |
|---|---|---|
| skinIni | `ini-editor.js`＋`ini-field-defs.js`＋`op-table.js` | 行＝section／maniaKeys／key／value；字段定义表驱动类型化输入（布尔/颜色/字符串/枚举）；[Mania] 按键数多实例；perColumn 列展开成组、组头聚合编辑；条目可为变量引用（`varMode`）或删除操作（`_delete`）；行可拖到删除区删；「轨道居中」「填充全部列」等批量工具 |
| fileCopies＋fileDeletes | `file-copy-editor.js` | 拷贝与删除同一张表；行＝source／destination／exact；系统文件选择器选源；同目标多源成 seq 组（组头可整组重选源）；音频源（mp3/wav/ogg）渲染波形可试听、图片源有缩略图；拖到删除区删行 |
| fileTints | `tint-editor.js`＋`gl-preview.js`＋`tint-pipeline.js` | 左操作表、右实时预览＋三段控件：染色（15 种模式分组、颜色、强度＝颜色 alpha、hue-shift 三偏移、变量模式）→裁剪（cropA–D、平铺与方向）→变暗（darken 距离/不透明度）；预览 WebGL 单 pass（数学与后端 apply 同源）；多选行批量改参；拖动颜色时 rAF 实时预览 |
| fileLayers | `layer-editor.js` | 合成操作＝destination＋canvasMode（bottom＝底层尺寸／max＝各轴最大）＋图层栈（自上而下：source／exact／blendMode／opacity／offsetX/offsetY＋每层独立 Stage-1 染色）；右键切换单行普通/染色视图、按钮一键全切；9 宫格对齐只写 offset；右侧合成预览；多选仅用于批量删除 |

动作复制粘贴（`preset-editor.js` copyActions/pasteActions）：Ctrl+C 复制**当前标签**的选中行（按类深拷贝），Ctrl+V 粘到另一预设/表格组；按类别去重键判冲突（INI＝section◆maniaKeys◆key、拷贝＝source、删除＝path、染色＝source、图层＝destination），冲突逐类弹窗选跳过/覆盖/追加（INI 无追加）；Esc/关窗＝整次粘贴取消。

#### 5. 其余功能面

| 项 | 原版规格 | 出处 |
|---|---|---|
| skin.ini「编辑器」 | 即 INI 标签：编辑的是「应用时写入 skin.ini 的键值动作」，不直接改皮肤的 skin.ini 文件；字段全集由定义表给出（约 165 行） | `js/utils/ini-field-defs.js` |
| 颜色变量 | 工具栏调色板按钮打开管理器（两模式可用）：三类 rgb/rgba/tint；行＝色块＋名（tint 带模式下拉）；双击改名（级联改写全部引用）、右键点两次删除（3 秒内二次右键确认、无弹窗）、底部新增；每行显示引用计数；取色器内有同组件的 picker 作用域版 | `js/components/color-vars-manager.js:1-16`、`index.html:110` |
| 导入/导出 | 无独立导入导出 UI：数据本体即皮肤目录内 `config.osp`；双击 .osp（文件关联）→定位所属皮肤并切过去（使用模式）；分享＝拷贝皮肤目录 | `js/app.js:331`、`js/api.js:87` |
| 撤销 | 无应用级撤销（全仓 grep undo 无结果）；仅输入框原生行为＋脏守卫的「不保存」回滚 | — |
| 脏标记 | `presetDirty`：任一字段首次 input 即置位（容器委托监听），保存/删除/切换成功后清零；保存按钮与 Ctrl+S 受其门控 | `preset-editor.js:13-22`、`js/app.js:2613-2624` |

#### 6. 数据落点核对（osc-core `preset_manager`）

- 存储：皮肤目录 `config.osp`（SQLite；旧 JSON 懒迁移）。`Config{ nextPresetId, nextGroupId, rootChildren, groups: Vec<Group>, presets: Vec<Value{id, meta, actions}>, tableExpandedChildren, tableRowSelection, tableActivations, accentHue, customText1/2, skinLink }`＋颜色变量表。`Group` 类型含 `type`（"" / "table"）、description、preview 四件套、actions（表格组自有动作）——与 JS 数据模型逐字段对应。
- 写接口**已全部存在**（抽取核心库时即从 Tauri 后端整表搬入）：`save_preset / delete_preset / delete_presets / add_group / remove_group / rename_group / move_preset / move_group / reorder_children / set_group_collapsed(_batch) / delete_group_recursive / set_group_description / set_group_preview / set_group_actions / flatten_group_subgroups / set_table_state / set_skin_meta / list·upsert·rename·delete_color_var`，并已有 39 个 preset_manager 测试（往返、直写、id 紧凑化、表格状态克隆等）。**本期不新增核心接口**，只补编辑器视角的往返测试（见验证）。

### 二、分期

| 期 | 范围 | 不包含 |
|---|---|---|
| 一期（本轮） | 模式切换（含脏守卫三选）；编辑侧栏骨架（当前皮肤头＋预设树＋底部动作区）；五标签骨架；结构编辑：新建预设/分组/复选组、改名（经基本信息保存）、删除（预设带确认、分组递归直删）、同父上/下移排序；基础字段编辑：名称/描述/预览图路径；保存全链路（预设 `save_preset` 合并写回、分组改名＋描述＋预览三段）；脏标记与未保存处理 | 动作内容编辑（四标签只读列出已有动作）；拖拽；多选；复制；激活绑定编辑；皮肤元数据对话框；颜色变量管理器；表格拍平规则；新建分组不做「移入选中项」 |
| 二期 | 动作编辑其一：INI 动作表＋文件拷贝/删除表（含行选择、删除区等价交互、文件选择器、字段定义表移植） | 染色/图层的内容编辑 |
| 三期 | 染色编辑器＋图层编辑器：CPU 管线预览（复用 `preview.rs` 预留的 `TintOp` 接口）、三段控件、每层染色、合成预览 | 变量模式编辑（随四期） |
| 四期 | 余项：颜色变量管理器、皮肤元数据对话框、激活绑定编辑槽、拖拽排序/移动、多选与复制子树、表格拍平、动作复制粘贴 | — |

一期细则（与原版的口径对齐方式）：

- **新建分组的父级规则**（一期简化）：当前编辑目标是分组→新组建在其内（由此可给表格组加行）；是预设→建在该预设的同层；无选择→根层。不做原版「把选中项移入新组」。
- **排序**：上移/下移按钮作用于当前编辑目标在其父级 children 中的位置，走 `reorder_children` 全序写回（与原版拖拽同一后端 API）。
- **字段提交时机**：GPUI 的 Input 状态即真值，保存直接读状态——原版「change 才提交、保存前先 blur」的在途值问题在此不存在（差异记入实现映射）。

### 三、一期实现映射（`apps/osc-gpui/src/main.rs`，核心库仅改一处＋补测试）

- **状态**：`UseModeView` 新增 `mode: AppMode`、`edit_target: EditTarget{None,New,Preset,Group}`、`edit_tab`、`edit_loaded: Option<Value>`（预设＝`load_preset` 全量 blob；分组＝合成的 `{meta, actions}`）、`edit_is_table`、`edit_new_parent`、三个 `InputState`（名称/描述（multi_line）/预览路径）、`edit_snapshot`、`edit_dirty`、`edit_rows`、`edit_collapsed`、`edit_thumb(+gen)`、`modal: Option<Modal>`。
- **脏判定**：不用「Change 即脏」的标志位，而以快照比对——`edit_snapshot` 在加载时先于 `set_value` 写入，三个输入的 Change 订阅统一调 `refresh_edit_dirty`（值≠快照才脏）。程序化加载天然干净，且把值改回原样自动消脏（比原版更准，原版只置位不清）。
- **模式切换**：工具栏按钮与 Ctrl+E 走 `request_toggle_mode`（按钮图标/文案随目标模式换，与原版一致；图标用现有的 edit/play 顶替原版 use 图标）。进编辑时：使用模式恰单选一个预设→载入它，否则空状态。退回使用模式走脏守卫，通过后 `load_skin` 全量刷新。
- **脏守卫**：`nav_with_guard(PendingNav)` 统一拦截选择切换/新建预设/退回使用模式；未保存新预设静默丢弃，其余弹 `Modal::ConfirmDirty`（保存并切换→`do_save_edit` 成功才执行待办；不保存→清脏执行；取消→关弹窗）。弹窗为根视图绝对定位遮罩卡片（`render_modal`），Esc 关闭；名称弹窗另支持回车确认。
- **结构编辑**：编辑树 `build_edit_rows` 按 rootChildren 递归拍平（本地 `edit_collapsed` 控制折叠，点箭头切换、stop_propagation 防误触行选）；行点击经守卫载入。新建预设按一期父级规则打开空表单，保存后 `move_preset` 移入目标父级并选中；新建分组/复选组经 `Modal::NamePrompt` 命名后 `add_group` 并直接载入。删除：预设先确认（`Modal::ConfirmDeletePreset`）后 `delete_presets`；分组 `delete_group_recursive` 直删并以状态行回报计数。排序：底部 ↑/↓ 按钮对当前目标在其父级内交换位置，走 `reorder_children` 全序写回。
- **基础字段与保存**：基本信息页＝名称（带 `[#id]`）/描述（多行）/预览图路径（文本框）＋异步解码的预览缩略图（`preview::decode_preview_image`，代数守卫）。保存 `do_save_edit` 直接读 Input 状态（无原版的 blur 提交问题）：预设把三字段合并进 `edit_loaded` 全量 blob 后 `save_preset`（路径清空时同步删 previewKind/Frames/Fps，复刻 doSave 的显式删除）；分组走改名（仅变更时）＋`set_group_description`＋`set_group_preview` 三段。成功后 `refresh_skin_data` 重扫并重载目标为落盘态、清脏、状态行报「已保存」。
- **四标签只读**：`action_lines` 从 `edit_loaded.actions` 生成摘要行（INI＝`[Section] Key = Value`（Mania/删除标记另注）、文件＝拷贝 `src → dst`＋删除行、图像＝源/目标＋染色模式名、图层＝目标＋层数），空时显示原版空文案。普通分组时除基本信息外标签禁用（opacity＋不可点），空状态显示五标签＋`editor.emptyHint` 全文。
- **核心库改动（仅一处行为修正）**：`build_preset_entry` 原先用白名单重建 meta，未知 meta 键在保存时被静默丢弃（actions 是整表克隆故无此问题）。改为「克隆入参 meta 后规范化已知字段」，未知字段自此往返保留——这是原版编辑器在新旧版本数据互通时的真实隐患，非臆测：新增测试先复现丢失、修后通过。

### 四、与原版的已知差异（一期）

1. 无模式切换动画（侧栏双层滑动/淡入淡出）；GPUI 里直接切换。
2. 新建分组不做「把选中项移入新组」（`createGroupWithSelected`），父级规则见一期细则；表格拍平规则未实现（深层嵌套表格的约束校验只剩核心库自身的报错）。
3. 排序用 ↑/↓ 按钮代替拖拽；删除用按钮代替拖到删除区（预设多了确认框——来自 `doDelete` 的原版确认，分组无确认与原版一致）。
4. 无多选：编辑树只有单选，多选锁定态未实现；复制（Ctrl+Shift+C）未实现；表格组内「+ 新增行」按钮未做（以「选中表格组→新建分组」等价完成建行）。
5. 预览图槽只有路径文本框＋缩略图：无文件选择器（GPUI 侧无已验证的系统对话框路径）、无 sequence 的 fps 编辑、无移除按钮（清空路径即移除，保存时同步清 sequence 字段）。
6. 激活绑定槽未实现（基本信息页无此区）；消费端（行激活）不受影响，绑定数据经 `set_table_state` 等路径原样保留。
7. 皮肤元数据对话框未实现：编辑侧栏的皮肤名不可点。
8. 编辑模式内 Space 应用未接（原版有「未保存先确认」的应用流）；Ctrl+R 在编辑模式按原版保持惰性。`set_edit_mode` 后端通知无对应物（GPUI 壳无此后端概念），未模拟。
9. 保存时名称两端空白会被 trim（原版预设保存存原样、分组 trim；此处统一 trim，无实际影响）。
10. 像素级版式（标签高度、表单间距、树行高 32px 等）按结构近似取的常数，未逐项对照原版 CSS，等用户并排截图后在对照轮收。

### 五、验证

- `cargo test -p osc-core`：**77 passed / 0 failed / 1 ignored**（原 75 无回归＋新增 2）：`editor_preset_save_preserves_unknown_fields`（含未知 meta/actions/op 内字段的预设经「加载→只改名→保存」后全量保留）、`editor_group_structure_round_trip`（表格组＋行组＋预设的建/改名/描述/预览/自有动作/激活边落盘、根层 reorder、递归删除计数与子树清理；删除会紧凑化 id，断言按名核对）。
- Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**（`cargo fmt --all` 已跑）。首轮 13 个错误均为接线问题（模块别名、元组 id 形态、AnyElement 转换），按编译器与 gpui 源码修正，无编造 API。
- 边界照旧：check 不链接不运行——真机验收（Run-GPUI.bat）口径：① Ctrl+E/按钮进出编辑模式，未保存时退回是否弹三选、保存失败（如空名）是否中止；② 新建预设填名保存后，使用模式里是否出现且位置/父级正确；③ 表格组里新建行（选中表格组→新建分组）、改表格组描述后保存，使用模式预览是否更新；④ 删除预设（确认框）/删除分组（计数提示）后树与使用模式是否一致、id 紧凑化后激活/快捷键有无错位；⑤ ↑/↓ 排序后退出到使用模式顺序是否保持；⑥ 四个动作标签的只读列表与原版同预设逐行对照。

### 六、第一期视觉对照轮（2026-12-09，用户并排截图）

GPUI 截图 `image-5cd94689.png` vs 原版 `image-7fca66df.png`。以下每项：差异 → 原版数值（出处）→ 改法 → 自查。

1. **树行**。旧：固定行高 32px、缩进 14px/层、计数 `[n]` 12px 纯文本、复选组徽标为描边灰字、无文件图标。原版（components.css `.preset-tree__group-header`/`.preset-tree__item`）：padding 5px 8px、gap 6px、radius 4px；缩进 depth×20px（preset-list.js `renderGroupNode`/`renderPresetNode` 的 margin-left）；组名 11px/600/`--text-secondary`/letter-spacing 0.3px；折叠图标槽 16px、14px 上下文（字形 1.15em，layout.css `.icon`）；预设行图标 `Icons.use('file')`、12px 上下文，行名 12px；计数 `.preset-tree__group-count`＝10px/`--text-muted`/`--bg-tertiary`/padding 1px 6px/radius 8px，数值＝`countAllPresetsRecursive`（表格组 +1 计自身），0 时不渲染；选中态＝`--accent-bg-strong` 底＋1px `--accent-dim` 内嵌 outline；复选组徽标 `.preset-tree__table-badge`＝10px/600/padding 1px 5px/radius 3px/`--group-tag`（accent hue+60，60%，75%）字 on `--group-tag-bg`（同色 10%），位于组名之前。改法：`render_edit_row` 按行类型分建（组＝箭头槽[恒显示]＋徽标＋组名＋药丸；预设＝file 图标＋行名），行高改内容高（py 5px）、缩进 20px/层、选中以常驻 1px 边框（未选透明）模拟 inset outline；`build_edit_rows` 的 count 改递归预设数（新增 `count_presets`，表格 +1），顺带删除因此闲置的 `has_children` 字段；新增 `file.svg`（自原版 sprite `icon-file` 符号逐路径转写、路径标签自闭合）与 `group_tag`/`group_tag_bg` 色板助手。自查 ✓（含 check 警告清零）。
2. **侧栏头**。旧：两行（标签行＋皮肤名行）、皮肤名 13px 粗体白色、预设计数 `(n)` 文本。原版（index.html 侧栏结构＋layout.css `.sidebar__header`/`.sidebar__skin-name`＋variables.css `--tab-height: 39px`）：当前皮肤是**单行**头部、高 39px 与右侧标签栏齐平，左＝folder 图标＋11px/600/大写/`--text-muted` 标签（letter-spacing 0.5px），右＝皮肤名 13px/500/`--accent`、padding 2px 8px、max-width 65%、space-between 右置；预设头左＝file 图标＋标签，右＝`#preset-count`（与组计数同款药丸）。改法：头部改单行 39px、皮肤名强调色 MEDIUM 右置（max_w 182px ≈ 65%×280）、预设头补 file 图标与药丸计数。自查 ✓。
3. **底部动作区**。旧：按钮高约 30px 级但保存禁用时变灰底、容器 padding 12px、无删除区。原版（layout.css `#preset-bottom-actions` padding 8px 16px 12px＋border-top；preset-list.js `buildBottomActions`：每按钮外层 padding 4px 16px；components.css `.btn--sm` padding 4px 10px/12px/500；`.btn--secondary`＝`--bg-tertiary`＋边框；`.btn--primary`＝`--accent` 底/`--on-accent` 字/600；`.btn:disabled` **仅** opacity 0.4、无样式回退；删除区内联样式 margin 4px 16px 12px、padding 12px、2px dashed `--danger`、radius `--radius`(6px)、12px、opacity 0.5、常驻）。改法：按钮 py 改 4px、字重 MEDIUM（保存 SEMIBOLD）、保存恒为强调色填充（禁用仅 0.4 透明，hover 用 `--accent-hover`，新增助手）、容器改 px16/pt8/pb12/gap8（等价于原版 4px 槽间距）、新增常驻删除投放区。自查 ✓（虚线与点击行为两点差异见下方未对齐清单）。
4. **编辑器空状态帮助文**。旧：12px 但行高 19px＋gap 3px 叠加、`--text-secondary` 偏亮、续行顶格、空白行仅 8px。原版（components.css `.editor-empty` flex 双向居中、`.editor-empty__hint` 12px/line-height 1.6/`--text-muted`/`pre-line`/padding 24px 36px/width 100%）。改法：行高改 19.2px 纯行高无 gap、色改 muted、空白行占整行高；bullet 行拆「12px 标记槽＋正文 flex_1」实现悬挂缩进；空状态内容容器改居中 flex＋hint 自带 24/36 padding。**实测附注**：像素量测原版截图，hint 共 6 个文本带（左缘 x=507/511，DPR 1.5），第 4 条在该窗口宽度下**并未折行**、CSS 本身亦无 text-indent——悬挂缩进是为 GPUI 侧发生折行时续行与首行文字对齐而设，量测得原版「▸→正文」偏移 ≈10 CSS px，与 12px 标记槽近似。自查 ✓。
5. **标签栏**。旧：基本信息白字粗体＋黄色下划线、标签 py 7px、栏无底色。原版（components.css `.tabs` padding 0 16px/`--bg-secondary` 底/border-bottom；`.tab` height 39px/padding 0 18px/13px/`--text-muted`、hover `--text-secondary`；`.tab--active` ＝ `--accent` **文字**；`.tabs__indicator` 2px accent 滑条贴底边，`.tabs--empty` 时 display:none 且全标签 opacity 0.4/muted/不可点；`.tabs--disabled` 非基本标签同式变暗）。改法：标签改 39px 高/px 18/常态 muted、激活 accent 字＋自带 2px accent 底边（代滑条、无滑动动画）、栏加 bg-secondary；空状态全标签 0.4＋muted＋无指示条；普通分组的非基本标签维持 0.4 变暗。自查 ✓。
6. **内容区内边距**。原版 `.tab-content` padding 20px（旧 24px 已改 20px）；空状态由第 4 项的居中容器接管。自查 ✓。

仍未对齐（如实列）：

- **letter-spacing**（组名 0.3px、侧栏头 0.5px）：GPUI 0.2.2 无 letter-spacing API（查其源码 styled/text 均无），未做——与使用模式既有缺口同项。
- **删除区虚线边框**：GPUI 0.2.2 边框只有实线，2px 实线代替虚线。
- **投放区交互**：拖拽本体仍在四期；本轮投放区在有选中项时兼作点击删除（原版点击无反应），属权宜差异，四期接拖拽后应移除点击行为。
- **指示条滑动动画**未做（激活下划线直接切换）；模式切换动画同既有差异 1。
- **树行 sticky 横滚定位**（原版行 `position:sticky; left:8px` 配合列表横滚）未模拟：GPUI 树为纵向 `uniform_list` 无横滚，未滚动态下视觉一致。
- **皮肤名 hover 底色**（`--accent-bg`＋`--accent-hover` 字色）未加：该元素在原版可点开元数据对话框（四期），hover 态随四期一并补。
- ↑/↓ 排序按钮原版无此物（原版拖拽排序），系一期替代物，本轮仅做同高对齐，存废随四期拖拽落地再定。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**。真机复核口径：树行高与图标/药丸是否与原版并排一致、保存按钮未脏时是否为「暗下去的黄绿」而非灰、空状态标签是否全暗无下划线、帮助文居中位置与弱灰是否对版。

### 七、对照轮二：基本信息表单（2026-12-09，用户并排截图）

GPUI 截图 `image-7c704578.png`（编辑分组 Head）vs 原版 `image-fd681864.png`（编辑复选组 Normal）。两张图均为 1924px 宽、同一显示缩放；像素量测（DPR 1.5）先行坐实原版各盒高度，再对 CSS。每项：差异 → 原版数值（出处）→ 改法 → 自查。

1. **表单宽度**。旧：表单 `max_w 560px`，量测 GPUI 名称框 x=452..1292（宽 840 设备 px＝560 逻辑 px）后大片留空。原版：`.tab-content`（components.css:313）仅 padding 20px、无 max-width；`.form-group`/`.form-input` 无宽度约束，字段横贯内容区全宽（量测原版名称框右缘贴内容区右界）。改法：删 `max_w(560.)`，表单 `w_full`。自查 ✓。
2. **输入规格**。旧：名称框总高 46 逻辑 px（量测 69 设备 px）、标签 12px 粗体 `--text-primary`、输入字 12px、描述框总高 68。原版（components.css `.form-group` gap 6px/margin-bottom 16px；`.form-label` 13px/500/`--text-secondary`，preset-editor.js:430,434 名称与描述标签均内联 `font-weight:600`；`[#id]` 尾标为独立 span＝11px/400/`--text-muted`；`.form-input` height 28px/padding 4px 10px/字号 inherit＝body 14px；`textarea.form-input` min-height 80px/resize vertical）：量测原版名称框 42 设备 px＝28 ✓、描述框 120＝80 ✓。改法：标签改 13px/SEMIBOLD/`--text-secondary`＋尾标独立 11px muted（基线对齐成行）；名称框改**定高 28px 的边框盒＋输入居中**——关键教训：gpui-component 的 Input 根元素以自身 Size 高度（Medium＝h_8 32px）为准、用户 `.h()` 压不过（量测使用模式搜索框至今仍是 46px 总高而非第 10 轮以为的 32px，该「已修」结论就此更正）；故由边框盒定高、输入（appearance 关、无底无边）居中溢出无害。描述框定高 80px、内边距 4/10、多行输入高 70px。自查 ✓。
3. **预览图片槽**。旧：一个「预览图路径」文本输入框＋下方 140px 缩略图（原版无此物）。原版（preview-upload.js `render`/`renderContent`＋components.css `.upload-zone`）：标题块＝外层 div margin-bottom 8px＋h3 13px/600/`--text-secondary`/margin-bottom 2px（components.css h3 基准 14px/600 被内联 13px 覆盖字号）；无图＝`.upload-zone`（2px dashed `--border`、radius `--radius` 8px、**内联 padding 12px 覆盖类的 36px**、hover `--accent-dim` 边＋`--accent-bg` 底）内 `icon-image`（icon--md＝32px，layout.css:149）＋4px 间隔＋12px/`--text-secondary`「点击选择图片」，量测区高 125 设备 px ≈ 82 逻辑 px＝12×2＋32＋4＋18（行高）＋边框 4 ✓；有图＝居中块：图（`.upload-zone__preview` max-height 160px、margin-top 4px）、路径行 11px muted（margin 4px 0；序列显示「N frames」）、序列帧率行 11px muted（margin-top 4px）、按钮行 margin-top 8px＝「更换图片」`.btn--secondary.btn--sm`＋（序列）「修改帧率」＋「移除」`.btn--danger.btn--sm`（`.btn` radius `--radius-sm` 4px/border 1px；`--sm` padding 4px 10px/12px；secondary＝`--bg-tertiary` 底＋`--border` 边；danger＝透明底、`--danger` 字与边、hover `--danger-bg`）；文件缺失＝`#preview-missing` 12px `--danger` 文案。改法：整段按此重建（新增 `image.svg` 自 sprite `icon-image` 逐路径转写；标题下补回包裹层的 8px 间隔）；路径文本框删除，路径改为有图状态下的只读信息行。自查 ✓。
4. **选图接通**。原版点击投放区/更换按钮开系统文件选择（preview-upload.js `doFileDialog`：过滤器 Image＝png/jpg/jpeg/gif/webp/apng/bmp、多选、起始目录＝当前预览所在目录否则皮肤根、结果转皮肤相对路径、皮肤外文件 Toast 警告、多选转序列并问帧率）。改法：新增 `apps/osc-gpui/src/file_dialog.rs`——移植 FlyingPan `ui/backdrop.rs` 已验证的 comdlg32 `GetOpenFileNameW` 直封写法（其交接约定：必须在后台线程调用），加 `OFN_ALLOWMULTISELECT|OFN_EXPLORER` 多选解析与初始目录；`pick_preview_files` 以 `spawn_in`＋background_executor 调用，相对路径换算（反斜杠归一）与皮肤外警告照原版；单选＝image、多选＝sequence 后开帧率弹窗。帧率弹窗 `Modal::FpsPrompt`（复用既有弹窗骨架，含 Enter 确认/Esc 取消）：`promptFps` 的归一规则照搬（0→−1、−1 保留、其余下限 1），待定帧挂在弹窗变体上、**确认时才落**（原版多选后取消帧率问询即不建序列，语义一致），**不含**原版弹窗内的实时帧轮播预览。元数据经 `set_edit_preview_meta` 写回（路径走输入框 Change 事件触发脏标记比对；kind/frames/fps 写入 `edit_loaded` 的 meta，image 时删序列三字段——与 `setPreviewMeta` 同语义）；顺带修一处一期隐患：新建预设保存分支原只写 name/desc/previewPath，保存前选好的序列元数据会丢，现从 `edit_loaded` 合并三字段。自查 ✓。
5. **激活绑定区**。旧：整段缺失。原版（preset-editor.js `renderActivationSlot`＋components.css `.act-drop`/`.act-target`）：仅当被编辑项是某最外层表格组内的**选项**时出现（`findOptionContext`：预设须出现在某表格的 `collectAllRowsFor` 行内；表格组须为非 scope 且被另一表格收为行选项；行分组/普通分组/scope 表格/未保存预设均无此区）；结构＝`.form-group`（margin-top 14px）→标签 13px/600/`--text-secondary`→说明 11px muted（margin-bottom 6px）→投放区 `.act-drop`（2px dashed、radius 4px、padding 10px、12px muted 居中）→删除区（同式＋`--danger` 色、opacity 0.5，两区间距＝form-group gap 6px）→列表（margin-top 8px）：空＝11px muted「暂无绑定」；每行 `.act-target`＝padding 6px 8px、margin 4px 0、radius 4px、1px `--border`、底＝color-mix(`--overlay-soft` 60%)≈白 3%、12px，标签＝全路径（`fullPathLabel`：scope 表名／逐段行标签或子表格组名／选项名，「 / 」连接），尾徽标 10px/padding 1px 5px/radius 2px（激活＝`--accent-bg-strong` 底＋`--accent` 字；禁用＝`--danger` 18% 底＋`--danger` 字）。改法：osc-core 已有同语义 `collect_all_rows`/`is_scope_table`，在 main.rs 移植 `find_option_context` 与 `activation_path_label`，绑定数据读视图已解码的 `table_activations`（`Activations`）；整段按上述数值渲染，已有绑定只读呈现。自查 ✓（量测校验：原版投放区/删除区各 63 设备 px＝42 逻辑 px＝padding 10×2＋行高 18＋边框 4 ✓；区距预览内容＝margin-top 14——表单 gap 16 与之叠加后以 −2px 上边距抵消，合计 14）。
6. **预设基本信息同标准自查**。原版预设与分组共用同一 `renderBasicTab` 模板（仅标签文案与 id 来源不同），规格本就一致；GPUI 侧同为一套代码路径，无分叉。✓。

仍未对齐（如实列）：

- **虚线边框**：投放区与两个绑定区在原版均为 2px dashed；GPUI 0.2.2 无 dashed，沿用上一轮权宜以 2px 实线代替。
- **绑定拖拽编辑本体**仍在四期：本轮两区仅渲染（无点击行为），绑定行不可选/不可拖（原版可多选、拖至删除区删绑定）；hover 高亮（`.act-drop--over` 等）随拖拽一并在四期补。
- **帧率弹窗无实时预览**：原版 `promptFps` 内嵌帧轮播预览，本轮弹窗仅输入＋确认/取消。
- **描述框缩放手柄**：原版 textarea `resize: vertical` 可拖高（WebView 原生手柄）；GPUI 无对应物，固定 80px 默认高。
- **输入框聚焦边框**：原版 `.form-input:focus` 边框变 `--accent`；GPUI 侧边框在包装盒上、聚焦态在内部 Input，两者未联动，本轮未补（名称/描述框点击后边框不变色）。
- **有图状态呈现细差**：图片缺失判定以解码失败为准（原版为文件读取失败），个别「文件存在但解码不支持」的格式（如 apng 在 image crate 的支持差异）提示文案可能与原版不一致；加载完成前有一瞬既无图也无缺失提示（原版以 display:none 的 img 占位，视觉等价）。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**。真机复核口径：表单是否全宽、名称框/描述框高度与原版并排一致、点投放区能否弹系统选图并回填（皮肤外文件应报警告）、多选后帧率弹窗与序列呈现、编辑一个表格内预设/嵌套复选组时绑定区是否出现且已有绑定路径标签正确、编辑普通分组/行分组时绑定区应不出现。

### 八、小修：搜索框高度边框盒化（2026-12-09）

沿革更正：第 10 轮「搜索框总高已修到 32 逻辑 px」的结论**不成立**——当时改法是在 Input 本体上加 `.h(px(18.))` 并假设 refine_style 顺序使用户高度胜出；对照轮二第 2 项量测证伪：gpui-component 的 Input 根元素以自身 Size 高度（Medium＝h_8 32px）为准、用户 `.h()` 压不过，搜索框实际仍为 46 逻辑 px（32 组件高＋包装层 py 12＋边框 2）。第 10 轮小节的数值账（原版总高 32＝行盒 18＋padding 6×2＋边框 1×2）本身无误，错的只是覆盖机制的判断。权威解法以对照轮二在编辑表单名称框落地的「定高边框盒＋输入居中」为准：由包装盒定高、appearance 关闭的输入居中、其 32px 根溢出不可见。

本修（只动 `apps/osc-gpui/src/main.rs` 三处）：

1. **使用模式侧栏搜索框**：包装层由 `px(10)/py(6)` 改为定高 32px 边框盒（`.h(px(32.))`＋flex＋items_center＋px(10)），总高真正等于原版 32 逻辑 px；占位文字 12px（Input 本体 text_size，第 8 轮）与左起点（Input 本体 px 归零，第 9 轮）均未动，不回退。原「`.h()` 会胜出」的注释已改写为更正后的机制说明。
2. **NamePrompt 弹窗**（新建分组/复选组命名）：同隐患——包装层 px(10)/py(6)＋组件 32＋边框 2＝46px。原版该字段为 `.form-input`（preset-list.js:1218 `#new-group-name-input`），规格为定高 28px 边框盒；改法同名称框：包装盒定高 28px＋输入居中。
3. **FpsPrompt 弹窗**（序列帧率）：同隐患——包装层 w(80)/px(10)/py(4)＋组件 32＋边框 2＝42px 高。原版该字段为 `.form-input`＋内联 width:80px（preview-upload.js:295 `#fps-input`），即 80 宽×28 高边框盒；改法：包装盒 w(80)/h(28)＋flex 居中＋px(10)，py 移除。

全量排查：应用内 `Input::new` 共 5 处，余下两处（编辑表单名称框、描述框）已是对照轮二落地的边框盒写法，无此隐患；其他源文件无 Input 用法。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**。真机复核口径：重跑 Run-GPUI.bat 后量测搜索框总高（框外缘上下）应 ≈48 设备 px（32 逻辑 px @1.5 缩放）、占位符左起点维持原版齐平、文字垂直居中；新建分组弹窗与帧率弹窗的输入框高度应与编辑表单名称框一致（28 逻辑 px）。

### 九、对照轮三：收尾级小差异（2026-12-09）

用户并排截图（GPUI `image-419af486.png`／原版 `image-c5f30f12.png`）后的收尾轮，只收截图里剩下的可见差异，均以像素量测＋CSS 出处定案（只动 `apps/osc-gpui/src/main.rs`）：

1. **选中行样式**。原版（components.css `.preset-tree__group-header--selected`/`.preset-tree__item--editing`）：底 `--accent-bg-strong`＋`outline: 1px solid --accent-dim; outline-offset: -1px`——轮廓本就存在，问题不在边框而在**盒的位置**：量测选中行底色包围盒，GPUI 为 x 3→419（整宽），原版为 x 123→415；被选行在原版是深度 4，其盒左缘 ≈81 逻辑 px＝depth×20。原版的行盒由各层祖先 children 容器的 20px 累进 padding 顶到该偏移（行自身 padding 仍是 5px 8px），GPUI 旧实现把缩进做成整宽行盒的内 padding，底色与边框便铺满整行。改法：`render_edit_row` 拆两层——外层无样式整宽 div（仅作 uniform_list 行根＋id），内层盒 `margin-left = depth×20px`、`flex_1`，hover/选中底色/边框/点击全挂内层盒（与原版「点缩进空白命中祖先而非行」一致）；内层盒另给独立 id（`on_click` 需要）。选中行高量测：原版 42 设备 px＝28 逻辑 px，改后由下项行高对齐后一致。
2. **分组行文字偏粗**。量测：组名峰值色两边同为 176（`--text-secondary` 69% ✓）、预设名同为 232（91% ✓），颜色无误；但组名笔画覆盖率 GPUI 0.265 vs 原版 0.089（约 3 倍），放大裁图证实 GPUI 的组名是全粗体字面、原版是真 Semibold。根因：原版拉丁字走字体栈首选 **Segoe UI**（有真 600 字面），GPUI 全局字体为 **Microsoft YaHei UI**（仅 400/700 两档），SEMIBOLD 落到 700。改法：组名与表格徽标改 `FontWeight::MEDIUM`——YaHei UI 同样无 500 字面、回落 400 字面，为现有字库下最接近 Segoe UI Semibold 的呈现（徽标放大裁图亦显示原版为有效常规字重、同理处理）；**这是视觉等效替换而非 CSS 字面值**，字体选型若变更须改回 SEMIBOLD。预设行 12px/400/`--text-primary` 与 CSS 一致、无字面问题，仅补行高（下项）。
3. **侧栏头皮肤名**。原版 `.sidebar__skin-name`（layout.css）：13px/500/`--accent`、padding 2px 8px、`max-width: 65%`、overflow hidden＋nowrap＋ellipsis。旧值 182px 是按侧栏全宽 280 算的；CSS 百分比以头部**内容盒** 252px（280−左右 padding 14×2）为基数，65%＝164px，已改。GPUI `truncate()` 经查 gpui 0.2.2 `styled.rs` 即 overflow-hidden＋nowrap＋text-ellipsis 三件套，与 CSS 等价，放不下时出省略号而非硬裁。
4. **表单纵向间距**。根因是行高：原版正文 `line-height: 1.5`（base.css body），而 GPUI 未设行高时用 YaHei UI 字体度量（≈1.69 倍）——由「描述」段量测反推（段高＝margin 16＋标签行＋gap 6，原版 42 逻辑 px → 标签行 19.5；GPUI 实测 44 → 标签行 ≈22），全表单累计漂移约 +12 逻辑 px（激活绑定标签量测差 +28 设备 px ≈ +19 逻辑 px，其中预览块内部占大头）。改法：表单全部文本显式设 1.5 倍行高——标签/预览标题/绑定标题 13px→19.5、缺失提示/按钮/两区/绑定行 12px→18、路径/帧率/说明/暂无绑定 11px→16.5、徽标/计数 10px→15、组名 11px→16.5、预设名 12px→18、皮肤名 13px→19.5、侧栏删除区 12px→18。附带纠正一处自查发现：名称/描述标签字重——`.form-label` 基准虽为 500，但 preset-editor.js:430,434 对本页两标签内联 `font-weight:600`（绑定标题 :735 亦然），且量测显示这批（以中文为主的）标签在 GPUI SEMIBOLD 下覆盖率与原版基本一致（0.472 vs 0.456），故**维持 SEMIBOLD 不动**，与第 2 项的拉丁文本区别处理。
5. **投放区/删除区高度**。原版 `.act-drop`：padding 10px＋12px 文本行高 18＋2px 边框＝42 逻辑 px（对照轮二已量测 63 设备 px ✓）；GPUI 旧值因文本行高 ≈20.3 而约 44.3，补 `line_height(18)` 后归位 42。侧栏删除区（内联 padding 12px）同理：原版 12×2＋18＋4＝46，补行高后一致。两区间距（form-group gap 6px）、列表上距（margin-top 8px）原本即对，未动。
6. **NamePrompt 字号**。原版该字段为 `.form-input`（preset-list.js `#new-group-name-input`），字号 inherit＝14px；GPUI 输入由 12px 改 14px（上一轮小修留的待裁项，本轮对齐）。同查 FpsPrompt 输入已为 14px，无需动。

仍未对齐（如实列）：虚线边框仍以实线代替（同前轮）；组头 `position: sticky` 的横滚钉住与右侧渐隐罩（`.preset-list-fade--right`，原版选中行底色在右缘被渐隐罩洗淡）未实现，GPUI 内层盒右缘与侧栏齐平；字距（组名 0.3px、头部标签 0.5px）GPUI 0.2.2 无 API（同前轮）。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**。真机复核口径：选中行的底色/边框应从该行缩进处起、不再贴侧栏左缘；组名与徽标粗细应明显变细、与原版并排接近（若 MEDIUM 回落字面与预期不符——过细或仍粗——回报后一行可调）；长皮肤名应在 164px 处出省略号；各段纵向位置与原版并排时漂移应消失（重点看激活绑定段的整体上移）。

### 十、小修：编辑侧栏左下角动作区对齐（2026-12-09）

用户截图（GPUI `image-4df482b6.png`）指出编辑侧栏左下角没对齐。对照原版 `image-fd681864.png` 量测＋CSS/JS 出处坐实（两图同为 1924 设备 px 宽、DPR 1.5，侧栏右缘同在 x≈420 设备 px＝280 逻辑 px）。

原版规格：容器 `#preset-bottom-actions`（layout.css:379）padding 8px 16px 12px＋border-top 1px、`--bg-secondary` 底；`buildBottomActions`（preset-list.js:1060 起）把每个按钮包在内联 `padding:4px 16px` 的 slot 里、按钮 `width:100%`——故各行水平内缩＝16＋16＝**32 逻辑 px/侧**；按钮为 `.btn--sm`（components.css:2 `.btn`、:91 `.btn--sm`：padding 4px 10px、12px/500、border 1px、radius `--radius-sm` 4px），量测总高 36 设备 px＝**24 逻辑 px**、行距 pitch 48 设备 px＝32（24＋上下 slot 各 4）；删除区为内联样式 margin 4px 16px 12px、padding 12px、2px dashed `--danger`、radius `var(--radius)`＝8px、opacity 0.5，总高 46、其下留白＝margin-bottom 12＋容器 padding-bottom 12＝24。原版截图量测：按钮/删除区左右缘 x 50→372 设备 px（内缩 33.3≈32 ✓），保存行下缘→删除区上缘 12 设备 px＝8 ✓。

GPUI 旧实现量测：按钮 x 27→395 设备 px（内缩仅 ≈17)、按钮高 ≈43 设备 px≈28.7、pitch ≈37.3、保存行→删除区间隔 ≈13.3、删除区下留白仅 12。根因两条：① 只有容器一层 16px padding，缺 slot 的第二层 16px；② 按钮靠 py(4)＋默认行高（YaHei UI ≈1.69 倍）撑高，比原版高 ≈4.7。删除区本身高度 46 本已对（对照轮三补过行高 18)，错的是它的边距构成。

改法（只动 `apps/osc-gpui/src/main.rs` 的 `render_edit_sidebar` 底部块）：

1. 容器保持 px(16)/pt(8)/pb(12)/border-top，去掉 `gap(8)`；每行套 slot wrapper（px 16、py 4）复刻原版 slot——各行左右缘回到 32 内缩线、行间 8、首行距 border-top 为 8＋4＝12（量测原版 13.3≈1 边框＋12 ✓）。
2. 三个新建按钮、保存按钮、↑↓ 按钮一律改定高 24px 边框盒（h(24)＋flex 居中，去 py）——沿用对照轮二坐实的定高写法；按钮圆角 4（`--radius-sm`）不变。
3. 保存行与 ↑↓ 同处一个 slot：保存 flex_1 占剩余宽、↑↓ 各 34 宽、gap 8，行总宽与上下全宽行同为 216 逻辑 px。
4. 删除区改由 wrapper（px 16、pt 4、pb 12）实现其 margin：上距＝保存 slot 的 pb 4＋pt 4＝8、下留白＝pb 12＋容器 pb 12＝24、左右同在 32 线；圆角由误写的 6 改回 `--radius` 的 8（虚线仍以 2px 实线代替，同前轮）。

自查：改后几何账——按钮左右缘 32→248、保存行总宽 216、高 24、pitch 32、删除区 32→248／高 46／下留白 24，与原版逐项一致；未动树区、头部与其他区域。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**。真机复核口径：底部五个元素左右缘应成一条线（内缩明显比旧版深）、与原版并排时按钮更扁（24 逻辑 px）、删除区下方留白变宽。

### 十一、小修两项：删 ↑↓ 按钮、空状态帮助文顶对齐（2026-12-09）

用户截图（GPUI `image-5692295c.png`）两问：① 保存行旁的 ↑↓ 是什么、原版没有；② 空状态帮助文跑到内容区中间去了。

1. **删 ↑↓**：那是一期用按钮替代拖拽排序的权宜物，原版编辑树只有拖拽排序、无任何排序按钮（规格盘点 §一.2 的拖拽三区落点）。本轮整行删除（`move_btn` 闭包与 `move_target` 函数一并移除，文件头注释同步），保存按钮改回原版整宽（`w_full`，与三个新建按钮同规格）。**状态写明：编辑树暂时无排序手段**，`reorder_children` 核心接口保留未动，待四期拖拽落地后由拖拽落点接回——不留任何替代控件。
2. **帮助文顶对齐**：第一期对照轮把 `.editor-empty` 的声明照单全收做成了双轴居中——但该规则在 components.css 中的位置（:295）**早于** `.tab-content--active { display:block }`（:323)，两者同为单类选择器、同权重，后者胜出，故原版实际是普通 block 布局、顶对齐，`align-items/justify-content` 是死声明。双证量测（原版 `image-7fca66df.png`,DPR 1.5）：内容区顶 y=188 设备 px，帮助文首行字形 y=261，偏移 73 设备 px＝48.7 逻辑 px，与 CSS 账「.tab-content padding-top 20＋hint padding-top 24＝44＋首行字形上沿余量 ≈4.7」吻合（若真居中应下移数百 px)；左缘字形 x 偏移 58 逻辑 px ≈ 20＋36＝56＋字形边距 ✓。改法：空状态容器与普通分支同构（p 20、`overflow_y_scroll`），hint 块保留自带 px 36 / py 24，代码注释写入级联结论防再踩。帮助文其余排版（12px／行高 19.2／悬挂缩进标记槽）不动。

验证：`cargo test -p osc-core` **77 passed / 0 failed / 1 ignored** 无回归；`cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets`（dev）与 `--profile release-fast`：**零错误、零警告**（删除后一度出现的 `parent_of_group` 未用警告已通过连带删除该助手清除——它唯一的调用方就是 `move_target`，四期拖拽需要时再加回）。真机复核口径：保存行应整宽、无任何箭头按钮；空状态帮助文应从内容区顶部（距顶 44 逻辑 px）开始、不再居中。

### 十二、编辑模式二期：INI 动作与文件动作编辑（2026-12-09）

一期把 INI／文件两个标签页做成只读摘要，二期按原版把两张操作表做成可编辑。新增文件：`apps/osc-gpui/src/ini_defs.rs`（字段定义表移植）、`apps/osc-gpui/src/op_edit.rs`（纯逻辑移植）；`main.rs` 新增操作表状态、逻辑与两个标签页渲染；`file_dialog.rs` 泛化出过滤器参数；`ui_text.rs` 新增 INI 标签访问器；核心库只加测试、不改接口。

#### 原版规格（带出处）

**INI 编辑器**（`js/components/ini-editor.js`、`js/utils/ini-field-defs.js`、`js/utils/op-table.js`）：

- 添加栏：Section 下拉（General／Fonts／Colours／CatchTheBeat／Mania 五个）＋Mania 键数输入（仅 Mania 显示，1..18）＋Key 组合框（可搜索下拉，列当前 section 的定义字段、排除 `Keys` 字段，选项显示 key＋本地化标签）＋「+ 添加」「+ 删除」两按钮。后者加的是带 `_delete: true` 的删除动作。
- 添加校验：未选 section／key 提示 `ini.selectSectionKey`（删除为 `ini.selectDeleteTarget`）；**key 必须命中字段定义表，否则 `ini.invalidKey`——原版界面不提供任意自定义键**（本期任务书「自定义键的加法」以代码为准：不存在此功能）；Mania 未填合法键数提示 `ini.enterManiaKeys`。新动作值取字段 `default` 或空串；每条新动作都带 `_cn`＝添加当时的字段标签。
- perColumn 字段添加时展开为键数条（模板 key 的 `#` 换成列号 0..N-1），每条 `_cn` 追加 `ini.columnSuffix`。去重键＝section＋key＋maniaKeys＋_delete：全重复提示 `ini.opExists`／`ini.delOpExists`，部分重复提示 `ini.skippedDup` 跳过数；新行添加后被选中。
- 表格四列（72px／120px／minmax(120px,1fr)×2）：操作标签（修改＝accent／删除＝danger）｜分区标签（Mania 显示 `Mania (NK)`）｜键名 13px＋本地化描述 10px muted｜值控件。值控件按定义表类型：bool＝开关；section 型＝下拉（仅 3 个字段有此类型）；rgb／rgba＝28×28 色块（2px 边框）＋文本框（存规范形 `r,g,b[,a]`，输入可解析 hex／rgb()／逗号式，提交时规范化）；path＝文本框＋文件夹按钮（PNG 单选，选中后 `convertToSkinIniPath`：转皮肤相对路径、去扩展名、去 `@2x`、去帧号 `-N`、去 `-x/-dot/-comma/-percent` 后缀）；integer／number／string／list＝文本框。
- 特殊工具：list 型 Mania 字段有「填充全部列」（首值重复 count 次；count 按字段 `fillCount`：键数／键数−1（ColumnSpacing）／键数＋1（ColumnLineWidth））；`ColumnStart` 有「轨道居中」弹窗（公式 `ColumnStart = (480×ratio − (ΣColumnWidth + ΣColumnSpacing)) / 2`，ratio 默认 16/9，三输入全非空才可确认，取值优先预设自身条目、其次皮肤实际 skin.ini 同键数 section）。
- perColumn 组：连续同 base key 条目（≥2）折叠为组头行（「分组」标签可点展开／折叠）；组头带临时值控件＋「填充全部列」把组头值写全部成员；组头选中＝选全组；成员行不可重排。
- 行交互（op-table.js 两表共享）：单击／Ctrl／Shift 选择（点已全选的唯一行＝取消选择）；拖到删除区删行（**无确认**，提示 `ini.deleted`）；拖拽重排（`reorderArray` 语义）；改值在 change（回车／失焦）时提交、多选时按控件类型同步到其他已选行（`syncField`）。

**文件编辑器**（`js/components/file-copy-editor.js`）：

- 统一视图＝fileCopies 在前＋fileDeletes 在后；写回时按类型拆回两数组、各自保序（`applyFileOps`）——跨类型拖拽的相对顺序不跨桶保留，应用语义只取决于桶内顺序。
- 行四列（72px／minmax(120px,1fr)×2／120px）：操作标签（复制＝accent／删除＝danger）｜文件（缩略图 28×28＋文件名；音频源为音乐图标＋波形）｜目标路径（仅拷贝行：文本框；删除行此格为 danger 色 `file.removeLabel`）｜精确查找开关。exact 开关**仅当源文件名带 `@2x` 后缀时可用**，其余行渲染为禁用、未勾选、opacity 0.4（数据值保留但不可改）。
- 添加拷贝／删除：都先开系统文件选择（全部文件、多选、起始＝皮肤根）；**只收皮肤内文件**，转相对路径，皮肤外逐个以 `file.outsideSkin` 警告跳过；新拷贝行 `{source, destination: '', exact: false}`、新删除行 `{path, exact: false}`，追加到各自桶尾并选中。
- 目标路径提交时规范化：去引号；绝对路径→皮肤内转相对（比较大小写不敏感）、皮肤外警告 `file.destOutsideSkin` 并清空；反斜杠转正斜杠；再经 `appendSrcExt` **去掉目标文件名的扩展名与 `@2x`、只存目录＋词干**（源的完整后缀由后端应用时回填）。
- 序图列组：连续帧（同 base、同风格 `-N` 或无连字符 `N`（仅白名单名 sliderb／pippidon*，与 osc-core 的 seq-nohyphen.json 同一份）、序号严格 +1 递增）≥2 折叠为组头：标签＝base＋`-{末帧号}` 或 `{末帧号}`＋后缀、带成员数 `(N)`；组头有临时目标路径／exact 控件＋「填充」按钮（写全部成员）；组头缩略图点击＝整组换源；成员行不可换源、不可拖。
- 换源：点普通行缩略图开多选文件对话框，所选文件替换该行（保留其 destination／exact）；点已选区内行则对全部已选目标批量换源。成员行禁用换源。
- 音频波形／试听走 Web Audio（解码画波形、点击播放／暂停）。删除／重排／选择与 INI 表共用 op-table 机制（拖删无确认，提示 `file.deleted`）。

**保存序列化字段集**（`preset-editor.js` doSave／doSaveGroup）：skinIni 条目 `{section, maniaKeys?, key, value}`＋可选 `_cn`、`_delete: true`、`varMode: true`（非 Mania 条目不带 maniaKeys 键）；fileCopies `{source, destination, exact}`；fileDeletes `{path, exact}`。分组保存四段：改名（仅变更时）＋描述＋预览＋（仅表格组）`setGroupActions`。

**词条**：`iniFields`（104 条）／`iniOptions`（15 条）在两份 locale 里现成。注意 `iniOptions` 是**扁平键**（如 `"SpecialStyle.0"`、`"SplitStages. "`），原版 JS 是单键直查；`ui_text::text` 按点分段下钻查不到——`ui_text.rs` 新增 `ini_field_label(key)`／`ini_option_label(field_key, value)`（后者以 `"{key}.{value}"` 作 iniOptions 下的单键查），带 en 回退、查不到回退原 key／value，与原版 fieldLabel／optionLabel 一致。

#### 实现映射

- `ini_defs.rs`：`INI_FIELD_DEFS` 全表按原版顺序移植（General 17、Fonts 6、Colours 17、CatchTheBeat 3、Mania 其余，含 AnimationFramerate 的 min −1／forbidden [0]、ColumnSpacing 的 fill KeysMinus1、ColumnLineWidth 的 fill KeysPlus1、SplitStages 默认值 `" "`、各 section 型 options、perColumn 标记）；`fields_of_section()`、`find_field()`（直查＋`#` 模板匹配）、`base_key()`。
- `op_edit.rs`：`parse_frame`／`seq_key`／`has_2x`／`path_basename`／`append_src_ext`／`convert_to_skin_ini_path`／`parse_color`＋`normalize_color`（接受逗号式、#hex、rgb()/rgba()）／`parse_var_ref`／`ini_row_plan`（perColumn 折叠）／`file_row_plan`（序图列折叠）／`reorder_array`，均为 op-table.js 与两编辑器内对应函数的逐项移植，SEQ_NOHYPHEN 白名单与核心库 seq-nohyphen.json 同源（硬编码同份并注明出处）。
- `main.rs` 操作表：视图持 `ini_inputs`／`file_inputs` 两组与数据平行的行输入状态。**提交模型**：文本类控件不逐键写数据，而是在保存前、一切结构操作（增／删／移动／填充／开弹窗）前、以及脏守卫 `nav_with_guard` 判定前统一 flush，flush 时套原版提交规范化（颜色规范化、目标路径 appendSrcExt 等）——落盘结果与原版 change 事件逐个提交等价；flush 只在存量值真变化时置 `edit_actions_dirty`，`refresh_edit_dirty` 改为「基础字段快照差 ‖ actions 脏」。开关／下拉等离散控件点击即写。行输入在目标载入与每次结构变化后由 `sync_ini_inputs`／`sync_file_inputs` 按数据重建（保证下标平行）；异步对话框回调没有窗口句柄，改置 `pending_*_resync` 标记、由下一次 render 开头重建。
- 保存修复两处（一期遗留，二期动作编辑接通后才暴露）：①新建预设分支原写死 `empty_actions()`——改为取 `edit_loaded` 的 actions（未保存先加的 INI／文件动作不再丢）；②分组分支补第四段：仅表格组时调 `set_group_actions` 写回 actions（原先完全不存）。
- 渲染：两表共用骨架——sticky 头（标题块＋添加行＋删除区）在内容区内固定、表格在其下独立滚动（内容区包装对这两页改为全高不外滚，与原版 `.tab-content` 的 flex 列＋网格内滚一致）；列宽、标签、开关（40×22 自绘）、色块、删除区（2px 边框，GPUI 无 dashed 仍以实线代替）均按 CSS 数值；选中行无底色变化、键名／文件名变 accent 色（`.row--selected` 的实际规则）。添加栏 section 下拉与 key 组合框为流内展开列表；section 型字段（3 个）用点击循环切换（Shift+点击反向）代替下拉。
- 文件选择：`file_dialog.rs` 泛化出 `PickFilter::{Images, Png, AllFiles}`（原 `pick_image_files_native` 保留为 Images 包装），原生对话框仍在后台线程调用；相对路径换算与预览图槽同口径（正斜杠归一后剥皮肤前缀）。文件行缩略图复用 `preview.rs` 解码管线（上限 1024）＋视图侧缓存，音频与不可解码文件显示文件图标。
- 往返测试（`preset_manager.rs` 的 `editor_tests`）：`editor_ini_actions_full_field_set_round_trip`（10 条 INI 条目覆盖 maniaKeys／_cn／_delete／varMode／perColumn 列条目／未知条目字段，断言整表逐字相等且顺序不变）、`editor_file_actions_full_field_set_round_trip`（5 拷贝＋2 删除覆盖 @2x／exact／子目录目标／空目标／未知字段，经 save_preset 与 set_group_actions 双通道往返）。核心测试 **79 passed / 0 failed / 1 ignored**（一期 77＋新增 2）。

#### 已知差异

1. **行内重排以 ↑↓ 按钮代替拖拽**：两表添加行右侧各置一对小按钮，把选中块按 `reorderArray` 语义上下移一格（INI 的 perColumn 成员行在原版不可重排，此处未单独禁——移动成员行会打散组，属已知小差异）；原版的拖拽重排、拖到删除区删行均未实现，删除改为点删除区删选中行（同为无确认，与原版一致）。注：此按钮与第十一节删掉的编辑树 ↑↓ 不是一回事——那是原版没有的控件，这是原版拖拽的本期替代，拖拽本体仍留四期。
2. **多选改值同步（syncField）未实现**：原版在多选时改一行的值会按类型同步到其他已选行；本期离散控件与 flush 都只写本行。行选择本身（删除／重排／组头全选）完整保留。
3. **下拉以近似控件代替**：添加栏 section 下拉与 key 组合框是流内展开列表（原版为浮层，下拉盖住表格）；section 型字段值用点击循环切换（原版为 select 下拉）。功能等价、观感不同。
4. **组头值控件绑定首成员**：原版组头是临时值（不落数据、点填充才写成员）；本期组头控件直接是首成员的控件，「填充」把首成员当前值写给全部成员——最终落盘结果一致。展开状态按 `base@键数`（文件为 seqKey）键控：两个同名组会一起展开／折叠（原版按实例 gid 独立）。
5. **varMode 条目只读**：值框禁用、显示变量解析值、色块描 accent 边（原版色块的变量态样式）；右键切 varMode 与变量选择器留四期。变量解析表在目标载入时由 `list_color_vars` 建（仅 rgb／rgba，tint 变量不出现在 INI 颜色行）。
6. **音频行无波形无试听**：GPUI 无对应音频栈，音频源显示文件图标＋文件名（原版为音乐图标＋波形＋点击试听），功能缺失如实标注。
7. **换源为单行／整组两档**：普通行点缩略图多选替换该行、组头点缩略图整组替换；原版「点已选区内行批量换源全部已选目标」未实现。组头换源在原版是按首帧序号**再生**成员名（只点一张图），本期是直接多选实际帧文件替换——落盘结果等价，操作步数不同。
8. **路径字段选图只取单选结果**：原版路径选择器为单选 PNG，本期对话框为多选版、只取第一张（与原版结果一致）。INI 路径行的皮肤外文件原版不拦截（`convertToSkinIniPath` 只做相对化尝试），本期同样不拦截。
9. 目标路径绝对路径判定的大小写：原版提交时大小写不敏感比较，本期一致；但添加文件时的皮肤内判定原版为大小写敏感前缀、本期与预览槽统一为正斜杠归一后的前缀（大小写仍敏感）——实际路径来自系统对话框，影响可忽略。
10. 帧率弹窗、虚线边框、letter-spacing 等一期已知差异不变；INI／文件表头为 sticky（在内滚容器顶部），原版表头 sticky 于其滚动区，同构。

#### 验证

- `cargo test -p osc-core`：**79 passed / 0 failed / 1 ignored**（新增 2 个二期往返测试，无回归）。
- `cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check -p osc-gpui --all-targets --target x86_64-pc-windows-msvc`（dev）与 `--profile release-fast`：**零错误、零警告**。仍只是类型检查，链接与运行时以真机为准。
- 过程事故记录：中途一次用正则批量改 `set_status` 调用签名的尝试跨行误伤了 9 处无关调用的尾参（`start_sequence_load`、`load_edit_target` 等的 `, cx` 被吞），已用暂存目录的推送版 `main.rs` 逐行 diff 定位并全部修复，终检以上述双 profile 全绿＋核心测试全过为准。教训同 AGENTS.md 的 verify 纪律：批量文本替换后必须 diff 对照基线再编译。

#### 真机验收口径

1. **主线**：新建一个预设，INI 页加一条改键（如 General 的 Name 或 Colours 的某颜色，含一条 Mania perColumn 字段验证展开成组）、文件页加一条拷贝（选皮肤内一张图、填目标路径），保存；回使用模式选中该预设点应用；再进游戏或直接查目标皮肤目录：skin.ini 对应键已改、目标文件已按「目录＋词干＋源后缀」落位。
2. 删除动作：加一条 `_delete` 的 INI 动作应用后，目标 skin.ini 对应键应被删；文件删除动作应用后目标文件应消失。
3. `@2x` 行的 exact 开关可点、非 `@2x` 行开关呈禁用灰态；序图列（如 hit-0/hit-1/hit-2）应折叠成组头、展开后成员齐全，组头填目标路径点「填充」后成员目标一致。
4. 守卫：在 INI／文件页只打字不点别的，切模式应弹未保存三选框（证明 flush 判脏生效）；选不保存后改动应消失。
5. 表格组：给一个表格组加 INI 动作保存，重进编辑应原样读回（验证 set_group_actions 第四段）。

### 十三、二期对照修正（2026-12-09，用户并排截图）

用户并排截图 4 张（GPUI：`image-b89c361b.png` INI 页、`image-45a69472.png` 文件页；原版：`image-0cc014b4.png` INI 页、`image-ca9d8422.png` 文件页），四项差异逐项修正。本节结论**取代**第十二节已知差异第 1、5 条的相应表述。

#### 1. 全编辑器清除 ↑↓（重排等四期拖拽）

- INI 页添加行右侧的 ↑↓、文件页工具行右侧的 ↑↓ 全部删除，连同其实现 `move_ini_selected`／`move_file_selected` 一并移除，不留替代控件；保存行与工具行恢复原版构成。
- 状态写明：**编辑树与两张操作表暂时均无排序手段**，重排随四期拖拽统一落地（原版这些列表本来就是拖拽排序，`op-table.js` 的 `reorderArray` 语义）。`op_edit::reorder_array` 作为拖拽原语保留（加 `#[allow(dead_code)]` 注明，与核心库保留 `reorder_children` 同例）。
- 第十二节已知差异第 1 条（「行内重排以 ↑↓ 按钮代替拖拽」）就此作废——用户裁定与第十一节删编辑树按钮同一原则：原版没有的控件一律不要，哪怕是功能替代。

#### 2. var: 值保真（重点查实）

**现象**：同一行（Colours／SongSelectActiveText）原版截图值框显示 `var:rgb:1`、色块为黑；GPUI 显示 `255,255,255`、色块为白。

**链路查实结论：显示层解析、存储未丢，但 flush 的保护只靠 varMode 标志一环。**

- 显示层：`sync_ini_inputs` 对 varMode 行把变量解析值（`list_color_vars` 建的 `edit_var_values` 表）写进值框——这是解析差异的来源。原版同行显示原始引用串＋黑块：其 `renderValueInput`（ini-editor.js:1597ff）用 `displayColorVal`（解析成功才显示解析值）＋色块 `resolveSync` 失败回落 `0,0,0`；截图时原版同步缓存未解析出该变量，故呈引用串＋黑块。
- flush 层：旧 `flush_inputs`／`flush_inputs_detached` 对 varMode 行整行跳过，存储的 `var:` 串当时**不会**被写回成字面值——但这层保护只依赖 varMode 标志：标志丢失（手工改数据等）时，引用串会落进颜色规范化路径（幸而 `parse_color("var:rgb:1")` 返回 None 才没有真丢）；且 detached 版的 `unwrap_or(raw)` 回落在不可解析时会把原文写进存储，与窗口版「取消回存量值」不一致。

**修法（修到「没编辑就逐字保留」且有测试钉死）**：

- 提交决策下沉核心库新模块 `crates/osc-core/src/color_value.rs`：`parse_color`／`normalize_color` 自 `op_edit.rs` 移入（op_edit 改为 re-export `parse_color` 供色块渲染）；新增纯函数 `color_flush(stored, input, var_mode, rgba) -> ColorFlush::{Keep, Write(String), Reset}`：varMode 行恒 Keep；存储为引用（以核心库 `parse_var_ref` 判定，不依赖标志）且值框文本未动 → Keep，逐字保留；故意改写引用文本 → 按字面值规范化 Write／不可解析 Reset；普通字面行维持原规范化／取消语义。两个 flush 函数统一改走此决策，detached 版的 `unwrap_or(raw)` 不一致随之消除。
- 显示改回存储原串：`sync_ini_inputs` 不再解析，值框恒显示存储串（引用行即 `var:rgb:1`，与原版未解析呈现一致）；色块维持解析色，判定改为「存储串是引用就解析」——未解析回落不透明黑（旧回落 `gpui::rgba(0)` 是全透明，与原版 `0,0,0` 不符，一并纠正）。
- 测试：`color_value::tests` 新增 6 个——varMode 行＋值框为解析值 → Keep（本现象的回归钉）、无标志引用未动 → Keep、改写引用 → Write 字面值、字面行规范化（含 rgba 补 alpha)、不可解析 → Reset、`var:` 串不是颜色。核心测试 **85 passed / 0 failed / 1 ignored**（79＋6）。

第十二节已知差异第 5 条（「varMode 条目只读：显示变量解析值」）的显示部分就此更正为「显示存储原串、色块解析色」；右键切 varMode 与变量选择器仍留四期。

#### 3. 文件页空状态不渲染表头

原版空表只有居中空文案（截图双证）；GPUI 改为 `ops` 非空才渲染 `op_head_row`，空时仅空文案。

#### 4. 按钮样式统一（CSS 坐实）

- 出处：INI 添加/删除＝`btn btn--primary btn--sm`／`btn btn--danger btn--sm`（ini-editor.js:243-244）；文件复制/删除同类（file-copy-editor.js:562-563）；类定义 components.css:39ff（`--primary`：accent 填充＋on-accent＋600)、:59ff（`--danger`：**透明底**＋danger 边框＋danger 字，hover 才 danger-bg)。
- GPUI：文件页 +复制 改 primary 填充、+删除 改 danger——与 INI 页同一 `op_sm_btn` 出口；`op_sm_btn` 的 danger 形态由旧「danger-bg 填充」改回透明底＋1px danger 边框＋danger 字＋hover 时 danger-bg（INI 页删除按钮同受此修正，与原版截图的红描边形态一致）。文件页工具行同时去掉原为 ↑↓ 占位的两个 flex_1 spacer 与 118px 定宽盒，恢复左置自然宽。

#### 验证

- `cargo test -p osc-core`：**85 passed / 0 failed / 1 ignored**。
- `cargo fmt --all` 已跑；Windows 目标（假 MSVC 垫片）`cargo check --workspace --all-targets` dev 与 `--profile release-fast`：**零错误、零警告**（改动源文件 touch 后强制重检，warning 计数 0）。仍只是类型检查，真机是验收关。

#### 真机复核口径

1. INI 页打开含 var 引用的预设：值框应显示 `var:rgb:1` 原串、色块为变量解析色；**不做任何编辑直接保存，重进编辑该行仍是 `var:rgb:1`**（核心验收）。
2. 两页工具行无 ↑↓；文件页 +复制 为强调色填充、+删除 为红描边，INI 页 +删除 同为红描边。
3. 文件页清空全部动作后表头消失、只剩居中空文案；加回一行后表头恢复。

## 拖拽提前落地（2026-12-09，从四期提前）

背景：编辑树与 INI/文件两表的排序在原版只有拖拽一条路；此前用 ↑↓ 按钮顶替被用户三次点名删除（「原版不是没有这东西吗」）。本轮把原版拖拽直接做掉，不再留按钮。

### 调研结论：选 gpui 原生拖拽 API，不用 FlyingPan 的手动系统

- gpui 0.2.2 源码（`~/.cargo/registry/.../gpui-0.2.2/src/elements/div.rs`）：`on_drag(value, constructor)`（499 行，构造器建 Entity 视图跟随光标，移动超 `DRAG_THRESHOLD` 才启动且启动时重置 clicked 状态——拖拽不会误触 on_click）；`on_drop::<T>`（462 行，mouse-up 时按冒泡序由最内层命中且有匹配监听的元素 `active_drag.take()` 并 stop_propagation——行与容器同挂时行优先、空白才落容器，正合「空白落根」）；`on_drag_move::<T>`（282 行，Capture 阶段触发并带元素自身 `bounds` 与事件坐标——祖先先于行触发，容器可先设「根部」暂定、行再覆盖）。gpui-component 0.5.1 的 dock `tab_panel.rs` 正是 on_drag + drag_over + on_drop + on_drag_move 的组合，是已发布验证的用法。
- FlyingPan 的手动鼠标系统（main.rs 的 `handle_global_mouse_move`/`drag_pending`/`drag_ghost`/边缘滚动定时器）是为框选、滑块、启用列涂抹、网格命中等异质手势设计的；本壳是经典列表拖放，用它等于自创第三套。故选原生 API；只借 FlyingPan 的视觉语言做残影 chip（圆点+名字，与其拖拽残影同形态）。

### 原版落点语义映射（逐项对 preset-list.js / op-table.js 源码）

| 原版 | 本实现 |
|---|---|
| 树行三区：上 25% before / 下 25% after / 中 50% 仅分组行 nest（preset-list.js 实际代码；文件头注释写的 40/20/40 不作数） | `drag::zone_of(rel_y, height, is_group_row)` 纯函数，同阈值 |
| 组拖到自身/后代：dragover 不给落点、drop 再查 `isDescendantOfGroup` 跳过 | plan 层 no-op（steps 为空） |
| 跨父落行：先 move 再 reorder（注释明言 reorderChildren 只能排已有子项、防双份） | `DragStep::MovePreset/MoveGroup` 后接 `ReorderAt` |
| 空白区 drop：move 到 root 后 reorder 为「其余 + 拖拽项置末」 | `TreeTarget::RootBlank` → Move + `RootAppend` |
| 删除区 drop 直删无确认 | 本任务口径：与一期按钮一致——预设弹确认框、分组递归直删并报计数 |
| 拍平确认：拖入表格作用域且（行是表格内普通行 / 组带嵌套子组）时弹 `flattenConfirm` | `DropOutcome.confirm_flatten` → `Modal::ConfirmFlatten`，确认后执行 `FlattenSubgroups`/`HoistGroup` 步骤链 |
| 表格行 payload = 当前选区（拖未选行先选中该行）；组成员行不可拖、不可作落点；组头拖整组 | 行渲染时定 payload：行完全选中→选区排序索引，否则该行 members；成员行不挂 on_drag/on_drop |
| 表落点：上半 before anchor、下半 after 末成员；anchor ∈ payload 则 no-op；`reorderArray` 语义 | `drag::plan_op_reorder` + 既有 `op_edit::reorder_array` |
| 表删除区 drop 直删 payload | 区上 on_drop → 以 payload 索引调既有删除路径 |
| 自动滚动：树 listEl dragover 内 50px 边区、速度 max(2,(50-relY)*0.05) 每事件步进；表 60px 边区 ±10px/事件 | 容器级 on_drag_move 同公式驱动 `edit_scroll`（UniformListScrollHandle）/ `ini_scroll`、`file_scroll`（ScrollHandle），offset 钳制 |
| 视觉：源行 opacity .3；落点线 2px accent 跨行宽；nest = accent-bg 填充 + 1px dashed accent-dim 边框 | 源行 opacity 0.3（`tree_dragging` 状态）；落点线 = 根视图上的绝对定位覆盖层（窗口坐标取自行 bounds，与原版 fixed 覆盖层同理）；nest = accent-bg + accent-dim 实线边框（GPUI 无 dashed） |
| 输入框内禁止 dragstart（保文本选区） | 表容器 on_drag_move 守卫：焦点行 ∈ payload 时 `stop_active_drag` 取消 |
| Esc 取消 | gpui 无内建取消：根 key handler 在有活动拖拽时先 `stop_active_drag` 并清全部 hint，不改数据 |

数据变更全部经 osc-core 既有接口（`move_preset`/`move_group`/`reorder_children`/`flatten_group_subgroups`/`remove_group`/`delete_presets`/`delete_group_recursive`）；落点计算在 `apps/osc-gpui/src/drag.rs` 的纯函数 `plan_tree_drop`/`plan_op_reorder`/`zone_of` 里，与执行器分离。

### 验证

- `drag.rs` 单元测试 11 个全过（zone 三区、nest/换序/跨父/落根、拍平确认两分支、组入自身子树 no-op、op 落点位置）。注：osc-gpui 在本机宿主目标编不过（传递依赖 xattr 与本机 libc 不合，属既有环境问题），测试经 /tmp 临时壳只挂 drag.rs + osc-core 路径依赖执行；osc-core 本体测试 85 passed / 0 failed / 1 ignored 不回归。
- Windows check（假 MSVC 垫片，dev 与 release-fast 两 profile，--workspace --all-targets）：零错误零警告。`cargo fmt --all` 已跑。

### 已知差异（如实列）

1. 残影是 chip（圆点+名字）而非原版的行克隆快照。
2. 编辑树无多选，树拖拽只有单行 payload（原版树本身也是单行拖拽，无差异；多选 payload 只存在于两表，已实现）。
3. 原版组行 line 落点有一处守卫漏洞（拖组悬停在自身子行上半区时 dragover 给 before 线、drop 才发现非法跳过）；本实现 plan 层直接 no-op，视觉上仍显示落点线——行为等价、少一次无效 drop。
4. 两表删除区 dragover 高亮未做（原版有 opacity/danger-bg 变化）；树的删除区已做同款高亮。
5. 输入焦点守卫是「拖拽开始后的第一次 drag_move 才取消」，原版是 dragstart 即拦截；效果同为拖不动、文本选区不受影响，但残影会闪现一帧。
6. 落点线覆盖层定位假设根视图原点为窗口 (0,0)（本壳根视图 size_full，成立）。

### 真机验收口径

1. 拖预设在同组内换序、拖到另一组行上嵌套、拖到组间线落点跨组、拖到列表空白落根置末——每次松手后顺序/归属与落点线指示一致，保存后重进编辑不回滚。
2. 拖预设/分组到侧栏底部红色删除区：预设弹确认框、分组直接递归删除并在状态行报计数。
3. 把带子组的分组拖进表格组：弹拍平确认；确认后子组内容被提升、取消则毫无变化。把普通行拖进表格行同理。
4. INI/文件表：拖单行换序、Ctrl/Shift 多选后拖整块换序、拖组头整组移动、拖到工具行删除区删除；成员行拖不动。
5. 拖拽中按 Esc：残影与落点线消失，数据无任何变化。
6. 拖到列表上/下边缘停住：列表自动滚动，滚速随深入边区增大（树）/恒速（表）。

### 修复：预设拖拽排序（2026-12-09，用户真机反馈「拖拽预设排序没做」）

#### 根因（定罪，上一节的接线假设错误）

上一节声称的接法建立在错误假设上：「容器的 drag_move 在 capture 阶段先跑、行随后覆盖落点 hint」。查 gpui 0.2.2 源码坐实：`Interactivity::on_drag_move`（elements/div.rs:287–303）的监听闭包只判断 `phase == Capture && active_drag 类型匹配`，**没有任何 hitbox/hover 过滤**——拖拽进行中，每一次鼠标移动都会按绘制（注册）顺序触发**所有**注册过该类型的 drag_move 监听。原实现给树容器、每一行、删除区、两张表的容器与每一行都挂了无条件写 hint 的监听，于是共享 hint 永远被**最后绘制的领取者**覆写：

- **编辑树**：侧栏绘制顺序为容器（写 Root）→ 各行（写 Row{自身}）→ 底部删除区（写 DeleteZone，绘制最晚）。故整个拖拽过程 `tree_drop` 恒为 DeleteZone。落点时行上的 `on_drop` 确实触发（drop 派发有 is_hovered 检查），但因 hint 不是指向该行的 Row 而被 `t == drag_ref` 守卫静默丢弃；空白落根同理被行的 drop 监听先行 take 掉。净效果：预设与分组的换序/嵌套在真机全部无效，只有把行直接拖到删除区上（hint 恰好一致）能删。用户实测「预设排序没做」属实，分组拖拽同样中招（只是用户先试了预设）。
- **INI/文件表**：同一缺陷——最后绘制的行恒赢 `ini_drop`/`file_drop`，落点行的 `a == anchor` 检查不成立，重排从不执行。

原 11 个 drag.rs 测试只覆盖纯计划函数（zone_of / plan_tree_drop / plan_op_reorder，手搭 hint 输入），接线层从未被测到，这是本缺陷漏网的原因。

#### 修法

所有写 hint 的 drag_move 监听加「指针须在本元素 bounds 内」守卫（纯函数 `drag::pointer_inside`，drag.rs，注释中写明机制与出处）：树行、树删除区、树容器、INI 容器（仅自动滚动段；聚焦输入框的 stop_active_drag 检查保持全局）、INI 行、文件容器、文件行，共 7 处。守卫后领取顺序恢复设计意图：容器先领 Root、指针下的行随后覆盖、删除区与树在几何上互斥。drop 侧与计划层未动。

#### 测试证据

- drag.rs 新增 3 个测试：`preset_before_preset_same_parent`、`preset_after_preset_same_parent`（预设→预设同父换序的计划与最终序，此前覆盖缺口：原有预设目标用例只有跨父与嵌套）、`pointer_inside_claim_guard`（守卫的内外/边界）。经 /tmp 临时壳挂 drag.rs+osc-core 运行：**14 passed / 0 failed**（原 11 不回归）。
- `cargo test -p osc-core`：**85 passed / 0 failed / 1 ignored**，不回归。
- Windows 目标 cargo check（假 MSVC 垫片）：dev 与 release-fast 均**零错误、零警告**；`cargo fmt --all` 已跑。

#### 真机复核口径（在原验收口径基础上重点看）

1. 预设拖到另一预设上/下半：出现落点线，松手后换序（此前完全无效）。
2. 预设拖到分组中段：分组高亮（nest），松手后进组；拖到分组上/下 25% 为该组前后插入。
3. 拖拽全程删除区不应常亮——只有指针真正进入删除区时才变亮。
4. INI/文件表拖行换序应生效（同一根因顺带修复）。

### 三期：染色＋图层（2026-12-10，用户点名补未还原的操作内容）

原版「染色」与「图层」两页自编辑模式一期起是只读摘要，本期补成完整可编辑，与一二期同一提交模型：行输入在保存/结构操作/脏守卫判定前统一 flush 并套原版规范化、离散控件点击即写（先 flush 再落笔）、脏标记快照＋动作布尔、四段式保存通道（save_preset / set_group_actions 等）不变。

#### 原版盘点（出处均为原版代码，非截图推测）

**染色（tint-editor.js 2702 行 / gl-preview.js / utils/tint-pipeline.js）**

- 条目字段：`source, destination, exact, tintEnabled, color, mode, hueShift, satShift, lightShift, varMode?, cropEnabled, cropA, cropB, cropC, cropD, cropTile, cropTileDir, darkenD, darkenOpacity`。`darkenEnabled` 是派生量不存储（变暗生效条件 = cropEnabled 且 darkenOpacity>0；darkenD 只控偏移）；`defaultOp` 缺省：color 白、mode `replace`、cropC 32768、cropTileDir `down`、余皆 0/false。
- 15 种模式与 osc-core `apply_tint_stage1` 一一对应；下拉分组顺序 MODE_GROUPS：[replace] [darken, multiply] [lighten, screen] [overlay, soft-light, hard-light] [difference, exclusion] [hue, saturation, color, luminosity, hue-shift]。颜色的 alpha 是混合强度而非输出不透明度，源 alpha 保留，a==0 像素跳过。hue-shift 的偏移走 HSL（色相 /360 环绕、饱和/明度 /100 钳制）。
- 后端三段式（以 osc-core 为准）：Stage1 染色 → Stage2 裁剪（源分 TOP 1:1 置顶 / MIDDLE 拉伸或平铺 / BOTTOM 1:1 锚底，输出高 cropC、顶部留白 cropB）→ Stage3 变暗（ghost 原位半透 + opaque 上移 darkenD 行 over 合成）。`normalizeOp` 在数字提交时钳制：仅 cropEnabled 时；cropA 先受源高约束、再受输出高约束，cropD 随后，cropC 不得小于 cropA；cropB/darken 数字不钳（可溢出画布）。
- 阶段语义：关阶段只掉 Enabled 标志，参数保留在内存供重开恢复；阶段头点击切换。stage 改动作用于全部编辑目标（选区，空集回退锚行）；整组选中时原版走组头临时参数＋Fill 落成员——GPUI 沿二期定例：组头呈现首成员，Fill 把首成员参数（除 source）写入全员。
- 列表三列（文件/目标路径/精确查找），序图列折叠规则与文件表同（同 base、同 style、序号严格 +1、≥2 成组）；exact 仅 @2x 源可用，禁用时数据值保留；缩略图点击换源（组头整组替换）；添加图片走系统对话框（PNG/JPG 多选、起始皮肤根、只收皮肤内文件）。
- var 模式：右键色块切换 varMode；进入即绑第一个 tint 变量并快照其 mode/三偏移，color 存 `var:tint:名`；退出时若 color 仍是引用则重置为白/`multiply`/偏移清零。varMode 时模式下拉禁用（模式归变量所有）。GPUI 以显式变量按钮＋绑定列表代替右键（见已知差异）。

**图层（layer-editor.js 1399 行 / preset-editor.js 序列化段）**

- 栈条目：`{destination, canvasMode: 'bottom'|'max', layers: [...]}`，layers[0] 为最上层。层字段：`source, exact, blendMode, opacity(0..100), offsetX, offsetY` ＋每层 Stage-1 染色全套（无 crop/darken）。缺省：blendMode `normal`、opacity 100、mode `replace`。层染色模式用染色全表（含 replace、hue-shift）；历史误存的层染色 mode=`normal` 在原版 normalize 时映射为 `replace`。BLEND_MODES 分组与染色同系但无 replace/hue-shift、多 `normal` 与 `luminosity`（共 14 种）。
- 外层列表三列：合成（最底层缩略图＋文件名＋层数 `(N)`，0 层显示 `-` 无计数）/ 目标路径 / 画布尺寸开关（on=max）。dest 提交规范化与文件/染色表同口径。
- 详情：添加图层（对话框 PNG/JPG 多选、起始皮肤根、只收皮肤内；所选文件逐个 `unshift` 到栈首，最终顺序与选择顺序相反——原版如此，本期照做）＋视图切换（普通/染色，全局布尔、切栈重置）；子列表 max-height 300px 内滚；普通视图列＝文件/叠加模式（下拉前有 28×28 的 ☰ 属性按钮）/精确查找，染色视图列＝文件/着色（色块＋模式下拉）。**单行右键切换的是该层 tintEnabled，不是视图**（PREP2 早期盘点「右键切换单行普通/染色视图」的说法与代码不符，以此为准更正）；tint 开启的层左缘有 2px accent 竖条。
- 属性浮层（☰）：9 宫格对齐＋offsetX/offsetY/opacity 数字输入。9 宫格只写 offset：h = 含 left→0、含 right→画布宽−层宽、否则居中；v 同理；结果保留 2 位小数。画布尺寸：max 取各层自然尺寸逐轴最大；bottom 取最底层尺寸（读不到图的层按 1×1）。数字提交 round 到 2 位小数，opacity 钳 0..100，offset 不钳。
- 合成预览（原版 canvas2D）：逐层 bottom→top 以 globalAlpha＋globalCompositeOperation 绘制，`luminosity→lightness` 是与后端数学不一致的原版近似。**GPUI 不复制该近似**：预览直接调后端合成（见下），预览==应用结果。
- 后端合成（osc-core `apply_layers`，基准实现）：每层先 Stage-1 染色预处理；画布 bottom=最底层（数组末位中可解析者）尺寸、max=逐轴最大；自底向上逐像素 `blend_rgb`（强度=opacity×像素 alpha）后 over 合成；dest 为空＝就地覆盖底层源文件。

**保存序列化差异（如实记录）**：原版 doSave 对 fileTints/fileLayers 走白名单重建（未启用阶段的参数不落盘；该白名单甚至漏了 tint 的 `exact`，而 getSelectedActions 包含它，疑为原版遗漏）。GPUI 自一期起的定例是全量 blob 保真：编辑器以载入的完整 JSON 为真值、整表写回，未知字段与未启用阶段参数一律保留。本期沿用定例，不按 JS 白名单重建——tint 的 exact 在 GPUI 侧可编辑且保真。此差异为有意保留（防一期修过的数据丢失类问题回归）。

#### 实现

**osc-core（新增公开面，全部复用既有基准数学，无第二套实现）**

- `tint_op_from_value(&Value) -> TintOp`：按 normalizeTint 缺省规则从条目构造 TintOp；apply 的两处内联构造（预设染色循环、图层染色预处理）改走此函数，消除三份字段表漂移。
- `process_tint_image(RgbaImage, &TintOp) -> RgbaImage`：自 `apply_tint` 抽出「解码后→编码前」的完整三段式变换，apply 改为 open→process→write。GPUI 预览调它，渲染结果即应用将写出的像素（原版 WebGL 预览的 f32/双线性等近似差自此不存在）。
- `compose_layer_stack` 自 `apply_layers` 抽出（resolve＋每层染色＋画布＋合成循环），apply 改为 compose→dest 路径→写图；新增 `render_layer_stack` 转调 compose 供预览。
- `resolve_preview_source`：预览用源解析（@2x 回退与 apply 同规则，含大小写校验）。

**GPUI（apps/osc-gpui）**

- 状态与一二期同构：`tint_inputs/tint_sel/tint_anchor/tint_expanded`、`layer_inputs/layer_sel/layer_anchor/layer_inner_sel/layer_inner_anchor`、三组滚动句柄与三组 drop hint、异步回填标志 `pending_tint_resync`。stage 面板输入组 `TintStageInputs`（颜色＋6 个裁剪/变暗数字＋3 个 hue-shift 数字）镜像锚行，由根 render 在锚行变化时重建（`tint_stage_for` 追踪）；图层染色视图的颜色框 `layer_tint_inputs` 镜像当前栈（`layer_tint_for` 追踪）。
- flush：`flush_inputs`/`flush_inputs_detached` 末尾统一调 `flush_tint_layer`——两页 dest 走与文件表同一 `normalize_dest`（detached 版走 appendSrcExt 内联，同文件表先例）；stage 提交规则：**框内文本与锚行存储值相同＝未编辑，不触碰任何目标**（防仅切换选区就把锚行参数覆写到其他目标）；改过的框才扇出到全部目标，颜色逐目标走核心库 `color_flush` 决策（varMode 行恒 Keep、未动引用逐字保留，与二期定案同通道）；最后对每条 tint 跑 `normalize_tint_entry`（op_edit 中 `normalizeOp` 的逐行移植，源高经 `resolve_preview_source`＋`image_dimensions` 取得）。
- 行点击先 flush 再改选区（stage 待提交文本归属被离开的行，与原版 blur 提交语义一致）；进入染色/图层标签时 selectFirstIfNone（原版语义）并调度预览。
- 拖拽：新增 `TintDrag`/`LayerDrag`/`LayerRowDrag` 三个同构 payload，全部 drag_move 监听带 `drag::pointer_inside` 守卫（2026-12-09 定罪的接线纪律）；两表与子列表均支持拖拽重排（计划函数 `plan_op_reorder`＋`reorder_array`，子列表用真实数组下标）与拖到删除区删除；容器 drag_move 做焦点行 stop_active_drag 守卫＋60px/±10px 边缘自动滚动，与两表完全同构。层序调整只走拖拽，无按钮。
- 图层属性浮层用根级 `Modal::LayerProps`（9 宫格点击即按自然尺寸计算并写 offset、回填输入框；确认时 opacity/offset 按原版 round2＋钳制提交）。
- var 绑定：变量快照经 `refresh_edit_var_values` 一并载入（`edit_tint_vars` 全量）；绑定写 `var:tint:名`＋varMode＋变量 mode/偏移快照；解绑重置按页区分（染色页 `multiply`、图层 `replace`，与原版两处代码分别一致）。预览经 `effective_tint_entry` 以变量当前值解析引用，所见即变量现值。

#### CPU 预览性能口径与降采样策略

- 管线：解码 → thumbnail 到上限 → 按高度比缩放 TintOp 的像素参数（crop/darken 均为源像素坐标）→ `process_tint_image` → BGRA 互换包 RenderImage。图层：`render_layer_stack` 全尺寸合成后 thumbnail 到 1024（合成数学与尺寸无关，无需参数缩放）。
- 两段式（审计预案落地）：参数编辑后先出长边 512 的快速帧，停顿 300ms 后自动补长边 1024 的全质量帧；序号守卫丢弃过期任务，快速连改只保留最后一轮。原版这些参数全是数字输入＋滚轮步进（无滑杆拖动），故「跟手帧＋松手帧」以「编辑即出低清、停顿补高清」实现，交互语义等价。
- 性能基线沿用审计粗测（虚拟机 release、约 1.5 vCPU，偏悲观）：1024 预览 hue-shift 约 73ms、multiply 约 11ms；512 档约再降 4 倍。真机（用户机器）预期显著更快；纹理上传开销仍未单独测，以真机验收为准。

#### 测试与验证

- `cargo test -p osc-core`：**91 passed / 0 failed / 1 ignored**（基线 85 不回归）。新增 6 个：`tint_op_from_value_defaults_and_fields`、`process_tint_image_crop_geometry`（裁剪 tail/blank/拉伸行映射逐行断言）、`process_tint_image_darken_ghost`（ghost alpha 与 over 合成逐像素断言）、`layer_stack_render_and_source_resolution`（@2x 回退/exact 拒绝/合成像素/全缺失报错；断言值按后端 blend 先 lerp 再 over 的既有语义，非朴素 over——预览对齐应用而非教科书公式）、`editor_tint_actions_full_field_set_round_trip`、`editor_layer_actions_full_field_set_round_trip`（完整字段集＋未知字段，经 save_preset 与 set_group_actions 双通道往返逐值相等）。
- Windows 目标 cargo check（假 MSVC 垫片）：dev 与 release-fast 均**零错误、零警告**；`cargo fmt --all` 已跑。
- 注意：check 只证类型层，真机 `Run-GPUI.bat` 仍是最终验收关。

#### 已知差异

1. varMode 切换与图层单行 tint 视图切换在原版是右键手势；GPUI 统一改为显式控件（染色页变量按钮＋绑定列表、图层染色视图每行显式开关、色块点击打开绑定列表）。功能等价，手势不同。
2. 原版 stage 整组编辑走组头临时参数（改动先存临时值、Fill 才落成员，组头显示模板而非成员值）；GPUI 沿二期定例组头绑定首成员＋Fill 写全员，stage 面板恒显示锚行（首成员）值。单行与多选编辑无此差异。
3. 染色页模式选择用流内分组列表（带原版分隔线分组）；图层行内模式（混合/染色）用点击循环＋Shift 反向循环（沿二期 Section 值先例），无下拉列表。
4. 原版染色预览有平移/缩放视图器与超高（>2000）视口虚拟化、裁剪引导线；GPUI 为 Contain 静态展示，无视图变换与引导线。图层预览同理无 ImageViewer 平移缩放。
5. 保存保真口径与原版白名单不同（见上「保存序列化差异」）：GPUI 保留未启用阶段参数与未知字段，原版会丢弃；tint exact 原版保存白名单遗漏、GPUI 保留。
6. 颜色选择无系统取色器/吸管：颜色以文本框输入（与二期 INI 颜色行同口径），色块仅展示解析色。
7. 数字输入无滚轮步进（原版 stage 数字框支持滚轮±1、Shift ±10）；提交时机为 flush 点（保存/切行/切标签/离散操作前），原版为 change（失焦）事件，语义等价。
8. 图层多选栈时右侧详情按原版显示 multiSelectHint、预览区同文案；批量跨栈属性同步原版亦无（其多选仅用于批量删除），未发明。

#### 真机验收口径

1. 染色页：选一条预设，添加图片（皮肤外文件应被警告跳过），开着色段选 multiply 改颜色，预览即时变化（先低清后高清补帧）；切 hue-shift 调三偏移，预览色相随之转。保存后回使用模式应用该预设，打开目标皮肤文件核对应被真实染色（预览==文件）。
2. 裁剪段：开拉伸段设 cropA/cropC，预览构图变化与应用后文件一致；开平铺切 up/down、设 darkenOpacity，预览出现变暗拖影。
3. var 绑定：对含 tint 变量的皮肤，绑定变量后条目显示 `var:tint:名`；不编辑直接保存，重进仍是引用原串（不被解析值覆写）；到颜色变量处改变量值（四期前可用原版或手改 .osp 外手段），重开预览应随变量现值变化。
4. 图层页：新建栈，添加 2–3 张图层（注意顺序与选择相反），拖拽换序，改混合模式/不透明度，预览合成随之变；☰ 浮层点 9 宫格右下，层跳到画布右下角；canvas 开关切 max 后画布变大。保存→应用→目标文件与预览一致。
5. 两页各拖一行到删除区删除、拖行换序，保存后重进顺序不回滚；含未知字段的旧预设（如二期建的）反复保存后字段不丢。

---

## 修复：高亮/颜色面板/Esc 优先级（2026-12-10，用户真机三连报）

### 1. 背景选中高亮没做

- **根因**：一二三期所有操作行（INI/文件/染色/图层栈/图层子行）只把名称文字染成 accent 色，行背景从未画——`.hover(bg_hover)` 是唯一背景。原版 op-table 的选区类 `.row--selected`（op-table.js 统一赋予五类行）对应 components.css:1568 `.row--selected { background: var(--accent-bg) !important }`，且 :2482 选中行 hover 时 cell 用 `--accent-bg-hover`（hsl(hue,15%,18%)，variables.css:42）保住色调而非被灰 hover 冲掉；名称变 accent 只是其 :1577 的附带规则，我们此前只抄了附带规则。
- **修法**：新增调色板 `accent_bg_hover(hue)`；五处行统一补 `.when(selected, bg(accent_bg))`＋hover 条件色（选中→accent-bg-hover、未选→bg-hover）。附带补齐同类列表标记：染色模式列表当前项按 `.dd-menu__item.is-selected`（components.css:209，accent＋600 字重）补 SEMIBOLD；染色/图层变量列表当前绑定项按 `.cvm__row--selected`（:2982，accent-bg-strong，hover 保持）补背景＋accent 字；INI 分组下拉当前 section 同 dd 规则标记。阶段头选中态（一期已有 accent 底边＋accent 字）与原版 `.stage--active .stage__toggle`（:2423）一致，未动。

### 2. 颜色面板点击无效

- **根因**：二三期定例「色块仅展示解析色」（三期已知差异 6），染色段与 INI 的色块**根本没挂 on_click**，图层色块的点击被接去开 var 列表（与原版相反）。原版行为（tint-editor.js:2433、layer-editor.js:690、ini-editor.js:867）：色块点击 `ColorPicker.attach` 打开取色浮层——普通模式 rgba 取色器（染色/图层 alpha 按百分比、INI 按 0..255）、hue-shift 模式打开 PS 式 Adjust 面板（H/S/L 偏移＋不透明度，color-picker.js:538）、var 模式打开变量管理器；onChange 实时落值＋实时预览，onClose 补全质量预览。gpui-component 0.5.1 自带 ColorPicker 只有色板＋hex、无 alpha 与 SV/色相条，不等价，未采用。
- **修法**：新模块 `color_pop.rs`（状态＋全部颜色数学，逐行对 color-picker.js 的 hsvToRgb/rgbToHsv 与 tint-pipeline.js 的 rgb2hsl/hsl2rgb/shiftRgb）；main.rs 根级浮层渲染（backdrop 外点关闭、右下锚定）：SV 方块（双层渐变）＋色相条＋alpha 条＋HSB/RGB 双模式分量滑杆＋hex 输入（Enter 落值）＋38 色预设板；hue-shift 时为 Adjust 变体（四滑杆＋前后光谱条）。三处色块接线：染色段（关段不响应、var 模式转开既有 var 列表）、图层（var 模式保留开 var 列表、否则开面板）、INI（var 引用行保持只读呈现）。落值走既有通道：patch_tint_targets / patch_layer / write_ini_value，实时预览与关闭补帧沿原版 onChange/onClose 语义；打开态色块 accent 描边对应原版 `.cp-trigger--open`。
- **差异**：无 Lab 模式分量滑杆、无用户自定义色板/加色按钮、无吸管；面板位置固定右下而非锚定色块旁；alpha 条以灰底渐变代替棋盘格。

### 3. Esc 退位优先级无效

- **根因**：旧实现是三段散装逻辑且层级缺失/错位——(a) 浮层（模式/var/分组等流内列表）**完全不在链上**，列表开着按 Esc 会直接清编辑目标；(b) 编辑模式 Esc 只认名称/描述/预览三个框的聚焦，其余输入框聚焦时 Esc 会穿透去清选区，而那三个框聚焦时又只是「返回不管」，输入从不失焦（gpui-component 的 Input 对 Escape 只 propagate、不自失焦，已查 state.rs:1179）；(c) 编辑模式缺原版中间层：app.js:2472 的链是「cp 浮层开着不清选区 → 当前标签编辑器选区（ini/file/tint/layer 的 hasSelection）→ 激活绑定选区 → 预设选区（脏守卫）」，我们直接从输入跳到编辑目标。
- **修法**：`handle_key_down` 把 Escape 截给单一有序链 `handle_escape`，每层消费即返回：① 颜色面板 → 流内列表（模式/var/section/key/图层 var）→ 弹窗；② 取消拖拽（补齐 tint/layer/layer_inner 三个此前漏清的 drop hint）；③ 输入失焦（新增 `any_input_focused` 全量扫描各标签输入＋阶段输入，聚焦回根 focus_handle）；④ 模式级——编辑模式先清当前标签的操作表选区（图层页先子列表后栈列表），再走原有的编辑目标脏守卫；使用模式保持原有「清预设选区 → 退皮肤」两层。非 Esc 的弹窗 Enter 确认逻辑不变。

### 验证

- `cargo test -p osc-core`：**91 passed / 0 failed / 1 ignored**，不回归。
- `color_pop.rs` 单元测试 3/3（HSV 往返、HSL 偏移光谱、hex 解析）：经临时壳以桩类型挂载执行（宿主直接编 osc-gpui 仍受 xattr/libc 既有环境问题所限，与 drag.rs 测试同法）。
- Windows 目标 cargo check（假 MSVC 垫片）：dev＋release-fast **零错误、零警告**；`cargo fmt --all -- --check` 通过。

### 真机复核口径

1. 五类行逐个点选：行底应有淡 accent 色，hover 时变深 accent 而非灰。
2. 染色段点色块：面板弹出，拖 SV 方块/色相条颜色实时变、预览跟随；hue-shift 模式点色块应是四滑杆 Adjust 面板；图层与 INI 色块同样可开（INI 的 A 是 0..255、染色是百分比）。
3. Esc 阶梯：开模式列表按 Esc 只关列表；选了染色行按 Esc 只清行选区、再按才退编辑目标；聚焦任意输入框按 Esc 先失焦、不清选区；拖拽中 Esc 取消且数据不变。
