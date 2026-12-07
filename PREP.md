# osu-skin-configurator GPUI 重构 · 第一阶段准备报告（PREP）

- 日期：2026-12-07
- 依据：`GPUI-AUDIT.md`（B2/B4/B5）、`STATUS-2026-12-07.md`
- 源码基准：`~/workspace/projects/osu-cleanup-src`（远端 main 头 `bbbb56b`，182 文件，含颜色变量系统）
- 工作目录：`~/workspace/projects/osu-gpui-prep/`（core crate 在 `core/`）
- 环境：Linux x86_64，Rust/cargo 1.90.0，本机 4 核可见、实际 CPU 配额约 1.5 vCPU（受限虚拟机，性能数字偏悲观，见 §3）
- 本阶段未构建 GPUI、未向 GitHub 推任何东西、未改动现有仓库。

**一句话结论：核心库抽取完成，58 个搬入测试全绿（57 通过 + 1 个原有 ignored）；染色 CPU 管线在普通混合模式下够用，但 HSL 类模式在当前实现下达不到 60fps 拖动预算，需要降采样档位/数学优化，且必须在用户 Windows 真机复测后才能定参数。**

---

## 1. 核心库抽取（osc-core）

### 1.1 crate 结构

```
core/
├── Cargo.toml            # osc-core 1.2.0, edition 2021（版本对齐 app 的 1.2.0）
├── Cargo.lock            # 本次构建生成
├── build.rs              # 只生成 seq_nohyphen.rs（手写解析，无 build 依赖）
├── locales.json          # 复制自 src-tauri/shared/locales.json（i18n 运行时解析）
├── seq-nohyphen.json     # 复制自 src-tauri/shared/seq-nohyphen.json（build.rs 输入）
├── src/
│   ├── lib.rs            # 模块声明 + 数据格式承诺（config.osp / config.json 字节兼容）
│   ├── preset_manager.rs # 逐字节原样
│   ├── preset_applier.rs # 原样 + 一处可见性放宽（见 1.2）
│   ├── ini_reader.rs     # 逐字节原样
│   ├── skin_scanner.rs   # 原样 + 新增 resolve_skin_path（见 1.2）
│   ├── osu_path.rs       # 逐字节原样
│   ├── config_store.rs   # 签名改造：AppHandle → &Path（见 1.3）
│   └── i18n.rs           # 注册表加载改造：build.rs 生成常量 → include_str! 运行时解析（见 1.4）
├── tests/fixtures/tint-blend-golden.json   # 复制自 src-tauri/tests/fixtures/（blend_drift_tests 用相对路径 include_str! 引用，必须同布局）
└── examples/tint_bench.rs                  # §3 的性能原型
```

依赖（与原 Cargo.toml 同版本约束，只保留搬入模块实际用到的）：serde(derive)、serde_json、indexmap(serde)、rusqlite 0.32(bundled)、base64 0.22、image 0.25(png+jpeg, default-features=false)、rayon、sys-locale 0.3；dev-dependency tempfile 3。实际解析版本：image 0.25.10、rusqlite 0.32.1 等（patch 版本比 v1.2.0 的 lock 略新，行为由 golden 测试守住，见 §5）。

逐字节验证（diff 对源文件）：`preset_manager.rs`、`ini_reader.rs`、`osu_path.rs` 与源文件 **0 行差异**。

### 1.2 preset_applier.rs 的唯一改动：预览 API 可见性放宽

diff 全量核对后，非注释改动只有三处，且都是可见性：

1. `struct TintOp` → `pub struct TintOp`，全部字段加 `pub`；
2. `fn apply_tint_stage1` → `pub fn apply_tint_stage1`；
3. seq-nohyphen 的注释改为指向 crate 根目录的新位置；函数上方加了一段注释说明放宽理由。

理由：`apply_tint_stage1(&mut RgbaImage, &TintOp)` 本来就是原地作用于图像缓冲的纯像素函数（不是为落盘设计的，落盘在 `apply_tint` 里），正是 GPUI 预览要调的 API。数学一行未动，blend_drift 的 golden 测试照常守着它。

### 1.3 skin_scanner.rs 新增 resolve_skin_path

