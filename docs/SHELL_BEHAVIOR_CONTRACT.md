# Desktop Shell Behavior Contract (`rune-mac-shell`)

> **定位与单一事实源：** 本文档定义 `rune-mac-shell` 在 Windows 11 桌面壳层的运行时行为契约，涵盖 App-Centric Dock、三态窗口几何、Apps Launcher 与高清图标管线、原生系统托盘与只读旁路（`tray-readonly-tap`）、多显示器拓扑、双通道底边唤醒与窗口生态、连续积分鱼眼以及 WPN 通知接管（`wpn-notification-takeover`）。
> - 布局尺寸、圆角同心度与组件静态规格见：[`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md)
> - Liquid Glass 材质层级、边缘光学与无障碍协议见：[`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md)
> - 数值常量唯一代码真值见：[`tokens.rs`](../rune-mac-shell/crates/shell-ui/src/tokens.rs)、[`motion.rs`](../rune-mac-shell/crates/shell-ui/src/motion.rs)、[`motion_config.rs`](../rune-mac-shell/crates/shell-ui/src/motion_config.rs)
> - 全局工作区硬红线与导航见：[`AGENTS.md`](../AGENTS.md)

---

## 1. App-Centric Dock 点击模型、槽位顺序与隐藏态行为

### 1.1 六分支点击模型与外部窗口隔离
- **前景应用最小化（跨 IL 安全）：** 左键点击当前已处于前台应用的 Dock 图标时，必须通过跨权限安全的 `PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE)` 最小化其可见窗口（严禁直接调用裸 `ShowWindow(SW_MINIMIZE)`）。
- **后台运行应用抬起：** 点击后台正在运行的应用图标时，若窗口被隐藏则先取消隐藏，并按原相对 Z 序抬起所有未最小化窗口、聚焦最近活跃窗口为 Key 窗口，同时**保持所有已最小化（`IsIconic`）窗口不动**。
- **全最小化应用单窗恢复：** 当目标应用全部顶层窗口均为 `IsIconic` 时，仅恢复并聚焦**最近最小化的 1 个窗口**，且仅发送单次 `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)`（仅当投递报错时回退 `ShowWindowAsync(SW_RESTORE)`，严禁双发导致窗口闪烁或二次切换）。
- **未运行 / 无窗口 / 隐藏态：** 未运行则启动（开启弹跳且非前台、非 `Reduce Motion` 时触发启动弹跳）；运行但无顶层窗口则重新打开；隐藏态则取消隐藏并聚焦。
- **外部直接点击隔离：** 用户在桌面上直接点击某个后台应用的窗口时，仅激活并抬起该单个窗口，**绝不**触发同应用兄弟窗口的整组抬起。
- **修饰键与拖拽投放：** `Alt+Click` 前台应用隐藏窗口（纳入 `ExplorerGuard` 失败安全追踪并切换至上一应用）；`Alt+Ctrl/Win+Click` 聚焦目标并隐藏其余普通应用；`Ctrl/Win+Click` 执行 `SHOpenFolderAndSelectItems`；无拖拽长按 `450 ms`（`dock_long_press_ms`）打开 Dock 上下文菜单；OLE `IDropTarget` / `WM_DROPFILES` 支持向目标应用投放打开、向回收站投放删除、在 Downloads Stack / `rune:apps` 显式拒绝（`DROPEFFECT_NONE`）。

