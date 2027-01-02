# 移动端界面设计语言：双端原生质感与极简触控

状态：**Accepted；第一阶段已在 iOS 与 Android 双端落地（未发布 / 测试中）**。此文定义 MailX 移动端（iOS 与 Android）的界面风格、双端自适应材质与单屏触控规范；与桌面端[界面设计语言](ui-design.md)共享品牌基因，新增或修改移动端界面时以此文为准。与实际代码冲突时以代码和测试为准，新的明确设计优先于本文，更新时同步修订。

## 1. 唯一主题事实源与双端材质规范

移动端参照桌面端（`frontend/src/index.css` + `frontend/src/lib/appearance.ts`）的单一事实源架构，将所有语义令牌、明暗信号与原生宿主外观同步收口在 `mobile/src/theme/`（由 `mobile/src/theme/theme-architecture.test.ts` 自动化门禁守护）：

- **唯一令牌入口（`mobile/src/theme/tokens.ts`）**：集中定义 `LIGHT_PALETTE`、`DARK_PALETTE`（涵盖画布/表面色阶、行按压态、卡片弱描边、状态图标色、验证码芯片、搜索高亮、弹窗遮罩 `scrim` 与顶部把手 `sheetGrabber`）以及账号色板、头像/附件语义色板。业务页面与组件**禁止手写裸 `#hex` / 静态 `rgba(...)` 颜色字面量或 `isDark ? rgba(...)` 三元色值分支**；修改主题色只需改 `tokens.ts` 一处，全局同步生效。
- **唯一明暗信号与五端同步中枢（`mobile/src/theme/theme-context.tsx` + `theme-derivations.ts`）**：全应用仅 `MailxThemeProvider` 一处读取 `useColorScheme()` 并结合 `settings.appearance.theme` 算出唯一的 `colorScheme: "light" | "dark"`，同步驱动 5 个宿主层：
  1. JS 语义调色板（`palette` / `colorScheme` / `mailBodyDark`）；
  2. OS 原生窗口外观（`Appearance.setColorScheme("light" | "dark" | "unspecified")`，覆盖 `UIWindow`、`<GlassContainer>`、系统 `Alert`、键盘与滚动条）；
  3. 原生路由与导航栏（通过 `expo-router` `<ThemeProvider value={navigationTheme}>` 与统一派生的 `stackScreenOptions` / `headerUserInterfaceStyle: colorScheme` 驱动所有 `UINavigationBar` 原生液态玻璃圆钮与无缝画布底色，业务二级页面**禁止各自零散覆写 `headerStyle`**）；
  4. 状态栏与根窗口底色（`<StatusBar style={palette.statusBarStyle} />` 与 `SystemUI.setBackgroundColorAsync(palette.canvas)`）；
  5. 液态玻璃原语层（`<GlassView>` 与 `<GlassContainer>` 统一消费 `colorScheme` 并以 `key={colorScheme}` 在主题切换时干净重建原生 `UIGlassEffect`，杜绝动态切深浅色残留浅色玻璃底）。

移动端界面统一通过 `mobile/src/components/glass/GlassPrimitives.tsx` 提供的语义原语构建交互控件（`GlassButton`、`GlassInputCapsule`、`GlassPillGroup`、`GlassDockCapsule`、`GlassDockAction`、`GlassSurface`），业务页面**禁止手写裸 `<Pressable>` 拼装按钮外观**。双端视觉差异集中在原语层自动适配，保持业务代码纯净：