lib.rs 的非平凡 helper `skin_path_from_name`（见 §2 第 1 条）被搬进来了：去掉它的 config_store 查配置部分，改为参数传入 `osu_path: &str`，返回真实磁盘大小写的皮肤绝对路径 `String`（原签名返回 Result 是因为要先从配置取 osu_path，此处不再需要错误通道）。逻辑（遍历 Skins 目录、大小写不敏感匹配名、取目录项真实大小写、读不到时回退拼接路径）逐行一致。

### 1.4 config_store 签名改造清单

原文件靠 `tauri::AppHandle` + Tauri path API 取目录。改造后（结构体 `Config` 与 JSON 格式、默认值、迁移步骤全部不变）：

| 原签名 | 新签名 | 说明 |
|---|---|---|
| `fn config_path(app: &AppHandle) -> Option<PathBuf>` | `fn config_path(config_dir: &Path) -> PathBuf` | 内部函数。原来返回 Option 是因为 Tauri 解析目录可能失败；目录改由调用方传入后失败源消失。仍保留每次调用 `create_dir_all(dir)` 的副作用（原 load 也会建目录） |
| `pub fn load(app: &AppHandle) -> Config` | `pub fn load(config_dir: &Path) -> Config` | 读 `config_dir/config.json`，缺失/损坏回退 `Config::default()`，行为不变 |
| `pub fn save(app: &AppHandle, cfg: &Config)` | `pub fn save(config_dir: &Path, cfg: &Config)` | pretty JSON 写回，行为不变 |
| `pub fn migrate_to_data_dir(app: &AppHandle)` | `pub fn migrate_to_data_dir(new_dir: &Path, old_dir: &Path)` | 原内部用 `app_local_data_dir()` 作新目录、`app_config_dir()` 作旧目录，现两个目录都由壳传入。步骤不变：新文件存在即 no-op；旧文件存在则 rename（失败回退 copy+delete）；最后 best-effort `remove_dir(old_dir)` |

调用方注意：壳必须传与 Tauri 相同的目录（Windows 上即 `%LOCALAPPDATA%\com.citrusis.osu-skin-configurator` 与 `%APPDATA%\com.citrusis.osu-skin-configurator`，identifier 见 tauri.conf.json），否则找不到现有的 config.json。见 §5。

### 1.5 i18n 改造

原模块靠 build.rs 从 shared/locales.json 生成 `LOCALE_TAGS / LOCALE_FALLBACK / LOCALE_DETECT` 三个常量再 `include!`。核心库版按任务要求改为：

- `locales.json` 复制到 crate 根目录，`const LOCALES_JSON: &str = include_str!("../locales.json")`；
- 首次使用时 serde_json 解析进 `OnceLock` 并 `Box::leak` 成 `&'static [LocaleEntry]`，从而 tag 仍以 `&'static str` 形式发放，`ACTIVE: Mutex<Option<&'static str>>` 等原有静态结构不变；
- 常量改为访问函数：`locale_tags() -> &'static [&'static str]`、`locale_fallback() -> &'static str`；detect 规则直接遍历注册表条目的 prefixes。解析时断言恰好一个 fallback 条目（原 build.rs 的校验等价保留）；
- `init() / set_locale() / current() / t()` 的签名与回退链（active → fallback → 原样返回 key）不变；`row!` 逐语言字符串表逐字节未动。

**seq-nohyphen 的处理（与任务预设不同，有证据）**：任务说「如果只有前端在用就不要搬」——实际 Rust 侧也在用：`preset_applier.rs:17` 有 `include!(concat!(env!("OUT_DIR"), "/seq_nohyphen.rs"))`，`:180` 在序列帧分类里查 `SEQ_NOHYPHEN`。所以它被搬了：json 复制到 crate 根，osc-core 的 build.rs 只保留原 build.rs 的 Rust 镜像生成部分（手写解析器逐字沿用，删掉 JS 镜像与 tauri_build）。JS 镜像不再生成——GPUI 没有 JS 侧；若 Tauri 版继续并行维护，两个仓库的 seq-nohyphen.json / locales.json 副本需人工保持同步（见 §5）。

### 1.6 测试结果

`cargo test`（osc-core）：

```
test result: ok. 57 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out
Doc-tests: 0
```

按模块清点（`cargo test -- --list`）：preset_manager 39、preset_applier 16、i18n 3，合计 **58**，与源码 grep 普查一致。那个 ignored 是 `blend_drift_tests::regenerate_golden`，原仓库 `preset_applier.rs:1809` 本来就标了 `#[ignore]`（重新生成 golden 文件的维护用例），非本次引入。