### 1.2 不可变固定槽位、平坦运行点与隐藏态反馈
- **固定槽位不可变：** 100% 保持 `dock_pins.json` 中的槽位索引顺序（`0..pinned.len()`）；未固定应用在 Zone 2 中严格按单调递增 `first_seen_seq` 追加，不因窗口焦点切换或刷新而跳位。
- **平坦底基准运行点：** `4.0 × 4.0 DIP` 圆形运行点（暗色壁纸 `#D8FFFFFF`，亮色壁纸滞回切换深色点）在鱼眼放大与图标弹跳期间必须严格锚定在平坦底基准线上（垂直质心漂移 `<= 1px`），纵向抬升仅作用于图标本体。
- **隐藏态 Genie 直汇：** 当 Dock 处于自动隐藏或智能避让状态时，最小化 Genie 动画直接汇入目标槽位底边坐标 `(slot_x, monitor_bottom)`，**不**在最小化瞬间弹出整条 Dock 胶囊。
- **隐藏态 `HSHELL_FLASH` 窥视弹跳：** 收到精确 `HSHELL_FLASH`（`0x8006`，过滤裸 `HSHELL_REDRAW` 与前台噪声）时，在隐藏底边上方执行 `580 ms`（`DOCK_ATTENTION_BOUNCE_HOP_SECS = 0.58` / `dock_attention_hop_ms = 580`）单图标重力正弦窥视弹跳（完整周期 `1.13 s`、5 次跳跃、`5.0 s` 防抖，`Reduce Motion` 或前台态抑制）。

---

## 2. 三态窗口几何分离与菜单交互契约

### 2.1 三态窗口几何（严格解耦）
1. **菜单 Fill / Half / Center 排版（`usable_desktop_rect()` / `usable_desktop_rect_for_monitor()`）：** 每次动作实时非缓存动态计算，专供菜单排版动作使用；顶部扣除当前屏 `MENUBAR_HEIGHT_DIP`（`28.0 DIP` 缩放值），底部**仅**当 `mon == active_dock_monitor && !dock_auto_hide` 时扣除静息 Dock 高度 + 边距（`64.0 + 6.0 = 70.0 DIP` 缩放值）。
2. **系统工作区与手动拖拽（`SPI_SETWORKAREA`）：** `ExplorerGuard` 仅在各显示器顶边扣除 `MenuBar` 高度，**绝不**修改任何显示器的底边工作区（禁止对 Dock 使用 `SHAppBarMessage` / `ABE_BOTTOM` / `SPI_SETWORKAREA`）。Dock 保持 `HWND_TOPMOST` 悬浮在普通窗口之上，绝不推挤或阻挡用户手动拖拽到屏幕底部的窗口。
3. **真全屏与贴边悬浮窥视：** 全屏窗口覆盖整屏期间隐藏该屏 `MenuBar` 与（若在该屏的）`Dock` 且不改写全屏窗口尺寸；光标进入顶部 `2.0 DIP` 条带或满足底部 `4.0 DIP` 贴边 + 延迟条件（`dock_autohide_delay_ms` / `dock_fullscreen_peek_delay_ms`）时，严格以 `HWND_TOPMOST` 悬浮层形式窥视显现。

### 2.2 菜单禁用项、实时 `Alt` 备选项与勾选槽
- **禁用项原地保留：** 不可用的菜单项必须保持在固定索引位并标记 `enabled = false`（变暗渲染、阻断悬停高亮与点击关闭），严禁动态隐藏或删除条目导致菜单跳动。
- **实时 `VK_MENU`（`Alt`）备选项：** 已打开的菜单必须实时响应 `VK_MENU`（`Alt`）按下与释放，即时原地切换备选文案与动作（如 `About` <-> `System Information…`、去除电源/注销确认省略号、`Close/Minimize` <-> `Close All/Minimize All`、`Hide` <-> `Hide Others`、`Quit` <-> 红色破坏性 `Force Quit`）。
- **前导勾选槽纪律：** 菜单行左侧保留 `18.0 DIP` 前导勾选槽（对应 `POPOVER_MENU_ICON_SLOT_WIDTH_DIP = 20.0 DIP` 完整槽宽）：选中态绘制 `✓`，未选中态保持空白——**严禁**使用 `○` 空心单选圆圈。

---

## 3. Apps Launcher 四源目录与 STA 四级高清图标管线

