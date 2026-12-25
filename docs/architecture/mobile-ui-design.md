# 移动端界面设计语言：双端原生质感与极简触控

状态：**Accepted；第一阶段已在 iOS 与 Android 双端落地（未发布 / 测试中）**。此文定义 MailX 移动端（iOS 与 Android）的界面风格、双端自适应材质与单屏触控规范；与桌面端[界面设计语言](ui-design.md)共享品牌基因，新增或修改移动端界面时以此文为准。与实际代码冲突时以代码和测试为准，新的明确设计优先于本文，更新时同步修订。

## 1. 双端材质规范：一套语义原语，两端原生质感

移动端界面统一通过 `mobile/src/components/glass/GlassPrimitives.tsx` 提供的语义原语构建交互控件（`GlassButton`、`GlassPillGroup`、`GlassDockCapsule`、`GlassDockAction`、`GlassSurface`），业务页面**禁止手写裸 `<Pressable>` 拼装按钮外观**。双端视觉差异集中在原语层自动适配，保持业务代码纯净：

| 控件层级 | iOS 26+（`supportsNativeLiquidGlass()`） | iOS < 26 回退 | Android |
| --- | --- | --- | --- |
| **导航与工具栏按钮**（`variant="nav"`） | 原生 `<GlassView isInteractive>` 液态玻璃圆钮，相邻控件包在 `<GlassContainer>` 中共享折光高光 | 轻量毛玻璃/按压底色 | 无边框幽灵圆形图标按钮，按压时呈现柔和实色底（`controlBg`） |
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
   - **顶栏与原生导航栏**：`☰`（打开抽屉）、`🔍`（搜索）、`←`（收起抽屉 / 返回）、`✕`（关闭弹窗 / 退出多选）、`+`（邮箱账号页添加账号）、`⚙`（设置）、`✓✓`（当前视图全部标为已读）、`···`（更多操作）、`✉️`（标为已读/未读）、`☆`（星标）、写信页右上角实心品牌色圆形发送按钮（`paper-plane`）。
   - **浮空与行内局部动作**：右下角写信 FAB（`pencil-outline`）、阅读页与多选模式底部单胶囊 5 图标悬浮舱（`GlassDockCapsule`）、验证码横幅复制按钮（`copy-outline` → 成功后变 `checkmark`）、账号卡片行内操作（`shield-checkmark-outline` 验证连接、`create-outline` 编辑、`trash-outline` 删除）、附件卡片分享按钮、草稿与发件箱删除按钮。
   - **无障碍与触控热区铁律**：所有纯图标按钮必须提供准确的本地化 `accessibilityLabel`；紧凑尺寸（`36×36pt`）必须通过 `hitSlop` 补足，保证实际点击热区不小于 `44×44pt`。
2. **兜底纯短文本（Text-Only，只传 `label` 不传静态装饰 `icon`）**：仅当单个图标无法无歧义表达含义时使用简短文字，例如筛选与设置分段项（`全部 / 未读 · N`、语言/主题选项）、多选顶栏右侧 `全选`、搜索栏 `取消`、表单与状态恢复动作（`添加账号`、`验证连接`、`保存`、`重试`、`刷新`、`加载`、`撤销`、发件箱队列处理动作）。去掉按钮文字前纯装饰性的静态小图标（如 `✓ 保存` → `保存`、`🔄 重试` → `重试`、`+ 添加账号` → `添加账号`）；异步执行中的 `ActivityIndicator` 加载转圈属于状态反馈，可保留。
3. **唯一允许「图标 + 文字」的场景**：纵向导航与菜单列表行（左侧抽屉 `FolderDrawer` 的视图与账号行、`BottomSheetModal` 的底部更多菜单行、设置页跳转入口行）。高频外露按钮保持纯图标极简，低频动作收进 `···` 底部菜单以“图标 + 文字”消除理解成本。

## 3. 延续桌面端的 MailX 家族基因