与审计数字的出入（如实记录）：审计 B1 写「共 60 个（manager 38、applier 16、i18n 4、lib 2）」，源码普查实际是 **59 个（manager 39、applier 16、i18n 3、lib 1）**。以源码为准。

**除外的 1 个测试**：lib.rs 的 `locale_consistency::embedded_locales_match_locale_tags`。它断言的是 lib.rs 自己手写的 `embedded_locales()`（把 renderer 的六个 locale JSON 以 include_str! 嵌进二进制给前端发字典）与注册表 tag 一致——测的是**壳层的数据装配**，被测对象 `embedded_locales()` 没有搬进核心库（GPUI 应用会直接读 locale JSON 文件，不需要这层转发），所以该测试留在壳阶段：GPUI 壳若继续维护等价的嵌入清单，应在壳里恢复这个测试。

i18n 的 3 个测试因常量改函数做了机械改名（`LOCALE_TAGS` → `locale_tags()`、`LOCALE_FALLBACK` → `locale_fallback()`），断言内容一字未改。Linux 下无平台性失败，全部一次通过。

### 1.7 lib.rs 命令壳盘点（63 个注册命令）

绝大多数是「resolve_skin → 调 manager/applier → wrap_ok/wrap_err」的纯转发，GPUI 里同进程类型化直调后整层消失，不逐个列。下面是**藏有非平凡逻辑**的壳，逐个给出归属：

| # | 壳 | 非平凡之处 | 应归哪层 |
|---|---|---|---|
| 1 | `skin_path_from_name` / `resolve_skin`（helper，非命令本身） | 几乎所有命令的前置：读配置取 osu 路径 + 遍历 Skins 目录做大小写不敏感匹配、返回磁盘真实大小写路径，含一整段防大小写漂移的论证注释 | **核心库**。已搬为 `skin_scanner::resolve_skin_path(osu_path, name)`（§1.3）；壳里只剩「从 config 取 osu_path」一步 |
| 2 | `presets_save` | 保存成功后有副作用：把 config 的 last_skin 改写为当前皮肤（注释「mirror the setLastSkin side effect expected on save」） | **应用编排层**（壳）。是 UI 语义与存储的联动，不属于 preset_manager 本身；GPUI 壳在调 save_preset 后做同样的 config 更新 |
| 3 | `groups_set_shortcut` | 写完绑定后立刻调 `global_shortcut::reload` 让热键生效 | **应用编排层**（壳）。热键引擎不在核心库内，联动只能在壳里 |
| 4 | `check_latest_release`（+ `gh_client`、`parse_semver`、`GhRelease/UpdateInfo`，约 90 行） | 完整的 GitHub 更新检查：reqwest 拉 latest release、semver 比较、UpdateInfo 组装，不是转发壳 | **壳的服务层**（或日后独立 osc-update 小 crate）。reqwest 依赖因此没有进 osc-core |
| 5 | `locales_list` + `embedded_locales` + 六个 `LOC_*` include_str! 常量 | 把 renderer 的 locale JSON 解析后组装成 `{tags, dicts}` 发给前端——纯粹为 IPC 喂数据而存在 | **壳**。GPUI 应用直接用 i18n 运行时读 JSON 文件，这层转发与被它守着的一致性测试（§1.6）都留在壳 |
| 6 | `clone_table_state_for_groups` + `parse_id_map` | `parse_id_map` 把 JSON 对象里字符串化的数字键/值解析成 `HashMap<i64,i64>`——纯粹是 JSON IPC 边界的产物 | 解析器**直接消失**：GPUI 里调用方直接传 `HashMap<i64,i64>` 给 `preset_manager::clone_table_state_for_groups`（该函数本体已在核心库） |
| 7 | `file_exists` | 不只是 stat：还要求磁盘真实大小写与存储路径完全一致（`path_matches_case`），注释解释了 Windows 大小写不敏感文件系统下音频预览为何需要这条语义 | 语义留在**壳的一行组合调用**：`Path::exists() && preset_manager::path_matches_case(p)`（后者已在核心库）。不需要单独搬 |
| 8 | `skins_read_ini` | 把 ini_reader 的 IndexMap 节数据重排成前端要的 JSON 数组形状 | 序列化整形，GPUI 里前端与核心同进程、直接用 `ini_reader::read_skin_ini` 的类型化结果，**消失** |
| 9 | `groups_set_preview` | fps 从 IPC 的 i64 转 i32 再传核心库 | 类型适配，**消失**（GPUI 直接传 i32） |
| 10 | `app_get_open_file` + `PendingOsp` + `skin_name_from_osp` + run() 里 single-instance 回调 | .osp 双击打开的完整语义：冷启动 argv 扫描、二次启动 argv 转发、一次性取走（take） | **壳/平台层**。`skin_name_from_osp` 是纯函数，将来可考虑下沉核心库工具模块；单实例转发要壳自己实现（审计 B4-4） |
| 11 | run() 的 setup 编排 | 启动顺序本身是逻辑：先 migrate 配置 → 再首次 load → 用 last_skin 异步 reload 全局热键 → 注册文件关联，且热键/关联被特意推迟到首帧之后（注释写了原因） | **壳的生命周期**。GPUI 壳启动流程应照此顺序复刻，核心库只提供被调用的函数 |