### 3.1 四源目录扫描与去重规则
- **四源动态根目录（`SpotlightIndexer::default_scan_roots()`）：** 通过 `SHGetKnownFolderPath` 动态解析以下 4 个系统目录（禁止硬编码盘符路径）：
  1. `FOLDERID_CommonPrograms`（递归扫描）；
  2. `FOLDERID_Programs`（递归扫描）；
  3. `FOLDERID_Desktop`（严格 `Depth = 1`，**严禁**递归桌面子文件夹）；
  4. `FOLDERID_PublicDesktop`（严格 `Depth = 1`，**严禁**递归公共桌面子文件夹）。
- **采集白名单与过滤黑名单：** 采集 `.lnk`、桌面顶层 `.exe`、`.appref-ms` 以及本地客户端协议 `.url` 快捷方式；严格过滤 `http`/`https` 网页书签、卸载程序（Uninstall）、说明文档、文件夹与 CLI 脚本。
- **跨源去重优先级：** 合并多源条目时，桌面快捷方式的显示标题与自定义图标优先于开始菜单条目；对同目标可执行文件但携带不同启动参数（如 PWA `--app-id`）的快捷方式必须保留为独立应用条目。
- **原生 GPU 滚动：** Apps Launcher 列表与网格必须通过 Rune 原生 `ScrollSpec` + `on_scroll_offset` + 实时可拖拽滚动条（`tx.scroll_bar_to`、`tx.live_only()`）驱动，配 `ScrollFade::feather(18.0)`。

### 3.2 STA 四级高清图标提取管线与 `SHIL_JUMBO` 角落邮票修复
所有 Shell COM 图标提取必须在**专用 STA 线程**上按以下 4 级优先级执行，并强制缓存版本 `ICON_CACHE_VERSION = 2`：
1. **Tier 1（`.url` 显式图标）：** 读取 `.url` 的 `IconFile` / `IconIndex`，经 `ExpandEnvironmentStringsW` 展开环境变量，若为 `.ico` 直接解析最大分辨率（优先 `256×256` PNG 帧）。
2. **Tier 2（`.lnk` + Squirrel 穿透）：** 调用 `IShellLinkW::GetIconLocation`；遇到 Squirrel `Update.exe --processStart` 启动器时，自动穿透定位最新版本目录 `app-*\<App.exe>` 或 `app.ico`。
3. **Tier 3（PE 原生图标）：** 调用 `PrivateExtractIconsW(256)` 提取原生高清图标资源。
4. **Tier 4（Shell 图像工厂兜底）：** 调用 `IShellItemImageFactory::GetImage(256, 256, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)`，**始终保留 `SIIGBF_ICONONLY`**（防止缩略图污染）。

**破除 Windows `SHIL_JUMBO` `32px` 角落邮票陷阱（`normalize_icon_to_square`）：**
- 使用 `alpha > 16` 计算真实有效不透明包围盒 `opaque_bbox`：
  - **分支 A（高清 `>= 96px` 与中等 `65..=95px`）：** 裁去外围冗余透明边距，直接装入 `224×224` `n = 4.0` 连续超椭圆画布，不额外套加多余白边。
  - **分支 B（低清小图 `<= 64px`）：** 严格裁切有效边界后以预乘 Alpha Lanczos3 放大至画布 `64%–68%`（约 `148px`），居中置于 `#F6F7FA -> #E5E8F0` 银雾渐变超椭圆底板并叠加柔和内阴影。
- **防双白框守卫：** `apply_squircle_tile` 必须检测 `already_rounded_plate`，避免对已带圆角底板的图标重复套加白框；用户自定义图标（`icon_overrides.json`）与工具图标（Downloads Stack、Recycle Bin）绕过统一底板保持原始轮廓。

---

## 4. 原生系统托盘（`Shell_NotifyIcon`）、双区菜单栏与只读旁路（`tray-readonly-tap`）

