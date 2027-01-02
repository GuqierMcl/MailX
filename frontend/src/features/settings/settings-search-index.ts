import type { Capability } from '@/lib/host'
import type { ContactsTab } from './contacts-pane'
import type { SettingsSection } from './settings-sections'

/**
 * One searchable setting. `id` doubles as the `data-settings-anchor` rendered by
 * the matching control, and every visible text is an i18n key shared with that
 * control or its group — there is no separate copy of the wording here.
 */
export type SettingsSearchEntry = {
  id: string
  section: SettingsSection
  /** i18n key in the `settings` namespace; prefix another namespace with `ns:` (e.g. `updater:autoUpdate`). */
  labelKey: string
  descriptionKey?: string
  /** Extra aliases beyond the visible copy (search-only; both languages are welcome). */
  keywords?: string
  /** Entries reached through one of the contacts page tabs. */
  contactsTab?: ContactsTab
  /** Host capability required to render this setting (omitted on Web when unsupported). */
  capability?: Capability
  /** Follow the reading cache section when the host manages mail backups. */
  requiresReadingCache?: boolean
}

/**
 * The explicit setting-item index. It cannot be derived from rendered DOM (pages
 * load on demand), so a unit test enforces that every section is covered, every
 * key exists in both locale catalogs, and every anchor is rendered in source.
 */