| 控件层级 | iOS 26+（`supportsNativeLiquidGlass()`） | iOS < 26 回退 | Android |
| --- | --- | --- | --- |
| **导航与工具栏按钮**（`variant="nav"`） | 原生 `<GlassView isInteractive>` 液态玻璃圆钮，相邻控件包在 `<GlassContainer>` 中共享折光高光 | 轻量毛玻璃/按压底色 | 无边框幽灵圆形图标按钮，按压时呈现柔和实色底（`controlBg`） |
| **搜索输入胶囊**（`GlassInputCapsule`） | 独立自下而上搜索页（`/search`）内静态全宽原生 `<GlassView isInteractive>` 全胶囊液态玻璃输入框（高 `38pt`、圆角 `19pt`，不做宽度/透明度变形动画以杜绝 `UIGlassEffect` 丢材质），与右侧独立圆形 `✕` 按钮平级排布以避免 `TextInput` 获焦时命中测试冲突，且无裁剪遮罩 | 扁平胶囊输入框 | `elevation: 0` 扁平全胶囊（`controlBg` + 聚焦态 `controlActiveBorder`）配无边框圆形 `✕` 按钮 |
| **系统原生导航栏按钮**（`inNativeHeader`） | 退掉内层自绘边框与底色，直接复用 UIKit `UINavigationBar` 自带的一层 `UIBarButtonItem` 液态玻璃胶囊，**严禁双层套娃边框** | 轻量原生导航项 | 图标按钮渲染为干净的无边框工具栏按钮 |
| **页内普通按钮 / 筛选胶囊**（`variant="default"`） | 原生 `<GlassView isInteractive>` 液态玻璃胶囊；激活态采用淡染色玻璃（`iosGlassActiveTint`）配高对比主题文字 | 扁平胶囊 | `elevation: 0` 扁平胶囊（`controlBg` + `hairline` / `1px` `controlBorder`） |
| **浮空操作层**（`floating={true}`：FAB、`GlassDockCapsule`、`UndoToast`） | 原生 `<GlassView isInteractive>` 单一连续液态玻璃体 | 原生 `BlurView` 磨砂玻璃 + 柔和外阴影 | **100% 不透明** `floatingBg` + `hairline` `floatingBorder` + 适度 `elevation: 4..5` |
| **品牌主动作**（`variant="primary"`） | 实心 `palette.primary`（危险动作为 `palette.destructive`）配纯白前景 `palette.primaryText` | 同左 | 同左 |

具体约束：

- **Android 阴影铁律**：Android 严禁给半透明背景添加 `elevation`（系统会在半透明底色下方绘制发灰多边形底影，产生脏边）。页内扁平控件一律 `elevation: 0`，只有真正浮空且背景 100% 不透明的控件才使用 `elevation`。
- **iOS 26+ `<GlassView>` 禁裁剪与禁反向缩放铁律**：原生 `<GlassView>` 通过 `UIVisualEffectView.cornerConfiguration` 生成圆角（须传入与控件几何半高一致的真实圆角值，如 `36×36` 传 `18`，不传 `999`），其外圈折光阴影与 `isInteractive` 按压向外膨胀光效均绘制在视图 `bounds` 之外；**严禁**在 `<GlassView>` 上设置 `overflow: "hidden"`（会导致 `clipsToBounds` 形成圆形/胶囊遮罩硬裁切），也**严禁**在外层 `<Pressable>` 叠加 `scale < 1` 或 `opacity < 1` 的缩小变暗动画与原生膨胀对抗（`overflow: "hidden"` 与 JS 按压缩放仅用于 Android 与旧版 iOS 回退分支）。
- **高对比主动作跨端一致**：写信发送、保存账号、空状态主引导等核心提交动作，双端均使用实色品牌底 + 纯白图标/文字，不依赖半透明玻璃染色，确保浅色模式下文字与图标对比度清晰。
- **触觉反馈**：iOS 在关键交互（筛选切换、边缘手势拉出抽屉、底部悬浮操作舱点击、验证码复制成功）触发轻量 `Haptics`。

## 2. 按钮极简规范：「纯图标」或「纯短文本」二选一

移动端横向空间有限，按钮形态严格二选一，**淘汰顶栏、卡片、横幅与表单中的“图标 + 文字”混排胶囊按钮**：