### 4.1 三容器枚举合并与只读旁路权威层（`crates/tray-tap-dll/`）
- **免注入回退管线（3 容器 + 注册表）：** 枚举并合并全部 3 个 `ToolbarWindow32` 容器（`SysPagerPromoted`、`TrayNotifyDirect`、`OverflowWindow`）与 `HKCU\Control Panel\NotifyIconSettings`，过滤 `TBSTATE_HIDDEN` 与 `!IsWindow` 僵尸项，严格按 `(owner_hwnd, uID)` 去重；新发现的 `SysPagerPromoted` 或 `IsPromoted == 1` 图标默认进入 `Pinned`，`OverflowWindow` 默认进入 `Collapsible`。
- **只读托盘旁路权威源（`crates/tray-tap-dll/` + `crates/shell-win32/src/tray/tap_client.rs`）：**
  - **严格只读与单线程边界：** 在 Overlay 模式保留 `explorer.exe` 前提下，通过单线程 `SetWindowsHookExW(WH_GETMESSAGE)` 仅进入 `Shell_TrayWnd` 所属 `tray_tid`，首条消息立刻摘钩并安装 `SetWindowSubclass` 只读观测 `WM_COPYDATA (dwData == 1)`，绝不修改/拦截/延迟任何消息，绝不触碰 `crates/shell-win32/src/tray/core.rs`（逐字冻结），零 `CreateRemoteThread`、零 `WriteProcessMemory`（除冻结的 `tray/core.rs`）、零 `wgpu`/`rune`/`tokio` 重依赖、不写 `HKLM` Winlogon。
  - **协议解析与进程内图标提取：** 按 Win11 26200 x64 `SHELLTRAYDATA`（`dwMagic == 0x34753423`、`hWnd`/`hIcon`/`hBalloonIcon` 4 字节符号扩展）解析；仅当 `NIF_ICON && hIcon != 0` 且在 `DefSubclassProc` 之前通过黑白双底 `DrawIconEx`（尺寸钳制 `<= 64×64`，严禁 `DestroyIcon`）提取直通 RGBA；通过 `256` 容量 `try_lock` 非阻塞队列经单向命名管道（`RTAP` v1，宿主校验 `GetNamedPipeClientProcessId == explorer_pid`）流式回传。
  - **确定性崩溃自卸载与重挂：** Watchdog 监听 `OpenProcess(PROCESS_SYNCHRONIZE, host_pid)`、`stop_event`（接入 `Drop` 与 `emergency_restore_all()`）与 `WM_DESTROY`，必先在 `tray_tid` 确认 `RemoveWindowSubclass` 后执行 `FreeLibraryAndExitThread` 零残留卸载；`explorer.exe` 重启后按 `500 -> 1000 -> 2000 ms` 退避自动重挂；无头模式、`--no-tray-tap`、缺失 DLL 或被拦截时无感降级到免注入管线。
  - **权威融合优先级：** `Tap` 权威层（实时 `uCallbackMessage`、`uVersion`、`tooltip`、`is_visible`、动态 `HICON` 像素、`NIF_INFO` 气泡）优先于 `ToolbarWindow32` / `NotifyIconSettings`，同时复用注册表持久化 `is_promoted` 与友好路径元信息；结合 `PROCESS_SYNCHRONIZE` / `IsWindow` 清理崩溃进程的僵尸图标。