- **无贯穿分割线**：延续桌面端[不用分割线](ui-design.md#不用分割线)原则——顶栏、筛选栏、阅读区信头、状态提示条（验证码、远程图片）、附件卡片与抽屉分组之间靠留白与柔和表面色阶（`canvas` / `surface` / `surfaceMuted`）区分，不画贯穿式 `1px` 分隔线。邮件列表行间细线仅在用户开启 `appearance.listDividers` 时按设置显示；表单输入控件与写信收件人字段行允许保留轻量边框或底线。
- **统一语义色与固定状态槽位**（令牌定义在 `mobile/src/theme/tokens.ts`）：
  - 邮件行最左侧为固定窄槽位：未读使用固定蓝色圆点（`unreadDot`），已回复（`↩`，低饱和紫罗兰 `repliedViolet`）与已转发（`↪`，低饱和暖橙 `forwardedOrange`）锚定在未读点正下方固定位置，状态切换不引起布局抖动；
  - 星标使用琥珀黄（`starAmber`）、归档使用青绿（`archiveTeal`）、离线完整使用翠绿圆勾（`offlineGreen`）；
  - 发件人头像使用 8 组确定性柔和粉彩色板（`mobile/src/lib/avatar.ts`），多账号视图通过账号竖向标识色条区分来源邮箱。
- **阅读优先与错误提示**：阅读页所有附加功能（会话切换条、验证码横幅及后续翻译、AI 摘要等）必须各自包裹在 `FailureBoundary` 中，失败时仅隐藏自身并记录诊断日志，绝不影响信头、正文与附件基础阅读（见[阅读优先](reading-first.md)）。整区无法加载时居中展示原因与纯文本重试按钮；局部操作失败通过 `UndoToast` 或就近行内提示反馈。UI 骨架文本不可选中，邮件主题、信头地址、验证码与隔离 WebView 正文支持自由选中复制。

## 4. 单手触控布局与轻量动效基线

- **拇指热区与浮空操作舱**：高频阅读与批量整理动作下沉至屏幕底部单一连续悬浮胶囊（`GlassDockCapsule`，最多容纳 5 个纯图标按钮，其余低频动作收进最右侧 `···`）；收件箱左边缘（18dp）向右轻滑即可单手拉出 `FolderDrawer`；列表行支持左右滑动快捷操作并联动底部 5 秒 `UndoToast` 撤销条。
- **底部弹窗规范**：所有底部操作面板与选择器必须复用 `mobile/src/components/BottomSheetModal.tsx`（全屏暗色遮罩独立淡入 `fade` 与底部卡片上滑 `slide` 解耦，附顶部把手支持下拉关闭，并通过 `closeThen` 规避 iOS UIKit 双模态冲突），禁止直接使用原生 `<Modal transparent animationType="slide">` 导致暗色遮罩上边缘硬切入。
- **折叠与展开动效**：抽屉分组、多账号子项与阅读页信头详情统一使用 `mobile/src/components/AnimatedCollapsible.tsx` 与 `AnimatedChevron`（UI 线程 180ms 展开 / 155ms 收起，展开完成后释放为 `height: auto`，并尊重系统“减少动态效果”偏好）。

## 5. 设置页两级导航结构

移动端设置对齐桌面端设置侧栏的分组心智，但采用原生两级导航栈（`/settings` → `/settings/[section]`），享受 iOS 边缘侧滑返回与 Android 返回手势，避免单页堆砌过多开关：

- **一级菜单页（`mobile/app/settings/index.tsx`）不直接渲染表单开关**，仅按分组卡片展示导航项（图标 + 名称 + 右侧轻量当前值摘要 + `>` 箭头，组内行间不画 `1px` 分割线）：
  1. 顶部独立卡片：**邮箱账号**（显示已接入账号数 → `/accounts`）；
  2. **应用**分组：通用、网络、外观；
  3. **邮件**分组：收信、发信、增强、隐私与安全；
  4. 底部独立卡片：**关于**（显示版本号 → `/settings/about`）。
- **严格排除桌面专属与未落地入口**：不展示开机自启、默认邮件客户端、关窗/托盘、分屏布局、键盘快捷键、本地 MCP 服务、桌面自动更新等桌面专属项；移动端尚未落地的能力（通知、此刻与 AI、翻译、联系人、OpenPGP、端到端同步等）待功能实装后再按需开放菜单入口。