1. **优先纯图标（Icon-Only，只传 `icon` 不传 `label`）**：凡是有高辨识度通用图标的操作，一律只显示图标：
   - **顶栏与原生导航栏**：`☰`（打开抽屉）、`🔍`（搜索）、`筛选`（`filter-outline` / 激活态 `filter` 带圆点指示，弹出底部筛选抽屉）、`←`（收起抽屉 / 返回）、`✕`（关闭弹窗 / 退出多选）、`+`（邮箱账号页添加账号）、`⚙`（设置）、`✓✓`（当前视图全部标为已读）、`···`（更多操作）、`✉️`（标为已读/未读）、`☆`（星标）、写信页右上角实心品牌色圆形发送按钮（`paper-plane`，长按或通过 `···` 菜单唤起定时发送）。
   - **浮空与行内局部动作**：右下角写信 FAB（`pencil-outline`）、阅读页与多选模式底部单胶囊 5 图标悬浮舱（`GlassDockCapsule`）、验证码横幅复制按钮（`copy-outline` → 成功后变 `checkmark`）、账号卡片行内操作（`shield-checkmark-outline` 验证连接、`create-outline` 编辑、`trash-outline` 删除）、附件卡片分享按钮、草稿与发件箱删除按钮。
   - **无障碍与触控热区铁律**：所有纯图标按钮必须提供准确的本地化 `accessibilityLabel`；紧凑尺寸（`36×36pt`）必须通过 `hitSlop` 补足，保证实际点击热区不小于 `44×44pt`。
2. **兜底纯短文本（Text-Only，只传 `label` 不传静态装饰 `icon`）**：仅当单个图标无法无歧义表达含义时使用简短文字，例如按需出现的已激活筛选胶囊与设置分段项（`未读`、`星标`、`有附件`、语言/主题选项）、多选顶栏右侧 `全选`、搜索栏 `取消`、表单与状态恢复动作（`添加账号`、`验证连接`、`保存`、`重试`、`刷新`、`加载`、`撤销`、发送倒计时与定时发送反馈条、发件箱队列处理动作）。去掉按钮文字前纯装饰性的静态小图标（如 `✓ 保存` → `保存`、`🔄 重试` → `重试`、`+ 添加账号` → `添加账号`）；异步执行中的 `ActivityIndicator` 加载转圈属于状态反馈，可保留。
3. **唯一允许「图标 + 文字」的场景**：纵向导航与菜单列表行（左侧抽屉 `FolderDrawer` 的视图与账号行、`BottomSheetModal` 的底部更多菜单行、设置页跳转入口行）。高频外露按钮保持纯图标极简，低频动作收进 `···` 底部菜单以“图标 + 文字”消除理解成本。

## 3. 延续桌面端的 MailX 家族基因