### 4.2 菜单栏右锚双区托盘条、点击/拖拽消歧与原子持久化
- **双区视觉与动效：** 右锚布局 `[ › ] [ Collapsible ] │ [ Pinned ]`；垂直分割线 `1.0 × 14.0 DIP`（`alpha = 0.22`，左右各留 `4.0 DIP`）；展开/收起弹簧 `SPRING_TRAY_EXPAND`（`0.18s, ζ = 0.94`），拖拽让位弹簧 `SPRING_TRAY_REORDER`（`0.14s, ζ = 0.95`）；展开/收起期间 `Pinned` 区**零水平漂移**；展开或拖拽态在空区保留 `22.0 DIP` 落点占位区（`MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP`）；`Reduce Motion` 瞬切。
- **`4.0 DIP` 点击与拖拽消歧（`MENUBAR_TRAY_DRAG_THRESHOLD_DIP`）：**
  - `WM_LBUTTONDOWN` 仅记录 `PendingTrayPress`，**严禁**在按下瞬间转发托盘回调。
  - **点击（位移 `< 4.0 DIP` 松手）：** 先取消前一个托盘菜单并 `0 ms` 隐藏悬浮 Tooltip；执行前台交接（`AllowSetForegroundWindow(ASFW_ANY)` + `AllowSetForegroundWindow(owner_pid)` + `SetForegroundWindow(owner_hwnd)`，**严禁** `ShowWindow`），再按权威 `uVersion` vs `NOTIFYICON_VERSION_4 (4)` 经无锁 `try_lock` + FIFO 队列转发 `NIN_SELECT`/`WM_LBUTTONUP`（右键 `WM_RBUTTONDOWN` -> `WM_RBUTTONUP` / `WM_CONTEXTMENU`），锚定到实时 MenuBar 图标物理坐标（`compute_tray_anchor_pt_phys` + `forward_tray_click_at_anchor` + `Shell_NotifyIconGetRect` 镜像）。**严禁**持状态锁调用 `SendMessageTimeoutW`/`PostMessageW`，**严禁**点击托盘时直接启动 `exe_path`；遇到高权限进程 UIPI `ERROR_ACCESS_DENIED` 时平滑回退既有 Tier A UIA / Explorer 中继。
  - **拖拽（位移 `>= 4.0 DIP`）：** 进入 `TrayDragSession`：拖拽 `Pinned` 图标时自动展开折叠区，渲染 `1.12x` 抬升随光标幽灵（`MENUBAR_TRAY_DRAG_LIFT_SCALE`），弹簧驱动邻项与分割线让位。