export const SETTINGS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  // General
  { id: 'general.language', section: 'general', labelKey: 'language', descriptionKey: 'languageHint', keywords: 'locale interface language 语言 界面 語言 介面 言語 インターフェース' },
  { id: 'general.startupView', section: 'general', labelKey: 'startupView', descriptionKey: 'startupViewHint', keywords: 'startup start view 启动 启动时打开' },
  { id: 'general.autostart', section: 'general', labelKey: 'autostart', descriptionKey: 'autostartHint', keywords: 'login launch startup 开机 自启动 登录', capability: 'autostart' },
  { id: 'general.silentStart', section: 'general', labelKey: 'silentStart', descriptionKey: 'silentStartHint', keywords: 'silent background start 静默 启动', capability: 'autostart' },
  { id: 'general.defaultMail', section: 'general', labelKey: 'defaultMail', descriptionKey: 'defaultMailHint', keywords: 'mailto default mail handler 默认 邮件 客户端', capability: 'defaultMailClient' },
  { id: 'general.closeBehavior', section: 'general', labelKey: 'closeBehavior', descriptionKey: 'closeBehaviorHint', keywords: 'close window background quit 关闭 后台 退出', capability: 'appLifecycle' },
  { id: 'general.releaseUiInBackground', section: 'general', labelKey: 'releaseUiInBackground', descriptionKey: 'releaseUiInBackgroundHint', keywords: 'background memory 后台 释放 内存', capability: 'appLifecycle' },
  { id: 'general.linuxGraphicsCompatibility', section: 'general', labelKey: 'linuxGraphicsCompatibility', descriptionKey: 'linuxGraphicsCompatibilityHint', keywords: 'Linux WebKit Wayland DMA-BUF GPU rendering 图形兼容 渲染 显卡', capability: 'linuxGraphicsCompatibility' },
  { id: 'general.showMenuBarIcon', section: 'general', labelKey: 'showMenuBarIcon', descriptionKey: 'showMenuBarIconHint', keywords: 'menu bar tray 菜单栏', capability: 'appLifecycle' },
  { id: 'general.showMenuBarUnreadCount', section: 'general', labelKey: 'showMenuBarUnreadCount', descriptionKey: 'showMenuBarUnreadCountHint', keywords: 'menu bar unread count 菜单栏 未读', capability: 'appLifecycle' },
  { id: 'general.hideDock', section: 'general', labelKey: 'hideDock', descriptionKey: 'hideDockHint', keywords: 'dock cmd tab 程序坞', capability: 'appLifecycle' },
  { id: 'general.quitMailx', section: 'general', labelKey: 'quitMailx', descriptionKey: 'quitMailxHint', keywords: 'quit exit 退出', capability: 'appLifecycle' },

  // Network
  { id: 'network.mode', section: 'network', labelKey: 'networkModeLabel', keywords: 'proxy network route direct system 代理 网络 路由 直连 系统' },
  { id: 'network.proxyKind', section: 'network', labelKey: 'translationProxyType', keywords: 'proxy kind socks5 http 代理 类型' },
  { id: 'network.proxyHost', section: 'network', labelKey: 'translationProxyHost', keywords: 'proxy host server 代理 主机 地址' },
  { id: 'network.proxyPort', section: 'network', labelKey: 'translationProxyPort', keywords: 'proxy port 代理 端口' },
  { id: 'network.proxyUser', section: 'network', labelKey: 'translationProxyUser', descriptionKey: 'translationProxyUserDescription', keywords: 'proxy username auth 代理 用户 认证' },
  { id: 'network.imageProxyDns', section: 'network', labelKey: 'networkImageProxyLabel', descriptionKey: 'networkImageProxyDesc', keywords: 'image proxy dns 图片 代理 域名' },
  { id: 'network.accountsRoute', section: 'network', labelKey: 'networkAccountsLabel', keywords: 'accounts proxy 账号 代理 路由' },
  { id: 'network.translationRoute', section: 'network', labelKey: 'networkTranslationLabel', descriptionKey: 'translationNetworkDescription', keywords: 'translation proxy 翻译 代理 网络' },
  { id: 'network.aiRoute', section: 'network', labelKey: 'networkAiLabel', descriptionKey: 'aiNetworkDescription', keywords: 'ai proxy 人工智能 代理 网络' },
  { id: 'network.syncBackupRoute', section: 'network', labelKey: 'networkSyncBackupLabel', keywords: 'sync backup proxy 同步 备份 代理' },
  { id: 'network.syncRoutes', section: 'network', labelKey: 'syncBackup.catNetworkRoutes', descriptionKey: 'syncBackup.catNetworkRoutesDesc', keywords: 'cross device sync network routes 跨设备 同步 路由' },

  // Appearance
  { id: 'appearance.theme', section: 'appearance', labelKey: 'colorMode', keywords: 'theme dark light system color mode 主题 深色 浅色 颜色 模式' },
  { id: 'appearance.appIcon', section: 'appearance', labelKey: 'appIcon', keywords: 'app icon logo 图标' },
  { id: 'appearance.accent', section: 'appearance', labelKey: 'accent', keywords: 'accent color 主题色 强调色 颜色' },
  { id: 'appearance.windowTranslucency', section: 'appearance', labelKey: 'windowTranslucency', descriptionKey: 'windowTranslucencyHint', keywords: 'macOS glass blur vibrancy transparency 透明 毛玻璃 模糊', capability: 'windowTranslucency' },
  { id: 'appearance.mailTheme', section: 'appearance', labelKey: 'mailDarkMode', descriptionKey: 'mailDarkModeDescription', keywords: 'mail dark mode 邮件 深色 阅读' },
  { id: 'appearance.sidebar.motion', section: 'appearance', labelKey: 'sidebarMotionLabel', descriptionKey: 'sidebarMotionHint', keywords: 'sidebar motion animation 侧边栏 动效 动画' },
  { id: 'appearance.sidebar.folderStyle', section: 'appearance', labelKey: 'sidebarFolderStyleLabel', descriptionKey: 'sidebarFolderStyleHint', keywords: 'sidebar folder style 侧边栏 文件夹 层级 样式' },
  { id: 'appearance.sidebar.tagsSection', section: 'appearance', labelKey: 'sidebarShowTagsSection', descriptionKey: 'sidebarShowTagsSectionHint', keywords: 'sidebar tags 侧边栏 标签 分组' },
  { id: 'appearance.sidebar.order', section: 'appearance', labelKey: 'sidebarArrangementLabel', descriptionKey: 'sidebarArrangementHint', keywords: 'sidebar order arrange 侧边栏 顺序 排列 分区' },
  { id: 'appearance.readingMode', section: 'appearance', labelKey: 'readingMode', keywords: 'layout split single 阅读 布局 分屏 单栏' },
  { id: 'appearance.groupByDate', section: 'appearance', labelKey: 'groupByDate', keywords: 'group date 日期 分组' },
  { id: 'appearance.weekStartsOn', section: 'appearance', labelKey: 'weekStartsOn', keywords: 'week start monday sunday 每周 第一天 周首' },
  { id: 'appearance.listDensity', section: 'appearance', labelKey: 'listDensity', keywords: 'density compact comfortable 列表 密度 紧凑 宽松' },
  { id: 'appearance.listDividers', section: 'appearance', labelKey: 'listDividers', keywords: 'dividers 分割线' },
  { id: 'appearance.previewLines', section: 'appearance', labelKey: 'previewLines', keywords: 'preview lines 预览 行数' },
  { id: 'appearance.mailboxLabel', section: 'appearance', labelKey: 'mailboxLabel', keywords: 'mailbox label account bar icon 邮箱 名称 色条 图标' },
  { id: 'appearance.tagIndicator', section: 'appearance', labelKey: 'tagIndicator', descriptionKey: 'tagIndicatorDescription', keywords: 'tag indicator dot 标签 指示 标记' },
  { id: 'appearance.interfaceFontSize', section: 'appearance', labelKey: 'interfaceFontSize', descriptionKey: 'interfaceFontSizeDescription', keywords: 'interface font size zoom 界面 字号 字体 大小' },
  { id: 'appearance.interfaceFont', section: 'appearance', labelKey: 'interfaceFont', descriptionKey: 'fontHint', keywords: 'interface font family 界面 字体' },
  { id: 'appearance.mailFontSize', section: 'appearance', labelKey: 'mailFontSize', descriptionKey: 'mailFontSizeDescription', keywords: 'mail font size 邮件 字号 字体 大小' },
  { id: 'appearance.mailFont', section: 'appearance', labelKey: 'mailFont', descriptionKey: 'fontHint', keywords: 'mail font family 邮件 字体' },

  // Now
  { id: 'now.ambient', section: 'now', labelKey: 'nowAmbient', descriptionKey: 'nowAmbientDescription', keywords: 'ambient background motion 此刻 动态 背景' },
  { id: 'now.ambientScene', section: 'now', labelKey: 'nowAmbientScene', descriptionKey: 'nowAmbientSceneDescription', keywords: 'ambient scene 场景 背景' },
  { id: 'now.arrangement', section: 'now', labelKey: 'nowArrangement', descriptionKey: 'nowArrangementDescription', keywords: 'arrangement order 此刻 排列 顺序' },
  { id: 'now.modules', section: 'now', labelKey: 'nowModules', descriptionKey: 'nowModuleOrderHint', keywords: 'modules show hide reorder 模块 显隐 排序' },

  // Shortcuts
  { id: 'shortcuts.singleKey', section: 'shortcuts', labelKey: 'singleKeyShortcuts', descriptionKey: 'singleKeyShortcutsHint', keywords: 'single key shortcuts 单键 快捷键' },
  { id: 'shortcuts.list', section: 'shortcuts', labelKey: 'shortcutsList', keywords: 'keyboard shortcuts 快捷键 列表' },

  // Notifications
  { id: 'notifications.enabled', section: 'notifications', labelKey: 'notifyMe', keywords: 'notifications new mail 通知 新邮件' },
  { id: 'notifications.preview', section: 'notifications', labelKey: 'showPreview', descriptionKey: 'notificationPreviewHint', keywords: 'notification preview content privacy 通知 预览 内容 隐私' },
  { id: 'notifications.whenFocused', section: 'notifications', labelKey: 'whenFocused', keywords: 'notify focused window 前台 通知' },
  { id: 'notifications.scope', section: 'notifications', labelKey: 'notificationScope', descriptionKey: 'notificationScopeHint', keywords: 'scope all main list priority 范围 全部 主列表 优先' },
  { id: 'notifications.trayFlash', section: 'notifications', labelKey: 'trayFlash', descriptionKey: 'trayFlashHint', keywords: 'tray flash blink 托盘 闪烁', capability: 'trayFlash' },
  { id: 'notifications.actions', section: 'notifications', labelKey: 'notificationActions', descriptionKey: 'notificationActionsHint', keywords: 'notification actions quick actions 通知 操作 快捷', capability: 'systemNotification' },
  { id: 'notifications.sound', section: 'notifications', labelKey: 'sound', keywords: 'sound alert 声音 提示音', capability: 'systemNotification' },
  { id: 'notifications.test', section: 'notifications', labelKey: 'testNotification', descriptionKey: 'testNotificationHint', keywords: 'test notification 测试 通知' },
  { id: 'notifications.mutedSenders', section: 'notifications', labelKey: 'mutedSendersRow', descriptionKey: 'mutedSendersEmptyHint', keywords: 'muted senders silence 静音 发件人' },
  { id: 'notifications.remindersSystem', section: 'notifications', labelKey: 'remindersSystemNotification', descriptionKey: 'remindersSystemNotificationHint', keywords: 'reminders system notification 提醒 系统 通知' },
  { id: 'notifications.remindersBanner', section: 'notifications', labelKey: 'remindersInAppBanner', descriptionKey: 'remindersInAppBannerHint', keywords: 'reminder banner 提醒 横幅' },
  { id: 'notifications.remindersTrayFlash', section: 'notifications', labelKey: 'remindersTrayFlash', descriptionKey: 'remindersTrayFlashHint', keywords: 'reminder tray flash 提醒 托盘 闪烁', capability: 'trayFlash' },
  { id: 'notifications.byAccount', section: 'notifications', labelKey: 'byAccount', descriptionKey: 'byAccountDescription', keywords: 'mute account 按账号 静音' },
  { id: 'notifications.badgeShow', section: 'notifications', labelKey: 'appBadgeShow', descriptionKey: 'appBadgeHint', keywords: 'app badge unread dock taskbar 角标 未读 图标' },
  { id: 'notifications.badgeReminders', section: 'notifications', labelKey: 'appBadgeIncludeReminders', descriptionKey: 'appBadgeIncludeRemindersHint', keywords: 'badge reminders 角标 提醒' },
  { id: 'notifications.badgeAccounts', section: 'notifications', labelKey: 'appBadgeAccounts', descriptionKey: 'appBadgeAccountsDescription', keywords: 'badge accounts 角标 账号' },

  // Diagnostics
  { id: 'diagnostics.overview', section: 'diagnostics', labelKey: 'diagnosticsPage.overviewTitle', descriptionKey: 'diagnosticsPage.overviewDescription', keywords: 'diagnostic logs debug 诊断 日志' },
  { id: 'diagnostics.export', section: 'diagnostics', labelKey: 'diagnosticsPage.exportLabel', descriptionKey: 'diagnosticsPage.exportDescription', keywords: 'export logs 导出 日志' },
  { id: 'diagnostics.recent', section: 'diagnostics', labelKey: 'diagnosticsPage.recentTitle', keywords: 'recent errors 最近 错误' },
  { id: 'diagnostics.fields', section: 'diagnostics', labelKey: 'diagnosticsPage.fieldsTitle', keywords: 'log fields privacy 字段 隐私' },

  // Receiving
  { id: 'receiving.inboxView', section: 'receiving', labelKey: 'focusedInbox', descriptionKey: 'focusedInboxHint', keywords: 'inbox focused simple 收件箱 聚焦 简洁' },
  { id: 'receiving.unreadCountsMainListOnly', section: 'receiving', labelKey: 'unreadCountsMainListOnly', descriptionKey: 'unreadCountsMainListOnlyHint', keywords: 'unread count 未读 计数 主列表' },
  { id: 'receiving.syncInterval', section: 'receiving', labelKey: 'syncInterval', descriptionKey: 'syncIntervalDescription', keywords: 'sync interval check mail 检查 新邮件 频率 同步' },
  { id: 'receiving.syncWindow', section: 'receiving', labelKey: 'syncWindow', descriptionKey: 'syncWindowDescription', keywords: 'sync window history 同步 范围 历史' },
  { id: 'receiving.offlineWindow', section: 'receiving', labelKey: 'offlineWindow', descriptionKey: 'offlineWindowHint', keywords: 'offline cache window 离线 缓存 范围' },
  { id: 'receiving.offlineMarker', section: 'receiving', labelKey: 'offlineMarker', descriptionKey: 'offlineMarkerHint', keywords: 'offline marker icon 离线 标记' },
  { id: 'receiving.autoMarkAsRead', section: 'receiving', labelKey: 'autoMarkAsRead', descriptionKey: 'autoMarkAsReadHint', keywords: 'mark as read delay 自动 已读 延迟' },
  { id: 'receiving.markReadOnArchiveOrDelete', section: 'receiving', labelKey: 'markReadOnArchiveOrDelete', descriptionKey: 'markReadOnArchiveOrDeleteHint', keywords: 'mark read archive delete 已读 归档 删除' },
  { id: 'receiving.autoGroupSenders', section: 'receiving', labelKey: 'autoGroupSenders', descriptionKey: 'autoGroupSendersHint', keywords: 'auto group sender contact bundle 自动 聚合 发件人 联系人 默认' },
  { id: 'receiving.conversationMode', section: 'receiving', labelKey: 'conversationMode', descriptionKey: 'conversationModeHint', keywords: 'conversation threading 对话 视图 聚合' },
  { id: 'receiving.subjectChangeThreading', section: 'receiving', labelKey: 'subjectChangeThreading', descriptionKey: 'subjectChangeThreadingHint', keywords: 'thread subject change 主题 变化 对话' },
  { id: 'receiving.conversationDeleteSent', section: 'receiving', labelKey: 'conversationDeleteSent', descriptionKey: 'conversationDeleteSentHint', keywords: 'delete conversation sent 删除 对话 已发送' },
  { id: 'receiving.threadOrder', section: 'receiving', labelKey: 'threadOrder', keywords: 'thread order newest oldest 对话 顺序' },
  { id: 'receiving.threadExpand', section: 'receiving', labelKey: 'threadExpand', descriptionKey: 'threadExpandHint', keywords: 'thread expand collapse 对话 展开' },
  { id: 'receiving.collapseLongThreads', section: 'receiving', labelKey: 'collapseLongThreads', descriptionKey: 'collapseLongThreadsHint', keywords: 'long thread collapse 长对话 折叠' },
  { id: 'receiving.foldQuotedReplies', section: 'receiving', labelKey: 'foldQuotedReplies', descriptionKey: 'foldQuotedRepliesHint', keywords: 'fold quoted replies show quoted text 引用 折叠 原文 展开' },
  { id: 'receiving.attachmentPosition', section: 'receiving', labelKey: 'attachmentPosition', keywords: 'attachment position above below 附件 位置' },
  { id: 'receiving.attachmentDisplay', section: 'receiving', labelKey: 'attachmentDisplay', keywords: 'attachment display full compact hover 附件 显示' },
  { id: 'receiving.downloadDirectory', section: 'receiving', labelKey: 'downloadDirectory', keywords: 'download folder directory save 下载 目录 保存', capability: 'downloadDirectory' },
  { id: 'receiving.askDownloadLocation', section: 'receiving', labelKey: 'askDownloadLocation', descriptionKey: 'askDownloadLocationHint', keywords: 'download ask location 下载 询问 位置', capability: 'downloadDirectory' },

  // Compose / sending
  { id: 'compose.senderAccount', section: 'compose', labelKey: 'senderAccount', descriptionKey: 'senderAccountDescription', keywords: 'sender from default account 发件 默认 账号' },
  { id: 'compose.openMode', section: 'compose', labelKey: 'composeOpenMode', descriptionKey: 'composeOpenModeDescription', keywords: 'compose window floating inline 写信 打开 窗口' },
  { id: 'compose.collapseHeader', section: 'compose', labelKey: 'composeCollapseHeader', descriptionKey: 'composeCollapseHeaderDescription', keywords: 'compose header collapse 写信 信头 折叠' },
  { id: 'compose.undo', section: 'compose', labelKey: 'undo', descriptionKey: 'undoDescription', keywords: 'undo send 撤销 发送' },
  { id: 'compose.autoSaveContacts', section: 'compose', labelKey: 'composeAutoSaveContacts', descriptionKey: 'composeAutoSaveContactsDescription', keywords: 'save contacts 自动 保存 联系人' },
  { id: 'compose.signatures', section: 'compose', labelKey: 'signaturesList', keywords: 'signature 签名' },
  { id: 'compose.signatures.newMail', section: 'compose', labelKey: 'signaturesNewMail', keywords: 'signature new mail 签名 新邮件' },
  { id: 'compose.signatures.replyForward', section: 'compose', labelKey: 'signaturesReplyForward', keywords: 'signature reply forward 签名 回复 转发' },
  { id: 'compose.signatures.divider', section: 'compose', labelKey: 'signaturesDivider', descriptionKey: 'signaturesDividerDescription', keywords: 'signature divider 签名 分隔线' },
  { id: 'compose.templates', section: 'compose', labelKey: 'templates', descriptionKey: 'templatesDescription', keywords: 'template 模板' },
  { id: 'compose.templatesAccounts', section: 'compose', labelKey: 'templatesAccounts', descriptionKey: 'templatesAccountsDescription', keywords: 'template accounts 模板 账号' },

  // Contacts / rules
  { id: 'contacts.incoming', section: 'contacts', labelKey: 'contactsTabIncoming', contactsTab: 'incoming', keywords: 'rules incoming 规则 收信' },
  { id: 'contacts.priority', section: 'contacts', labelKey: 'contactsTabPriority', contactsTab: 'priority', keywords: 'priority senders 优先 发件人' },
  { id: 'contacts.categories', section: 'contacts', labelKey: 'contactsTabCategories', contactsTab: 'categories', keywords: 'sender categories 发件人 分类' },
  { id: 'contacts.grouped', section: 'contacts', labelKey: 'contactsTabGrouped', contactsTab: 'grouped', keywords: 'grouped conversations 聚合 对话' },
  { id: 'contacts.muted', section: 'contacts', labelKey: 'contactsTabMuted', contactsTab: 'muted', keywords: 'muted block notifications 静音 通知' },
  { id: 'contacts.blocked', section: 'contacts', labelKey: 'contactsTabBlocked', contactsTab: 'blocked', keywords: 'blocked senders 屏蔽 发件人' },

  // Mail enhancements
  { id: 'mailEnhancements.quickReply', section: 'mailEnhancements', labelKey: 'quickReplyBar', descriptionKey: 'quickReplyBarHint', keywords: 'quick reply 快速 回复' },
  { id: 'mailEnhancements.swipeLeft', section: 'mailEnhancements', labelKey: 'swipeLeft', keywords: 'swipe left 左滑 滑动' },
  { id: 'mailEnhancements.swipeRight', section: 'mailEnhancements', labelKey: 'swipeRight', keywords: 'swipe right 右滑 滑动' },
  { id: 'mailEnhancements.resurface', section: 'mailEnhancements', labelKey: 'resurfaceOverdueWatchInInbox', descriptionKey: 'resurfaceOverdueWatchInInboxHint', keywords: 'watch overdue follow up 关注 回复 逾期 收件箱' },
  { id: 'mailEnhancements.actionItems', section: 'mailEnhancements', labelKey: 'detectActionItems', descriptionKey: 'detectActionItemsHint', keywords: 'action items todos 待办 识别' },
  { id: 'mailEnhancements.verificationCodes', section: 'mailEnhancements', labelKey: 'autoCopyVerificationCodes', descriptionKey: 'autoCopyVerificationCodesHint', keywords: 'verification code copy 验证码 复制' },
  { id: 'mailEnhancements.markVerificationRead', section: 'mailEnhancements', labelKey: 'markVerificationMailReadAfterCopy', descriptionKey: 'markVerificationMailReadAfterCopyHint', keywords: 'verification code read 验证码 已读' },
  { id: 'mailEnhancements.trashVerification', section: 'mailEnhancements', labelKey: 'trashVerificationMailAfterCopy', descriptionKey: 'trashVerificationMailAfterCopyHint', keywords: 'verification code trash 验证码 删除' },

  // Translation
  { id: 'translation.provider', section: 'translation', labelKey: 'translationServiceLabel', descriptionKey: 'translationServiceDescription', keywords: 'translation provider service 翻译 服务' },
  { id: 'translation.model', section: 'translation', labelKey: 'translationModel', descriptionKey: 'translationModelDescription', keywords: 'translation model ai 翻译 模型' },
  { id: 'translation.key', section: 'translation', labelKey: 'translationKey', descriptionKey: 'translationKeyDescription', keywords: 'translation api key 翻译 密钥' },
  { id: 'translation.region', section: 'translation', labelKey: 'translationRegion', descriptionKey: 'translationRegionDescription', keywords: 'translation region azure 翻译 区域' },
  { id: 'translation.test', section: 'translation', labelKey: 'translationTest', descriptionKey: 'translationTestDescription', keywords: 'translation test connection 翻译 测试' },
  { id: 'translation.network', section: 'translation', labelKey: 'translationNetwork', keywords: 'translation proxy network 翻译 网络 代理' },
  { id: 'translation.target', section: 'translation', labelKey: 'translationTarget', keywords: 'translation target language 翻译 目标 语言' },
  { id: 'translation.quotes', section: 'translation', labelKey: 'translationQuotes', keywords: 'translation quotes 翻译 引用' },
  { id: 'translation.comparisonLayout', section: 'translation', labelKey: 'translationComparisonLayout', descriptionKey: 'translationComparisonLayoutDescription', keywords: 'translation comparison layout 翻译 对照 布局' },
  { id: 'translation.comparisonStyle', section: 'translation', labelKey: 'translationComparisonStyle', descriptionKey: 'translationComparisonStyleDescription', keywords: 'translation comparison style 翻译 对照 样式' },
  { id: 'translation.suggest', section: 'translation', labelKey: 'translationSuggest', descriptionKey: 'translationSuggestDescription', keywords: 'translation suggest 翻译 提示' },
  { id: 'translation.never', section: 'translation', labelKey: 'translationNever', descriptionKey: 'translationNeverDescription', keywords: 'translation never 翻译 从不' },
  { id: 'translation.always', section: 'translation', labelKey: 'translationAlways', descriptionKey: 'translationAlwaysDescription', keywords: 'translation always 翻译 总是' },
  { id: 'translation.saved', section: 'translation', labelKey: 'translationSaved', descriptionKey: 'translationSavedDescription', keywords: 'translation cache saved 翻译 缓存' },

  // AI / assistant
  { id: 'ai.providers', section: 'ai', labelKey: 'aiProviders', keywords: 'ai provider connection 人工智能 服务商 连接' },
  { id: 'ai.modelsThinking', section: 'ai', labelKey: 'aiModelsAndThinking', keywords: 'ai models thinking reasoning 人工智能 模型 思考' },
  { id: 'ai.defaultModel', section: 'ai', labelKey: 'aiDefaultModel', keywords: 'ai default model 人工智能 默认 模型' },
  { id: 'ai.assistantModel', section: 'ai', labelKey: 'assistantModel', descriptionKey: 'assistantModelDescription', keywords: 'ai assistant model 助手 模型' },
  { id: 'ai.summaryModel', section: 'ai', labelKey: 'summaryModel', descriptionKey: 'summaryModelDescription', keywords: 'ai summary model 摘要 模型' },
  { id: 'ai.translationModel', section: 'ai', labelKey: 'aiTranslationModel', descriptionKey: 'translationModelDescription', keywords: 'ai translation model 翻译 模型' },
  { id: 'ai.advanced', section: 'ai', labelKey: 'aiAdvanced', keywords: 'ai advanced 人工智能 高级' },
  { id: 'ai.route', section: 'ai', labelKey: 'translationNetwork', keywords: 'ai proxy route 人工智能 网络 代理' },
  { id: 'ai.catalog', section: 'ai', labelKey: 'aiCatalogLabel', keywords: 'ai model catalog 人工智能 模型 目录' },
  { id: 'ai.enabled', section: 'ai', labelKey: 'assistantEnabled', descriptionKey: 'assistantEnabledDescription', keywords: 'ai assistant enabled 人工智能 助手 启用' },
  { id: 'ai.summaryAuto', section: 'ai', labelKey: 'assistantAutoSummary', descriptionKey: 'assistantAutoSummaryDescription', keywords: 'ai summary auto 摘要 自动' },
  { id: 'ai.organize', section: 'ai', labelKey: 'assistantOrganize', descriptionKey: 'assistantOrganizeDescription', keywords: 'ai organize permissions 整理 权限' },
  { id: 'ai.aiDrafts', section: 'ai', labelKey: 'assistantAiDrafts', descriptionKey: 'assistantAiDraftsDescription', keywords: 'ai drafts permissions 草稿 权限' },
  { id: 'ai.send', section: 'ai', labelKey: 'assistantSend', keywords: 'ai send permissions 发送 权限' },
  { id: 'ai.instructions', section: 'ai', labelKey: 'assistantInstructions', descriptionKey: 'assistantInstructionsDescription', keywords: 'ai instructions custom 指令 自定义' },
  { id: 'ai.readHtml', section: 'ai', labelKey: 'assistantReadHtml', descriptionKey: 'assistantReadHtmlDescription', keywords: 'ai read html 正文 读取' },
  { id: 'ai.saveHistory', section: 'ai', labelKey: 'assistantSaveHistory', descriptionKey: 'assistantSaveHistoryDescription', keywords: 'ai history 历史 记录' },
  { id: 'ai.accounts', section: 'ai', labelKey: 'assistantAccounts', descriptionKey: 'assistantAccountsDescription', keywords: 'ai accounts 账号 范围' },

  // MCP
  { id: 'mcp.enabled', section: 'mcp', labelKey: 'mcpEnable', keywords: 'mcp server enable 启用 服务' },
  { id: 'mcp.allowTrash', section: 'mcp', labelKey: 'mcpAllowTrash', descriptionKey: 'mcpAllowTrashHint', keywords: 'mcp trash delete 删除 回收站' },
  { id: 'mcp.clients', section: 'mcp', labelKey: 'mcpClients', descriptionKey: 'mcpClientsHint', keywords: 'mcp clients config 客户端 配置', capability: 'nativeMcpAgentSetup' },

  // Sync & backup
  { id: 'syncBackup.backupAll', section: 'syncBackup', labelKey: 'syncBackup.backupAllLabel', descriptionKey: 'syncBackup.backupAllDesc', keywords: 'backup restore export 备份 恢复 导出' },
  { id: 'syncBackup.cloudSync', section: 'syncBackup', labelKey: 'syncBackup.cloudSyncSection', keywords: 'cloud sync server 云同步 服务器 同步' },
  { id: 'syncBackup.server', section: 'syncBackup', labelKey: 'syncBackup.serverLabel', keywords: 'webdav s3 github gist gitee gitea gitlab cnb switch provider disconnect 切换 存储 断开 同步' },
  { id: 'syncBackup.autoSync', section: 'syncBackup', labelKey: 'syncBackup.autoSyncShortLabel', descriptionKey: 'syncBackup.autoSyncShortDesc', keywords: 'auto sync 自动 同步' },
  { id: 'syncBackup.syncActions', section: 'syncBackup', labelKey: 'syncBackup.syncRowLabel', keywords: 'sync now restore from remote 立即同步 从远端恢复' },
  { id: 'syncBackup.security', section: 'syncBackup', labelKey: 'syncBackup.securityRowLabel', descriptionKey: 'syncBackup.securityRowDesc', keywords: 'recovery key 24 words passphrase forgot reset change lock 恢复密钥 24词 忘记 同步密码 重设 修改 锁定' },
  { id: 'syncBackup.categories', section: 'syncBackup', labelKey: 'syncBackup.categoriesSection', keywords: 'sync categories 同步 内容 分类' },
  { id: 'syncBackup.catAccounts', section: 'syncBackup', labelKey: 'syncBackup.catAccounts', descriptionKey: 'syncBackup.catAccountsDesc', keywords: 'sync accounts order folder role pin sent 同步 账号 排序 文件夹 置顶 角色 已发送' },
  { id: 'syncBackup.catContacts', section: 'syncBackup', labelKey: 'syncBackup.catContacts', descriptionKey: 'syncBackup.catContactsDesc', keywords: 'sync contacts address book group aggregation suppression 同步 联系人 通讯录 分组 聚合 补全 隐藏' },
  { id: 'syncBackup.catOrganize', section: 'syncBackup', labelKey: 'syncBackup.catOrganize', descriptionKey: 'syncBackup.catOrganizeDesc', keywords: 'sync organize categories rules tags message tag 同步 整理 分类 规则 标签 打标' },
  { id: 'syncBackup.catComposeAssets', section: 'syncBackup', labelKey: 'syncBackup.catComposeAssets', descriptionKey: 'syncBackup.catComposeAssetsDesc', keywords: 'sync compose signatures templates 同步 写信 签名 模板' },
  { id: 'syncBackup.catPreferences', section: 'syncBackup', labelKey: 'syncBackup.catPreferences', descriptionKey: 'syncBackup.catPreferencesDesc', keywords: 'sync preferences settings sidebar profiles now ambient muted 同步 偏好 设置 侧栏 空间 此刻 静音' },
  { id: 'syncBackup.catOpenpgp', section: 'syncBackup', labelKey: 'syncBackup.catOpenpgp', descriptionKey: 'syncBackup.catOpenpgpDesc', keywords: 'sync openpgp pgp public key encryption 同步 加密 公钥 密钥' },
  { id: 'syncBackup.catSecrets', section: 'syncBackup', labelKey: 'syncBackup.catSecrets', descriptionKey: 'syncBackup.catSecretsDesc', keywords: 'sync secrets credentials password api key openpgp secret key 同步 密码 凭据 私钥 密钥' },
  { id: 'syncBackup.catNetworkRoutes', section: 'syncBackup', labelKey: 'syncBackup.catNetworkRoutes', descriptionKey: 'syncBackup.catNetworkRoutesDesc', keywords: 'sync network routes proxy 同步 网络 路由' },
  { id: 'syncBackup.catOfflineCache', section: 'syncBackup', labelKey: 'syncBackup.catOfflineCache', descriptionKey: 'syncBackup.catOfflineCacheDesc', keywords: 'sync offline cache window 同步 离线 缓存 范围' },
  { id: 'syncBackup.route', section: 'syncBackup', labelKey: 'syncBackup.networkDisclosureTitle', keywords: 'sync backup proxy route 同步 备份 网络 代理' },

  // Categories, tags, local folders, offline storage
  { id: 'categories.list', section: 'categories', labelKey: 'categoriesGroupTitle', descriptionKey: 'categoriesDescription', keywords: 'categories create reorder delete 分类 新建 排序 删除' },
  { id: 'tags.list', section: 'tags', labelKey: 'tagsGroupTitle', descriptionKey: 'tagsDescription', keywords: 'tags create reorder delete 标签 新建 排序 删除' },
  { id: 'localFolders.list', section: 'localFolders', labelKey: 'localFoldersList', descriptionKey: 'localFoldersDescription', keywords: 'local folders archive import export 本机 文件夹 导入 导出' },
  { id: 'offlineStorage.location', section: 'offlineStorage', labelKey: 'storageLocationTitle', descriptionKey: 'storageLocationDescription', keywords: 'storage location data directory 存储 位置 数据 目录', capability: 'storageLocation' },
  { id: 'offlineStorage.reading', requiresReadingCache: true, section: 'offlineStorage', labelKey: 'offlineWindow', keywords: '预取 阅读缓存 离线 范围 offline window prefetch cache', capability: 'mailBackups' },
  { id: 'offlineStorage.backups', section: 'offlineStorage', labelKey: 'mailStorageNav', keywords: '备份设置 备份库 立即备份 自动备份 全选邮箱 自建文件夹 备份范围 备份文件夹 mail backup library automatic folders mailboxes', capability: 'mailBackups' },
  { id: 'offlineStorage.total', requiresReadingCache: true, section: 'offlineStorage', labelKey: 'offlineStorageTotal', descriptionKey: 'offlineStorageMessages', keywords: 'offline storage size 离线 存储 空间' },
  { id: 'offlineStorage.folders', requiresReadingCache: true, section: 'offlineStorage', labelKey: 'offlineStorageFolders', keywords: 'offline folders clear 离线 文件夹 清除' },
  { id: 'offlineStorage.syncOfflineCache', section: 'offlineStorage', labelKey: 'syncBackup.catOfflineCache', descriptionKey: 'syncBackup.catOfflineCacheDesc', keywords: 'offline sync cross device cache window 离线 跨设备 同步 缓存 范围' },

  // Privacy, encryption
  { id: 'security.remoteImages', section: 'security', labelKey: 'remoteImages', descriptionKey: 'remoteImagesDescription', keywords: 'remote images privacy 网络 图片 隐私' },
  { id: 'security.avatars', section: 'security', labelKey: 'avatars', descriptionKey: 'avatarsDescription', keywords: 'sender avatars 发件人 头像' },
  { id: 'security.savedImages', section: 'security', labelKey: 'savedImages', keywords: 'image cache clear 图片 缓存 清除' },
  { id: 'security.trustedImageSources', section: 'security', labelKey: 'trustedImageSources', descriptionKey: 'trustedImageSourcesDescription', keywords: 'trusted images senders domains 信任 图片 发件人 域名' },
  { id: 'encryption.personalKeys', section: 'encryption', labelKey: 'openpgpPersonalKeys', descriptionKey: 'openpgpPersonalKeysDescription', keywords: 'openpgp pgp encryption keys 加密 密钥 个人' },
  { id: 'encryption.keyManager', section: 'encryption', labelKey: 'openpgpKeyManager', descriptionKey: 'openpgpKeyManagerDescription', keywords: 'openpgp pgp keys generate import 加密 密钥 管理' },

  // Web account & security (self-hosted Web only)
  { id: 'webAccount.identity', section: 'webAccount', labelKey: 'webAccountIdentityGroup', keywords: 'account identity sign out 账号 身份 退出登录' },
  { id: 'webAccount.currentSession', section: 'webAccount', labelKey: 'webCurrentSession', keywords: 'session expires 当前 会话 过期' },
  { id: 'webAccount.password', section: 'webAccount', labelKey: 'webPasswordPlaceholder', keywords: 'password change 密码 修改' },
  { id: 'webAccount.totp', section: 'webAccount', labelKey: 'webTotpSectionTitle', keywords: 'totp 2fa two factor authenticator 两步验证 动态码' },
  { id: 'webAccount.otherSessions', section: 'webAccount', labelKey: 'webActiveSessions', keywords: 'other sessions devices sign out IP 其他 活跃会话 设备 备注 退出' },
  { id: 'webAccount.history', section: 'webAccount', labelKey: 'webHistoryTitle', keywords: 'sign-in login history IP 登录 记录 历史 失败' },

  // Self-hosted server instance (self-hosted Web only)
  { id: 'server.exports', section: 'server', labelKey: 'exports.title', keywords: 'NAS attachment exports 共享目录 附件 转存' },
  { id: 'server.exports.folder', section: 'server', labelKey: 'exports.default', keywords: 'default folder migration 默认目录 迁移' },
  { id: 'server.exports.directories', section: 'server', labelKey: 'exports.directories', keywords: 'favorite directories 常用目录 收藏 新建目录' },
  { id: 'server.exports.jobs', section: 'server', labelKey: 'exports.jobs', keywords: 'jobs tasks history retry 历史 任务 重试' },
  { id: 'server.exports.files', section: 'server', labelKey: 'exports.manage', keywords: 'files storage 转存文件 保存位置' },
  { id: 'server.exports.method', section: 'server', labelKey: 'exports.method', keywords: 'hard links independent copies storage method 硬链接 独立副本 保存方式' },
  { id: 'server.runtime', section: 'server', labelKey: 'webServer.runtime', keywords: 'instance runtime status master key body origin 实例 运行 状态 主密钥' },
  { id: 'server.publicOrigin', section: 'server', labelKey: 'webServer.publicOrigin', descriptionKey: 'webServer.publicHint', keywords: 'public origin domain url 访问 地址 域名 主站' },
  { id: 'server.trustedProxies', section: 'server', labelKey: 'webServer.trustedProxies', descriptionKey: 'webServer.proxyHint', keywords: 'trusted reverse proxy 受信任 反向 代理' },
  { id: 'server.oidc', section: 'server', labelKey: 'webOidc.title', keywords: 'oidc sso login identity 单点登录 外部 身份 绑定' },
  { id: 'server.remoteMcp', section: 'server', labelKey: 'webRemoteMcpCapability', descriptionKey: 'webMcp.hint', keywords: 'remote mcp oauth dcr 远程 授权' },
  { id: 'server.privateOutbound', section: 'server', labelKey: 'webPrivateOutboundCapability', descriptionKey: 'webServer.privateHint', keywords: 'private network outbound hosts 内网 私网 出站' },
  { id: 'server.customProxies', section: 'server', labelKey: 'webCustomProxiesCapability', descriptionKey: 'webServer.customHint', keywords: 'custom proxy allow 自定义 代理' },
  { id: 'server.updates', section: 'server', labelKey: 'webServer.check', descriptionKey: 'webServer.checkHint', keywords: 'update check version 更新 检查 版本' },

  // About
  { id: 'about.updates', section: 'about', labelKey: 'aboutPage.updates', keywords: 'software updates version 软件 更新 版本' },
  { id: 'about.autoUpdate', section: 'about', labelKey: 'updater:autoUpdate', descriptionKey: 'updater:autoUpdateDescription', keywords: 'automatic updates 自动 更新', capability: 'inAppUpdate' },
  { id: 'about.updateSource', section: 'about', labelKey: 'updater:source', descriptionKey: 'updater:sourceDescription', keywords: 'update source mirror 更新 源 镜像', capability: 'inAppUpdate' },
  { id: 'about.github', section: 'about', labelKey: 'aboutPage.github.title', descriptionKey: 'aboutPage.github.description', keywords: 'source code github 源码 仓库' },
  { id: 'about.bug', section: 'about', labelKey: 'aboutPage.bug.title', descriptionKey: 'aboutPage.bug.description', keywords: 'report bug issue problem 问题 反馈 报告' },
  { id: 'about.feature', section: 'about', labelKey: 'aboutPage.feature.title', descriptionKey: 'aboutPage.feature.description', keywords: 'feature request suggest idea 建议 功能' },
  { id: 'about.releases', section: 'about', labelKey: 'aboutPage.releases.title', descriptionKey: 'aboutPage.releases.description', keywords: 'release notes changelog 发布 更新日志' },
  { id: 'about.diagnostics', section: 'about', labelKey: 'aboutPage.diagnostics.title', descriptionKey: 'aboutPage.diagnostics.description', keywords: 'diagnostic logs 诊断 日志', capability: 'diagnosticLogs' },
  { id: 'about.replayOnboarding', section: 'about', labelKey: 'aboutPage.replayOnboarding.title', descriptionKey: 'aboutPage.replayOnboarding.description', keywords: 'onboarding welcome guide 欢迎 引导 新手' },
]