其余命令（osu_*、prefs_* 十二个字段访问器、shortcuts_load/save、groups_* 的增删改移、color_vars_* 六个、presets_* 其余、image_get_preview、set_edit_mode、set_locale、app_get_version 等）确认为纯转发/字段读写，无隐藏逻辑。

---

## 2. 下一阶段（GPUI 壳）工作区草案

仿 FlyingPan 的 workspace 布局（workspace 根 + crates/ + apps/）：

```
osu-skin-configurator/            # 新仓库/新目录，与 Tauri 版并行
├── Cargo.toml                    # [workspace] members = crates/*, apps/*
├── crates/
│   ├── osc-core/                 # ← 本阶段的 core/ 原样迁入
│   └── osc-platform/             # 壳阶段新建：foreground、file_assoc 搬入；
│                                 #   global_shortcut 业务逻辑搬入 + 自写
│                                 #   RegisterHotKey 线程引擎；单实例/.osp 转发；
│                                 #   更新检查（lib.rs 第 4 条）
└── apps/
    └── osc-gpui/                 # GPUI 应用（bin），依赖 osc-core + osc-platform
        └── src/main.rs, views/…  # 使用模式先行，编辑模式随后
```

**第一个里程碑（只做使用模式：皮肤列表 + 预设选择 + 应用）需要接的核心库 API**：

| 用途 | API |
|---|---|
| 定位 osu! / 读配置 | `osu_path::auto_detect()`；`config_store::load(dir)` / `save(dir, &cfg)`（osu_path、last_skin 字段） |
| 皮肤列表 | `skin_scanner::scan_skins(osu_path) -> Vec<SkinInfo>`；选中后 `skin_scanner::resolve_skin_path(osu_path, name)` |
| 预设树加载 | `preset_manager::scan_skin(&skin_path)`（分组/预设/表格状态一并返回）；单预设详情 `preset_manager::load_preset(&sp, id)` |
| 应用预设 | `preset_applier::apply_preset(&sp, id)`、`apply_multiple_presets(&sp, &ids)`、`apply_group(&sp, gid, ids, own_only)`（确认对话框的动作计数与警告都来自这三个函数的返回值） |
| 错误文案 | `i18n::init()` 启动检测；`i18n::set_locale(tag)` 跟随用户选择；`i18n::t(key, params)` 取后端错误串 |

里程碑不包含、需在壳里新写的：preset-selector 的行激活重算算法（现只有 JS 版 `computeActivationTargets`，纯函数移植成 Rust，属壳阶段工作量 XL 的来源）、表格组的选择模型、apply 确认对话框。

---

## 3. 染色预览 CPU 管线性能原型

原型：`core/examples/tint_bench.rs`，`cargo run --release --example tint_bench`。
方法：程序生成 2048×2048 全不透明 RGBA 测试图（渐变+棋盘+伪噪声，16.8 MB）；每次计时都对源图的新克隆调真实的 `apply_tint_stage1`（克隆不计入计时）；预热 3 次后测单次与连续 30 次平均；预览策略为「载入时一次性降采样到长边 1024，逐帧只在 1024 图上染色」，一次性 resize 成本单列。跑了两遍，取第二列平均值（两遍平均值互相吻合，单次值受虚拟机噪声影响较大）。