- **跨重启原子持久化与注册表同步：** 通过 `TrayLayoutStore` 将 `TrayStableKey` 分区与排序经 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` 异步原子落盘至 `%APPDATA%\rune-mac-shell\tray_layout.json`；跨分割线 `Pinned <-> Collapsible` 移动异步同步至 `HKCU\Control Panel\NotifyIconSettings` `REG_DWORD` `IsPromoted`。

---

## 5. 多显示器基数（`N` MenuBars + `1` 单例迁移 Dock）

- **原生任务栏全隐藏：** 隐藏主屏 `Shell_TrayWnd` 及全部副屏 `Shell_SecondaryTrayWnd`。
- **严格 `N` MenuBar + `1` 全局单例 Dock：** 每个活跃显示器拥有 1 个独立 `MenuBar`（前台焦点屏前景色不透明度 `1.0`，非前台屏平滑降亮至 `0.55`，`SPRING_MENUBAR_FOCUS` `0.18s, ζ = 1.00`）；全进程严格仅维护 **1 个全局单例 `Dock`**（单个 `HWND` + 单个 `wgpu` Swapchain），由 `active_dock_monitor` 跟踪当前所在显示器。
- **边锁与热插拔回退：** `Left`/`Right` 侧边 Dock 锁定至虚拟桌面最外侧左/右显示器；`!separate_spaces` 模式锁定至 `MONITORINFOF_PRIMARY`；`WM_DISPLAYCHANGE` 热拔出当前 Dock 所在显示器时，`0 ms` 立即回退至主屏（副屏 `MenuBar` 拓扑对账采用 `400 ms` 防抖 `MULTI_MONITOR_RECONCILE_DEBOUNCE_MS`）。
- **多屏工作区红线：** 任何显示器的 `SPI_SETWORKAREA` 都仅扣除顶边 `MenuBar`；`usable_desktop_rect_for_monitor` 仅在 `mon == active_dock_monitor && !auto_hide` 时扣除静息 Dock 高度；所有弹出层（菜单、Control Center、Spotlight、Window Fan、Apps Launcher、Toast Banner）均锚定到触发所在显示器与对应 DPI。

---

## 6. 双通道 `EdgeSummonGate`、每屏四态窗口生态与 6 门全屏过滤

### 6.1 无误触底边唤醒门控（`EdgeSummonGate`）
同屏自动隐藏/避让唤醒与跨屏 Dock 召唤均必须同时满足 4 项前置守门：
1. **暴露底边检测：** `is_exposed_bottom_edge(mon, cursor_x)` 为真——探测点 `(cursor_x, mon.bottom + 2)` 不与任何下方堆叠显示器相交；
2. **水平慢速守门：** `|vx| < 500 DIP/s`（快速横扫过底边不误触）；
3. **零按键状态：** 无鼠标按键按下；
4. **非窗口拖放态：** `!is_window_movesize_active()`（由 `EVENT_SYSTEM_MOVESIZE` 追踪）。

满足前置条件后，并行评估双通道：
- **通道 A（`WM_INPUT` 相对位移 `lLastY > 0`）：** 按所在屏 DPI 归一化累计 `overpush_dip += lLastY / dpi_scale`：
  - 自动隐藏 / 智能避让唤醒：`4.0 DIP`（`dock_autohide_overpush_dip`）或 `65 ms` 触边（`dock_autohide_touch_ms`）；
  - 跨屏迁移召唤：`< 80 ms` 内累计 `20.0 DIP`（`dock_monitor_overpush_dip`）触发旧屏 `95 ms` 收回（`SPRING_DOCK_MIGRATE_RETRACT`）-> 目标屏 `0.21s, ζ = 0.86` 混合 DPI 呈现（`SPRING_DOCK_MIGRATE_PRESENT`）；
  - 全屏态底部窥视：`26.0 DIP`（`dock_fullscreen_overpush_dip`）。
- **通道 B（`MOUSE_MOVE_ABSOLUTE` 或零增量静态停留回退）：**
  - 自动隐藏 / 智能避让唤醒：`80 ms`（`dock_autohide_static_dwell_ms`）；
  - 跨屏迁移召唤：`dock_monitor_summon_dwell_ms = 200 ms`；
  - 全屏态底部窥视：`dock_fullscreen_peek_delay_ms = 450 ms`（延迟到达前 Dock 严禁离底露头）。

### 6.2 每 `HMONITOR` 四态窗口生态、6 门全屏过滤与子浮层保持锁
- **按显示器独立分类（`MonitorWindowMode`）：** 每个 `HMONITOR` 独立判定 `NormalFloating`、`Win11MaximizedOrBottomSnap`、`BorderlessFullscreen`、`ExclusiveD3DFullscreen`；副屏全屏绝不隐藏主屏 Dock。
- **最大化智能避让（`MaximizedDockPolicy::SmartDodge`，默认）：** `IsZoomed` 与 Windows 11 Aero Snap 贴底窗口（`|bottom - rc_work.bottom| <= 2 && width >= rc_work.width * 0.45`）触发 Dock 优雅避让（确保 VS Code 状态栏/Excel 工作表标签零遮挡），同时保持 `MenuBar` 可见；`AlwaysOverlay` 策略则保留可见 Dock。
- **6 门全屏过滤器：** 仅当外部窗口同时通过以下 6 门时判定为真全屏：
  1. 可见且非最小化（`IsWindowVisible && !IsIconic`）；
  2. 未被 DWM 隐身（`DWMWA_CLOAKED == 0`）；
  3. 非本壳进程、非系统壳层、非 `SHELLDLL_DefView`/`WorkerW`/桌面图标后动态壁纸；
  4. 非 `WS_EX_TRANSPARENT` 且非 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` 穿透工具层；
  5. `DWMWA_EXTENDED_FRAME_BOUNDS` 四边在 `rc_monitor` 的 `±1 px` 容差内；
  6. `SHQueryUserNotificationState == QUNS_RUNNING_D3D_FULL_SCREEN` 时启用独占 D3D Z 序静默（非主动窥视期间暂停 `ensure_shell_overlay_topmost`）。