- **无贯穿分割线**：延续桌面端[不用分割线](ui-design.md#不用分割线)原则——顶栏、筛选栏、阅读区信头、状态提示条（验证码、远程图片）、附件卡片与抽屉分组之间靠留白与柔和表面色阶（`canvas` / `surface` / `surfaceMuted`）区分，不画贯穿式 `1px` 分隔线。邮件列表行间细线仅在用户开启 `appearance.listDividers` 时按设置显示；表单输入控件与写信收件人字段行允许保留轻量边框或底线。
- **统一语义色、邮件卡片层级与固定状态槽位**（令牌定义在 `mobile/src/theme/tokens.ts`，对齐桌面端 `EmailCard` 家族设计语言并兼顾手机小屏扫读习惯）：
  - **无卡片边框与零抖动选中态**：普通邮件行与草稿行平时零边框，按压与多选选中采用左右内缩圆角底色（多选为 `1.5pt` 选中蓝描边 + 淡蓝底 + 头像翻转实心对勾），开启 `appearance.listDividers` 时在日期标题前后、列表末尾及选中行相邻处自动隐藏分割线；
  - **纯蓝点左列与克制字重层级**：最左侧 `12pt` 固定窄列仅放垂直居中的 `8pt` 未读蓝点（`unreadDot`，与头像圆心对齐）；右上角时间恒定使用安静的次级灰等宽数字（`tabular-nums`），不因未读变蓝或加粗；照顾手机户外快速扫读，仅未读发件人保留轻量半粗体（`600` vs 已读 `400`），主题统一保持常规字重；
  - **第 2 行主题行统一语序**：从左到右依次为 `[↩/↪ 已回复紫罗兰 / 已转发暖橙微箭头]` → `[⚡ 优先]` → `[★ 琥珀星标]` → `[● 最多 1 个本地标签淡色微胶囊 + +N]` → `单行主题` → `[📎 附件]` →（`previewLines === "none"` 时降级至此的验证码胶囊）→ 右边缘对齐时间的 `[✓ 翠绿离线完整圆勾]`；
  - **多账号标识与列表偏好联动**：联动共享 `appearance.mailboxLabel`（`name` 行内 `▎邮箱名` 默认、`bar` 左缘色条、`icon` 头像右下角带行底色细环的账号徽标，多选选中时自动隐去）、`appearance.listDensity` 与 `appearance.previewLines`，搜索时优先展示 `matchSnippet` 并高亮命中词；
  - **列表验证码一键复制胶囊**：唯一验证码已识别的非本机单封邮件在预览行首（`none` 时降级到主题行尾）以同级 `<Pressable>` 渲染 `[⧉ 482913]` 等宽微胶囊（包裹在按邮件 ID 隔离的 `FailureBoundary` 内，异步到达前 `200ms` 防误触），未读淡蓝、已读中性灰，点击直接复制并原地 `2s` 切换绿勾。
- **统一阅读区卡片流（单封与对话共构）**：阅读页采用 `palette.canvas` 画布上的单一纵向 `ScrollView`，主题区、本地标签芯片与圆角 `palette.surface` 消息卡片随内容一体滚动，滚动正文时完整释放全屏阅读视野。每张展开卡片由紧凑两行信头（点击收件人摘要展开 `From / Reply-To / To / Cc / Date / 账号·文件夹` 详情而不误收起对话卡）、合一柔和状态带（验证码一键复制与远程图片拦截提示合并收纳、无内容零占位）、与桌面端同源的 CSP `script-src 'sha256-...'` 哈希锁死测高与等比缩放隔离正文（`MailxBodyView autoHeight`：严禁执行任何不可信邮件脚本，仅放行静态宿主测高脚本并通过零权限原生桥回传高度；自动剥离 `100vh` 反馈循环、对常见固定宽度邮件按卡宽等比无裁切缩放、超宽表格降级为内层横向滚动，并在未触顶截断时禁用 `WKWebView` 根纵向滚动以消除与外层 `ScrollView` 的手势抢占，配合 `createMobileHeightGuard` 防震荡与按邮件/主题缓存高度；同一封邮件原地触发加载远程图片或切换正文深浅色时，延续上次高度并等新令牌准备完成后再释放旧令牌）及卡片内语义化附件列表构成。多封会话默认仅展开未读与当前/最新邮件并将并发活跃 WebView 上限控制在 4 张，长会话中间连续已读自动折叠为「展开中间 N 封邮件」胶囊；单封模式复归底部液态玻璃悬浮操作舱不重复堆叠回复按钮，多封对话展开卡在右下角提供紧凑纯图标就近回应入口。
- **阅读优先与错误提示**：阅读页所有附加功能（会话流、标签芯片、验证码横幅及后续翻译、AI 摘要等）必须各自包裹在 `FailureBoundary` 中，失败时仅隐藏自身并记录诊断日志，绝不影响信头、正文与附件基础阅读（见[阅读优先](reading-first.md)）。整区无法加载时居中展示原因与纯文本重试按钮；局部操作失败通过 `UndoToast` 或就近行内提示反馈。UI 骨架文本不可选中，邮件主题、信头地址、验证码与隔离 WebView 正文支持自由选中复制。

## 4. 单手触控布局与轻量动效基线

- **拇指热区与浮空操作舱**：高频阅读与批量整理动作下沉至屏幕底部单一连续悬浮胶囊（`GlassDockCapsule`，最多容纳 5 个纯图标按钮，其余低频动作收进最右侧 `···`）；收件箱左边缘（18dp）向右轻滑即可单手拉出 `FolderDrawer`；列表行支持左右滑动快捷操作并联动底部 5 秒 `UndoToast` 撤销条。
- **独立底部滑出搜索页（`/search`）**：点击主界面右上角 `🔍` 后以 `slide_from_bottom` 推入独立搜索页（顶部提供轻量把手支持下拉关闭，右侧圆形 `✕` 按钮一键退回），释放键盘上方全部阅读视野；下方一行纯短文本筛选胶囊（`全部邮件` / 当前视图、`未读`、`星标`、`有附件`），空状态展示本机最近搜索词并支持单条移除与一键清空，命中结果复用高亮 `MailRow` 与验证码一键复制；点进结果推入 `/email/[id]` 后，原生右滑返回完整保留搜索现场与滚动位置。
- **底部弹窗规范**：所有底部操作面板、目标文件夹选择（`MoveFolderModal`）与单选选择器必须复用 `mobile/src/components/BottomSheetModal.tsx`（全屏暗色遮罩独立淡入 `fade` 与底部卡片上滑 `slide` 解耦，附顶部把手支持下拉关闭、圆形浅底关闭按钮与可选副标题，并通过 `closeThen` 规避 iOS UIKit 双模态冲突），禁止直接使用原生 `<Modal transparent animationType="slide">` 或早期全屏 `pageSheet` 导致视觉割裂与遮罩硬切入。
- **折叠与展开动效与抽屉/顶栏统一交互**：抽屉分组、多账号子项与阅读页信头详情统一使用 `mobile/src/components/AnimatedCollapsible.tsx` 与 `AnimatedChevron`（UI 线程 180ms 展开 / 155ms 收起，展开完成后释放为 `height: auto`，并尊重系统“减少动态效果”偏好）。`FolderDrawer` 左上角使用深浅自适应的官方 `MailX` 纯矢量字标素材（`@mailx/branding-png/wordmark-*-512.png`，与启动页底部字标同源），延续桌面端 `#1037` 侧栏交互（账号行拆分为左侧独立折叠箭头与中间账号主体——点击账号主体一步直达该账号收件箱，已在收件箱时原地折叠/展开目录；折叠态下保持当前账号高亮；单次按视图键 `selectionKey` 自动展开，手动折叠不弹回；同步消费 `layout.accountOrder`、`sidebar.archivedPlacement`、分区顺序与折叠状态）。邮件列表顶栏不展示嘈杂的后台同步转圈图标（后台自动同步静默刷新，仅用户手动下拉刷新时由列表原生 `RefreshControl` 持续展示至当前范围账号本轮收信完成），通过自适应弹性居中避免窄屏/大字号下标题截断；在具备 2 个及以上可用远端账号的跨账号视图中，点击顶栏标题/范围副标题弹出 `BottomSheetModal` 单手快切「全部账号 ↔ 单账号」（对齐桌面端 `#951`）。

## 5. 设置与账号表单统一控件体系

移动端设置与邮箱账号管理统一采用 `mobile/src/components/settings/SettingsPrimitives.tsx` 提供的原生分组表单原语，配合原生两级导航栈（`/settings` → `/settings/[section]`、`/accounts` → `/accounts/add`）享受 iOS 边缘侧滑返回与 Android 返回手势，避免单页堆砌开关或玻璃胶囊泛滥：

- **一级菜单页（`mobile/app/settings/index.tsx`）不直接渲染表单开关**，仅按分组卡片展示导航项（图标 + 名称 + 右侧轻量当前值摘要 + `>` 箭头，组内行间不画 `1px` 分割线）：
  1. 顶部独立卡片：**邮箱账号**（显示已接入账号数 → `/accounts`）；
  2. **应用**分组：通用、网络、外观、同步与备份；
  3. **邮件**分组：收信、发信、增强、隐私与安全；
  4. 底部独立卡片：**关于**（显示版本号 → `/settings/about`，二级页以居中 MailX 品牌徽标卡呈现版本与本地数据库信息）。
- **二级设置页与账号表单原语规范**：
  - **分组卡片（`SettingsGroup`）**：组标题与解释文案置于 `18pt` 圆角 `palette.surface` 卡片之外（安静次级灰），卡片内不塞满大段说明文字与贯穿分割线；
  - **2–3 项短枚举（`SettingsSegmentedRow`）**：采用等宽凹槽分段控件（`surfaceMuted` 底槽 + `elevation: 0` 浮起选中滑块），替代卡片内零散的液态玻璃胶囊；
  - **4 项及以上枚举或富选项（`SettingsValueRow` + `SettingsPickerSheet`）**：卡片内呈现「左标题 + 右当前值与 `chevron-expand`」单行，点击弹出带内嵌托盘（`surfaceMuted`）、语义图标徽章、可选副标题与实心圆对勾/空心单选环的底部单选抽屉，彻底消灭卡片内横向截断滚动条；
  - **内联表单输入与账号列表（`FormTextFieldRow` + `ProviderLogoBadge`）**：淘汰早期 HTML 线框式输入框，采用固定左列标签 + 右侧无边框流畅输入；服务商 Logo 统一装入 `logoBadgeBg` 圆角方形衬底徽章（保存账号附加右下角标识色环点）；账号列表页点击整行直接进入该账号详情/编辑页，低频「验证连接」与高危「从本机移除此账号」统一收口在详情页底部。
- **严格排除桌面专属与未落地入口**：不展示开机自启、默认邮件客户端、关窗/托盘、分屏布局、键盘快捷键、本地 MCP 服务、桌面自动更新等桌面专属项；移动端尚未落地的能力（通知、此刻与 AI、翻译、联系人、OpenPGP 等）待功能实装后再按需开放菜单入口。
- **端到端加密同步与离线备份**：在「设置 → 同步与备份」接入共享 `e2ee_sync_*` 云同步与 `.mailxbak` 沙盒导出分享/文件选择恢复闭环，复用 `SettingsGroup`、`SettingsPickerSheet` 与 `BottomSheetModal`；剔除桌面专属 `gh` CLI 逻辑，保留自建端点明文 HTTP 风险确认与证书指纹固定，并在账号列表/编辑页对跨端同步落地的 OAuth / EWS / POP3 / 待补密 / 明文待确认账号做安全提示与只读保护。
- **发信与签名闭环**：写信页顶栏在回复 / 全部回复 / 转发草稿下支持点击标题原地切换模式并保留已输入正文；收件人输入空焦即推荐常用联系人，点击已添加芯片弹出 `BottomSheetModal` 支持复制、编辑、跨 To/Cc/Bcc 移动与移除；工具栏图片按钮通过 `BottomSheetModal` 区分「插入到正文（`cid:` 内嵌图，编辑器内即时预览且仅持久化 `<img src="cid:...">`）」与「作为附件添加」，配额条统一计入常规附件与内嵌图片总字节数；遗漏附件提醒提供「添加附件 / 仍然发送 / 取消」三项操作；附件条复用阅读页语义图标与缩略图、点击卡片可拉起系统原生预览；工具栏链接编辑与设置页签名管理均统一走 `BottomSheetModal` 与内嵌分组控件，且移动端编辑签名时自动识别并保护已有 HTML 源码或含图签名。
- **发件箱队列与状态确认**：发件箱列表自动去重已被重新入队的旧失败记录，错误提示与副本失败原因统一映射为本地化说明，点击卡片打开 `OutboxDetailSheet` 查看完整元数据、服务器回复、被拒绝收件人列表及草稿摘要，并支持立即发送、立即重试、撤销并编辑、取消定时发送、编辑并重发、重试已发送副本与删除；对连接中断后投递结果未知（`unknown`）的邮件，绝不自动重发，且「重新发送」必须经过明确防重复确认弹窗。
- **服务商预设、OAuth 登录与跨设备协议查看**：服务商列表内置 Outlook（个人 OAuth 2.0）、Microsoft 365（工作或学校 OAuth 2.0）与 Gmail（应用专用密码）等主流预设；Microsoft OAuth 采用“原生系统授权页（iOS `ASWebAuthenticationSession` / Android Custom Tabs + `mailx://oauth/callback`）为主 + RFC 8628 设备授权码为兜底”的双轨模式，支持新增账号及跨设备同步 OAuth 账号一键重新授权，卡片内操作按钮遵循纯短文本规范。密码类预设高级设置允许在加密传输（`SSL/TLS` / `STARTTLS`）间切换而不暴露明文或自签证书等自定义服务器危险选项；对跨设备同步而来的 OAuth / EWS / POP3 / Graph / 本地账号，详情页以只读分组清晰展示协议、授权状态、端点与网络路由，同时保护底层连接配置不被移动端改写。