机器：本工作虚拟机，`available_parallelism = 4`，但运行时配额约 1.5 个共享 vCPU，rayon 线程被配额压制——**绝对毫秒数显著悲观于用户 Windows 真机，组间比率才是可迁移的信号**。

| 场景 | 单次（第 1 / 2 遍） | 30 次平均（第 1 / 2 遍） |
|---|---|---|
| 一次性 resize 2048→1024（Triangle） | 146 / 195 ms | —（非逐帧成本） |
| 全分辨率 2048² · hue-shift（最贵模式） | 313 / 323 ms | **335 / 346 ms** |
| 预览 1024² · hue-shift | 89 / 29 ms | **73 / 73 ms** |
| 全分辨率 2048² · multiply（最便宜模式） | 21 / 21 ms | **55 / 45 ms** |
| 预览 1024² · multiply | 4.3 / 4.1 ms | **11 / 12 ms** |

读数要点：

- 尺寸减半 → 像素变 1/4 → 耗时约 1/4～1/5，缩放是线性的，没有隐藏常数陷阱。
- 模式间差距约 6 倍：HSL 往返类模式（hue-shift、hue、saturation、color、luminosity 共用 `rgb_to_hsl/hsl_to_rgb` 的 f64 逐像素计算）是唯一的性能问题区；multiply/screen/overlay 等算术混合在 1024 下平均约 11 ms，本机已压进 16 ms 预算。
- 本机 1024 下 hue-shift 平均 73 ms ≈ 14fps。即便按真机 3～4 倍于本机配额 CPU 估算，也只是勉强贴近 30～45fps，且这还没算 GPUI 把 4 MB 纹理逐帧上传的开销（本原型未测）。

**结论（回答任务的问题）：按 60fps 拖动滑杆、每帧约 16ms 预算——当前管线原样不够：普通混合模式在 1024 预览尺寸下够用，但 HSL 类模式必须再想办法。可行组合（壳阶段 P1 原型定夺）：拖动期间临时降到长边 512（按线性比例本机约 18 ms、真机应可进 16 ms）、松手后回到 1024 重算一帧；或给 HSL 数学做 f32 化/查表优化。两者都不需要改动像素语义，golden 测试仍可守住逐像素一致性（f32 化会破 golden，需单独评估）。**

---

## 4. 仍未消除的不确定项

1. **真机性能**：§3 的绝对值来自受限虚拟机。hue-shift 的最终策略（512 拖动档是否够、要不要 f32 化）必须在用户 Windows 机器上用同一 bench 复测后定。bench 是独立 example，拷过去 `cargo run --release --example tint_bench` 即可。
2. **纹理上传开销未测**：每帧把 1024² RGBA（4 MB）交给 GPUI 图像元素的成本不在本原型范围，要到壳阶段 P1 原型（GPUI 窗口里实测）才能知道。
3. **审计遗留的 GPUI 侧不确定项原样保留**（本阶段未触碰）：与 0.2.2 兼容的 gpui-component 组件清单、GPUI 对 GIF 动图的原生支持、无公开自定义 shader 接口的判断、Snap Layout 实际表现。
4. **核心库 API 仍带 IPC 时代形状**：`preset_manager`/`preset_applier` 的多个公开函数返回 `serde_json::Value`（如 apply 的结果与警告）。本阶段为保行为一致未做类型化改造；壳阶段要决定是直接消费 Value，还是在核心库上再包一层类型化 API——后者会动到 applier 的返回值结构，需要配测试。
5. **config 目录等价性**：壳传入的目录必须与 Tauri 按 identifier `com.citrusis.osu-skin-configurator` 解析出的 app_local_data_dir / app_config_dir 完全一致，否则老用户的 config.json 找不到（config.osp 在皮肤目录里，不受影响）。
6. **双份单源数据**：locales.json 与 seq-nohyphen.json 现在在 Tauri 仓库与 osc-core 各有一份副本。若 Tauri 版继续维护，这两份需人工同步；长期应让新仓库成为唯一源头。
7. **平台层尚未抽取**：foreground、file_assoc、global_shortcut 按审计路线属下一批（osc-platform）。其中 global_shortcut 依赖的 manager/applier 接口已全部在核心库就位，阻塞只剩它自己的 RegisterHotKey 引擎替换。