- **子浮层保持锁（`SubOverlayHoldLock`）：** 当 Dock 子浮层、上下文菜单、`#32768` 原生菜单、托盘 Flyout 或 `AppsLauncher` 打开时持续保持 Dock 抬起，关闭后附加 `180 ms` 宽限期（`dock_sub_overlay_hold_grace_ms`）再收回。

---

## 7. 非对称 Dock 显隐弹簧、连续解析积分鱼眼与 VSync 单画布

- **非对称显隐弹簧与零空闲唤醒：**
  - 显现使用 `SPRING_DOCK_ENTER`（`T = 0.23s, ζ = 0.87`，`< 1.2%` 呼吸过冲；退出全屏时 `MenuBar` 附带 `25 ms` `menubar_fullscreen_exit_delay_ms` 协调延迟）。
  - 收回使用严格临界阻尼 `SPRING_DOCK_EXIT`（`T = 0.24s, ζ = 1.00`，零过冲），越过 `hidden_offset = DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP + POPOVER_SHADOW_MARGIN_DIP`（`64 + 6 + 36 = 106 DIP`），在最后 `80%..100%` 行程将透明度淡出至 `0.0`，收敛后彻底停止 GPU 唤醒（`0 fps`）。
- **连续解析积分鱼眼（`X(u)`）：**
  - 沿水平参数轴 `u ∈ [0, L]` 对包含分割线槽（`L_div = 13.0 DIP`）在内的整条 Dock 进行连续解析积分（影响半径 `DOCK_FISHEYE_RADIUS_DIP = 168.0 DIP`），确保在放大半径之外的远端图标与胶囊端点保持 **`0.000 px` 绝对静止**。
  - 全程使用 `f32` 亚像素坐标（**禁止**对每帧位置调用 `.round()` 引起步进抖动）与 mipmap 线性采样图标；悬停进入/退出包络使用临界阻尼弹簧 `SPRING_DOCK_ENVELOPE`（进 `0.13s, ζ = 1.00` / 出 `0.15s, ζ = 1.00`）。
  - 悬停态启用展开胶囊外扩滞回边界（左右 `+16 DIP`、上 `+28 DIP`、下 `+12 DIP`）。
- **零重排单画布与同帧硬吸附 Tooltip：** 预分配最大容量透明 Dock `HWND`（高度 `DOCK_WINDOW_HEIGHT_DIP = 160.0 DIP`），悬停鱼眼期间发生 **`0` 次 `SetWindowPos` / `surface.configure`**；鼠标输入按 VSync 批量采样；悬停带箭头 `TooltipPill` 在同一渲染通道内 `0 ms` 硬吸附跟随放大图标顶边（间隙 `10.0 DIP` + 箭尖 `6.0 DIP`）。

---

## 8. WPN 通知接管与托盘气泡合流（`crates/shell-app/src/os_services/wpn/`）

### 8.1 零轮询（`0 Hz`）事件管线与 WAL 静默看门狗
- **专用常驻 MTA 线程（`datasink.rs`）：** 独立常驻线程执行 `CoInitializeEx(COINIT_MULTITHREADED)`（不占用复用 `submit_mta` 线程池），先取 `wpndb::max_toast_id()` 基线，再经 `windows-core` `#[interface]`/`#[implement]` 注册 `CLSID_MainController` -> `INotificationController::RegisterDataSink(0x0E)`。回调仅投递事件后立即返回 `S_OK`（批量清除 `count > 1` 投递 `Deleted(None)`）。
- **WNF 服务重连（`wnf.rs`）：** 经 `windows_link::link!` 白名单订阅 `WNF_WPN_USER_PLATFORM_READY`，初始化先查 `NtQueryWnfStateData` 的 `change_stamp` 避免首次误触发；仅当载荷 `len >= 4 && ready_u32 != 0` 时以有限指数退避重连。
- **WAL 静默看门狗（`watcher.rs`）：** 针对 Win11 26200 上 `WpnUserService` 与 `CDPUserSvc` 共享 `svchost` 导致单服务重启后 `NotificationController.dll` 僵尸静默问题，常驻轻量 `ReadDirectoryChangesW` 监听 `wpndatabase.db-wal` 写入（`200 ms` 防抖增量补捞并自动降级，严禁 3 秒周期轮询）。
- **单源只读读库（`wpndb.rs`）：** 全工作区仅允许 `crates/shell-app/src/os_services/wpn/wpndb.rs` 调用 `sqlite3_open_v2(READONLY)`（每次短开 -> 查 -> 关，避免阻塞 WAL checkpoint；空读重试 3 次×`15 ms`，遇锁回退快照拷贝）；`crates/shell-win32/src/badges.rs` 复用其读库接口。

### 8.2 原生横幅抑制、摘除回环隔离与失败安全恢复
- **唯一允许修改的注册表项（`suppress.rs`）：** 仅通过 `windows-registry` 读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\NOC_GLOBAL_SETTING_TOASTS_ENABLED`（`REG_DWORD`）并异步广播 `WM_SETTINGCHANGE`；写入 `0` 前先将原值持久化到 `%APPDATA%\rune-mac-shell\wpn_suppress.json`，在正常退出、`emergency_restore_all()` 或下次启动未启用接管时自动还原（支持 `--no-wpn-takeover` 禁用）；若原值本为 `0`，仍入库通知中心但不弹自绘横幅。
- **绝对禁止写入的丢消息键（静态 lint 拦截）：** 严禁写入 `PushNotifications\ToastEnabled` 或分应用 `Notifications\Settings\<AUMID>\Enabled`（会导致系统平台层直接丢弃通知）。
- **原生记录摘除与自回环过滤：** 在 MTA 调用 `UserNotificationListener::Current()?.RemoveNotification(id)` 防止系统通知中心残留重复，同时维护 `self_removed_ids` 过滤自身触发的 `Deleted(Some(id))` 回环；已接管通知历史由本壳自行维护。

### 8.3 自绘横幅、点击激活与托盘 `NIF_INFO` 气泡合流
- **Tier 3 玻璃横幅（`popovers/toast_banner.rs` + `shell-compositor/src/toast_banner.rs`）：** `344.0 DIP` 宽、`20.0 DIP` 超椭圆圆角、Tier 3 玻璃（`blur = 36px`、`0.88`/`0.91`），锚定鼠标所在显示器右上角（`MonitorFromPoint`，右缩 `16.0 DIP`、菜单栏下 `12.0 DIP`）；同 `(aumid, tag)` 原地刷新，最多同时展示 `3` 张，默认 `5.0 s` 自动收起（悬停暂停），弹簧重排（`SPRING_TOAST_ENTER` / `EXIT` / `REFLOW`，`Reduce Motion` 降为 `<= 80 ms` 淡入淡出）。处于 `SHQueryUserNotificationState` 独占全屏（`3`）、演示模式（`4`）或本壳勿扰模式时仅入库通知中心不弹横幅。
- **点击激活线程路由（`activate.rs`）：** `protocol`/`http`/`ms-` 交 STA worker 执行 `ShellExecuteW("open", launch)`；`foreground`/`background` 在 MTA 解析 `NotificationGUID` 并调用 `INotificationActivationCallback::Activate`；无载荷时在 STA 激活目标 AUMID 已有窗口。
- **托盘气泡合流（`balloon.rs`）：** `tray-readonly-tap` 捕获的 `NIF_INFO` 经 `ShellTrayBalloonEvent` 转为 `aumid = "tray:<exe>"` 合流进 `ToastBannerController`，按生命周期回发 `NIN_BALLOONSHOW` / `NIN_BALLOONUSERCLICK`（`0x0405`）/ `NIN_BALLOONTIMEOUT`，空正文 `szInfo` 立即撤回对应横幅。
