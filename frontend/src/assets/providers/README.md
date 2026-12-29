# 邮箱服务商图标

这里保存随前端打包的第三方服务商标识，用于识别用户选择的邮箱服务商；不属于 MailX 自有品牌，也不由 `branding/logo.svg` 派生。应用运行时不从服务商站点加载这些图标。

2026-10-30 起采用官方发布的原始素材：优先按实际格式保存本地原文件。保留完整图形、字形、配色、背景与长宽比例，不再提取部分数字、删去标识文字或使用 VTracer 描摹为 SVG。CSS 只做等比显示，不对图像重新着色。

## 选材和处理规范

本节是新增或替换服务商标识的维护规范，适用于应用界面和仓库文档中的服务商图标。MailX 自有品牌沿用 [branding/README.md](../../../../branding/README.md) 的源稿与生成流程。

### 官方来源与产品对应

- 优先选择服务商正式发布、适合目标尺寸的产品图标；可使用官方品牌素材页、产品官网实际引用的图片、favicon、manifest 或 CSS 内嵌图片。原生 PNG、JPEG、ICO 和静态 SVG 均可采用，不为统一格式强制转换成 SVG。
- 官网没有合适素材时，可使用由官网链接、且发布者身份与服务商一致的官方应用商店图标。记录完整来源链，不能只凭图片外观或文件名确认来源。
- 图标必须对应所标识的邮箱产品。集团标识、同公司其他软件和邮箱地址所属服务不自动互相替代；例如 QQ 即时通信、QQ 邮箱和 Foxmail 桌面客户端应分别识别。
- 不使用无官方来源证据的图标聚合站、个人重绘稿或第三方仓库副本。没有合适的官方素材时，先使用通用邮件图标配服务商名称；小尺寸不清晰时继续寻找官方紧凑版本，不自行简化原图。

### 保留原图

| 操作 | 规则 |
| --- | --- |
| 保存或提取 | 优先保留官方文件字节。CSS 内嵌图只解码 Base64；精灵图只提取官网样式明确指定的完整图标区域，不能自行截取其中的数字、文字或图案。 |
| 格式转换 | 仅在工程需要时做忠实的栅格解码或无损编码，例如 JPEG / ICO 转 PNG；保留原尺寸、全部像素、透明度与已有色彩配置，核对解码后内容一致，记录原文件和结果的哈希。格式转换不能用于重设计。 |
| 界面适配 | 使用 `object-contain` 等比显示整张图片，留白和账号颜色放在容器上。保留图片自带背景；深浅主题可选择官方提供的对应版本并分别记录来源。 |
| 禁止改绘 | 不使用 VTracer、手工路径、系统字体或生成式图像重画标识；不删文字、截掉品牌组成部分、去背景、改色、反色、变形、补画或重新拼装。也不通过 CSS 滤镜、遮罩、`object-cover` 或裁切容器达到同样效果。 |
| 启动图标圆角 | 唯一的显示例外：官方以全出血方形发布、由各平台统一加圆角显示的应用启动图标（例如 Android APK 的 `application` 图标），可在服务商登记中设 `logoShape: 'launcher'`，显示时加与平台相近的圆角（`rounded-[22.5%]`）。文件仍保持官方像素不变，不去背景、不改色、不裁内容；其他图标保持自身形状。 |
| SVG | 只使用官方原生静态 SVG，不把 PNG 嵌入 SVG 充当矢量原件。检查没有脚本、外部资源或运行时字体依赖；原文件不适合静态打包时，选用其他官方静态格式或通用图标。 |

### 落盘与验证

1. 在本目录保存素材并更新本说明：记录对应产品、官方页面、直接资源 URL 或 CSS 选择器、核验日期、原始格式、像素尺寸、本地 SHA-256，以及所有必要提取或格式转换步骤。
2. 使用本地导入随应用打包，不在运行时热链官网图片。替换后更新服务商登记和中英文 README 等引用，移除已不再使用的旧素材；不要将服务商图标交给 MailX 自有品牌的 `icons:generate` 生成。
3. 检查实际使用的小尺寸（当前包含 14 / 18 / 20 / 24 / 32 / 40 px）以及浅深背景，确认图像完整、比例正确、没有用背景处理掩盖裁切；细小文字可能不可读，旁边的服务商名称仍须清楚。
4. 验证来源文件字节或解码像素、哈希、文档链接和生产资源打包；运行受影响的服务商 / 头像现有测试、前端 lint 与构建。仅图片和文档变更无需重跑真实邮箱收发测试。验证结果与限制写入 [验证指引](../../../../docs/development/validation.md)。

## QQ 邮箱

- 文件：`qqmail.png`，96 × 96，直接保存官方 PNG 原文件。
- 来源页面：[QQ 邮箱登录页](https://mail.qq.com/)。
- 原图：[QQ 邮箱图标](https://res.wx.qq.com/t/webmail/webmail/res/images/qqmail_favicon_96h.8d124a7.png)。
- 使用 QQ 邮箱专属图标，替换此前来自 QQ 即时通信官网的经典企鹅。QQ 邮箱同时提供 `qq.com` 和 `foxmail.com` 地址，因此共用此图；Foxmail 桌面客户端标识不用于表示邮箱地址。

## 网易 163 / 126 / yeah.net 邮箱

采用[网易邮箱总入口](https://email.163.com/?from=dashi)中服务商切换器实际使用的三个独立圆形图标，均为 100 × 100 PNG。选择官方的彩色圆底、白色字标版本，保留透明四角；在浅深背景和小尺寸下均能区分三个品牌。

三张图来自该页面引用的[官方 CSS](https://mimg.127.net/p/freemail/index/email/css/style.57f97fa3f54499e44d06.css)。仅解码其中的 Base64 数据，文件字节保持原样，没有从完整页眉裁出数字。

| 本地文件 | 官方样式选择器 | 原始素材 |
| --- | --- | --- |
| `netease-163.png` | `.m-login-content .u-urs-login.mail-163 .selector-163` | 100 × 100，红底白色 `163` |
| `netease-126.png` | `.m-login-content .u-urs-login.mail-126 .selector-126` | 100 × 100，绿底白色 `126` |
| `netease-yeah.png` | `.m-login-content .u-urs-login.mail-yeah .selector-yeah` | 100 × 100，红底白色 `yeah` |

## LINUX DO 邮箱

- 文件：`linuxdo.svg`，128 × 128 静态 SVG（`viewBox="0 0 120 120"`），542 字节。完整保留官方黑、灰白、黄三色圆标与透明四角，统一用于浅深主题，用于 `linuxdo`（`@linux.do` 邮箱）入口。
- 来源链：[LINUX DO Connect 官网](https://connect.linux.do/)的 `<link rel="icon">` 与 `<img class="logo">` 直接内嵌该 Base64 SVG（`<title>LINUX DO Logo</title>`，`version="1.2" baseProfile="tiny-ps"`）。核验日期：2026-12-25。
- 仅对官网内嵌的 Base64 做无损解码保存，只含 `<clipPath>`、`<circle>` 与 `<rect>`，无脚本、外部资源或运行时字体依赖，未修改路径、配色或尺寸。本地 SVG SHA-256：`7a4afc879633d66b8aa454afd4480cea968ff978cfcb4a36c2d07c8383b42401`。

## 中国移动 139 邮箱

- 文件：`mail-139.png`，66 × 66 RGBA PNG，保留完整官方图标的蓝色圆底、白色信封和 `139` 标识，不含推广信息。
- 来源链：[139 官方下载页](https://logininterface.mail.10086.cn/download/index.html)的 Android 下载入口指向[官方 APK](https://appdownload.mail.10086.cn/event/static/sys/20200723/PE-V11.6.0-9048001.apk)；APK 内的 `assets/blue/drawable/ic_mail_139.png` 与 `assets/black/drawable/ic_mail_139.png` 字节一致。
- 直接保留 APK 内 PNG 原文件，没有裁切、缩放、补画、去背景或改色；核验日期：2026-11-11。
- PNG 原文件 SHA-256：`837435be15ce7c6d53d6fb52f830bbbae9e3b42a9fe51e2a7cdd2a138cf3f2b1`。

## 中国电信 189 邮箱

- 文件：`mail-189.png`，256 × 256 RGBA PNG，10,629 字节。完整保留官方蓝色圆角方块与白色 `189` 标识，用于 `189`（中国电信 189 个人邮箱）入口；不用于中国电信企业邮箱。
- 来源链：[189 邮箱官网](https://mail.189.cn/)的 `link[rel="shortcut icon"]` 直接引用[官方 favicon.ico](https://189mail.dlife.cn/web/189mail/source/img/fav.ico)（256 × 256、32 位 ICO）。核验日期：2026-12-20。
- 原 ICO 保留 256 × 256 RGBA 像素与透明度，因 React Native 端需打包 PNG，仅做忠实的 ICO → PNG 栅格转换；解码后 262,144 字节 RGBA 与原图逐像素一致，未裁切、缩放、去背景、改色或重画。原 ICO SHA-256：`31903fe739058f44aee44da6a495bfe7be652295b855c77301a790fd5fc57222`；本地 PNG SHA-256：`035bae21488c681be4911a17ae0e20e2cbe71f737e01bfb752ed022d846ce4b0`。

## iCloud Mail

- 文件：`icloud-mail.png`，240 × 240 PNG，直接保存 Apple 官方浅色版原文件；统一用于浅深主题，保留蓝色圆角背景、白色信封及信封上的细小文字，没有裁切、改色或格式转换。
- 来源页面：[iCloud Mail](https://www.icloud.com/mail/)，核验日期：2026-11-06。
- 来源链：页面声明 `<base href="/system/icloud.com/2640Build24/en-us/">`，并引用[官方 `main.js`](https://www.icloud.com/system/icloud.com/2640Build24/en-us/main.js)。其中 AppIcon 的 `case "mail": case "mail2"` 明确选择 Mail 图标，并在浅色图片的 `srcSet` 中以 `3x` 引用 `../2b0f92bb67c43113d3f94d0d1377573c.png`；相对页面 base 解析得到下方原图 URL。
- 原图：[iCloud Mail 3x PNG](https://www.icloud.com/system/icloud.com/2640Build24/2b0f92bb67c43113d3f94d0d1377573c.png)。本地文件与下载原件字节一致，保留完整图形与原始长宽比例；SHA-256 见下表。

## Gmail

- 文件：`gmail.svg`，192 × 192 静态 SVG，直接保存 Google 官方原文件，1,298 字节；统一用于浅深主题，透明背景，没有修改路径、渐变或尺寸。
- 移动端栅格副本：`gmail.png`，192 × 192 RGBA PNG，7,572 字节。因 React Native 端需打包 PNG，由上述官方 `gmail.svg` 经 `@resvg/resvg-js` 按原始 192 × 192 画布忠实栅格解码生成，未裁切、缩放、去背景、改色或重画；原 SVG SHA-256：`0a242131424b796a26247a8edd41d66fa294da6d177897526a19b7e81aedfdb8`；本地 PNG SHA-256：`00a41522d18e0a708cc1fab65df2537be0debc50dcc43f617ef40104b4a09a1e`。
- 来源页面：[Gmail 产品页](https://workspace.google.com/products/gmail/)，核验日期：2026-11-08。页面导航中 `alt="Gmail"` 的产品图标引用下方原图。
- 原图：[Gmail 192px SVG](https://www.gstatic.com/images/branding/productlogos/gmail_2026/v2/web/192px.svg)，`content-type: image/svg+xml`，`last-modified: Mon, 09 Mar 2026 22:48:00 GMT`。本地文件与下载原件字节一致；只含路径与内部渐变，没有脚本、外部资源或字体依赖。

## Microsoft Outlook

- 文件：`outlook.svg`，48 × 48 静态 SVG，8,832 字节，直接保存 Microsoft 官方原文件；统一用于浅深主题，透明背景，没有修改路径、渐变或尺寸。用于“Outlook”入口（`microsoft-personal`，Outlook.com、Hotmail、Live 个人邮箱）。
- 移动端栅格副本：`outlook.png`，48 × 48 RGBA PNG，3,099 字节。因 React Native 端需打包 PNG，由上述官方 `outlook.svg` 经 `@resvg/resvg-js` 按原始 48 × 48 画布忠实栅格解码生成，未裁切、缩放、去背景、改色或重画；原 SVG SHA-256：`81bfb24bb128298a9ed0ea6fe8d9ba8cff703b26d6a7cbd18cc4314cecba8f1f`；本地 PNG SHA-256：`9b17824559ca8f69e4837b7bbd69e3739a1413ecb6ee1d3e92d442982ebe7e86`。
- 来源页面：Microsoft 365 产品图标，由 Microsoft 的 Fluent UI 文档说明：[`M365ProductIconsImplementation.md`](https://github.com/microsoft/fluentui/blob/master/apps/public-docsite/src/pages/Styles/M365ProductIconsPage/docs/web/M365ProductIconsImplementation.md)（`github.com/microsoft/fluentui`，路径 `apps/public-docsite/src/pages/Styles/M365ProductIconsPage/docs/web/`），其中把网页图标指向 `https://res-1.cdn.office.net/files/fabric-cdn-prod_20251008.001/assets/brand-icons/product/svg/{product}_48x1.svg`。核验日期：2026-11-10。
- 原图：[`outlook_48x1.svg`](https://res-1.cdn.office.net/files/fabric-cdn-prod_20251008.001/assets/brand-icons/product/svg/outlook_48x1.svg)，`content-type: image/svg+xml`，`last-modified: Thu, 09 Oct 2025 07:37:12 GMT`。本地文件与下载原件字节一致；只含路径与内部渐变，没有脚本、外部资源或字体依赖。
- 使用条件：依 [Microsoft Fabric Assets License](https://aka.ms/fluentui-assets-license)（`microsoft_fabric_assets_license_agreement_nov_2019.pdf`）第 1(b) 条，可以用这些素材“说明应用与一项或多项 Microsoft 产品和服务集成”；附件 1 允许在不可点击的并列清单中使用图标，旁边须有完整产品名称，图标保持原样、全彩正色版本。MailX 在服务商列表和账号标识里，图标旁边都显示“Outlook”名称，不作改色、反色、裁切或变形，也不让它充当可点击的 Microsoft 标识。许可证条款以原文为准，发布前如需更严格的判断应由权利人确认。

## Microsoft 365（Microsoft 标识）

- 文件：`microsoft.svg`，21 × 21 静态 SVG，343 字节，直接保存 Microsoft 官方原文件（四色方块标识，`<title>MS-SymbolLockup</title>`）；统一用于浅深主题，透明背景，没有修改。用于“Microsoft 365”入口（`microsoft-work`，工作或学校邮箱）。
- 移动端栅格副本：`microsoft.png`，21 × 21 RGBA PNG，134 字节。因 React Native 端需打包 PNG，由上述官方 `microsoft.svg` 经 `@resvg/resvg-js` 按原始 21 × 21 画布忠实栅格解码生成，未裁切、缩放、去背景、改色或重画；原 SVG SHA-256：`929f48f88c8ca7f3f5d294be47ec4caf51acc28ac25340c19a903125d7ecd84a`；本地 PNG SHA-256：`0d37bcaf143586bcba86dd2fcfac77ec5e38e4cdfdecc3e8ff8eddcfe3c7732c`。
- 来源页面：Microsoft Learn [Sign in with Microsoft branding guidelines](https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-branding-in-apps)，提供该文件供应用使用，并说明：用户尚未登录时，应称“工作或学校账号”，并用 Microsoft 标识表示这些账号由 Microsoft 管理；不得改动标识。核验日期：2026-11-10。
- 原图：[`ms-symbollockup_mssymbol_19.svg`](https://learn.microsoft.com/en-us/entra/identity-platform/media/howto-add-branding-in-apps/ms-symbollockup_mssymbol_19.svg)。本地文件与下载原件字节一致，只含四个纯色矩形，没有脚本、外部资源或字体依赖。
- 此入口表示 Microsoft 工作或学校账号的浏览器登录，采用登录品牌指南指定的 Microsoft 标识。独立的自建 Exchange 入口采用下面的 Exchange 产品图标；两者分别标识云端登录和自建服务器接入。

## Microsoft Exchange（自建服务器）

- 文件：`exchange.png`，192 × 192 RGBA PNG，9,730 字节，直接保存 Microsoft 官方原文件。统一用于浅深主题，保留完整蓝色图形、白色 E 字标和透明背景，没有裁切、缩放文件、改色或格式转换。
- 官方来源：[MicrosoftDocs / microsoft-365-docs 中的产品图标](https://github.com/MicrosoftDocs/microsoft-365-docs/blob/f732381b56f7c3aa64fb28abe56213b30ccdb7e3/microsoft-365/media/logos/exchange.png)。[Adding M365 product logos](https://github.com/MicrosoftDocs/microsoft-365-docs/commit/f732381b56f7c3aa64fb28abe56213b30ccdb7e3) 提交明确加入该 Exchange 产品素材，不属于架构图标包；核验日期：2026-11-16。
- [原始 PNG（固定提交）](https://raw.githubusercontent.com/MicrosoftDocs/microsoft-365-docs/f732381b56f7c3aa64fb28abe56213b30ccdb7e3/microsoft-365/media/logos/exchange.png)。本地文件与官方原件字节一致，SHA-256 为 `c5b2dbc1cc27483d5513ed183a5dedac5d59ad101a57593909b24e1048281ebd`。
- 素材署名：Microsoft。来源仓库的文档许可为 [CC BY 4.0](https://github.com/MicrosoftDocs/microsoft-365-docs/blob/f732381b56f7c3aa64fb28abe56213b30ccdb7e3/LICENSE)（[许可说明](https://creativecommons.org/licenses/by/4.0/)）；原图未修改。该许可不授予商标权，Exchange 名称与标识仍属于 Microsoft。此图仅用于标识 MailX 支持的产品，不表示 Microsoft 背书。
- 使用方式：`exchange-self-hosted` 的 `logo` 本地导入；选择入口、账号标签和启用服务商图标的头像沿用现有 `object-contain` 等比显示，关闭服务商图标偏好时仍显示账号首字。

## 新浪免费邮箱

- 文件：`sina-mail.png`，192 × 192 RGB PNG，13,108 字节。完整保留黄底、白色信封和新浪眼睛图形，用于 `sina.com` 与 `sina.cn` 免费邮箱；不用于新浪 VIP 邮箱或企业邮箱。
- 来源链：[新浪邮箱官方客户端下载页](https://mail.sina.com.cn/client/mobile/index.php?suda-key=mail_app&suda-value=login)的 Android 下载入口指向官方 APK `SinaMail-freeOfficial-2.1.33-2375.apk`（`edge.sinastorage.com/ft0.storage.mail.sina.com.cn/client/mobile/`，包名 `com.sina.mail.free`，版本 2.1.33，APK SHA-256 `4bc9c53e2aca5888bef9cc2f6f2ac86fa4196685a64259c7c3a0f10f319378a8`）。`AndroidManifest.xml` 的 `application` 图标为资源 `0x7F0E0015`，经 `resources.arsc` 解析为 hdpi `res/dm2.png`（192 × 192）、xhdpi `res/fk.png`（256）、xxhdpi `res/e8.png`（384）、xxxhdpi `res/eg.png`（512），四者为同一设计。核验日期：2026-11-28。
- 采用官方 hdpi 版本 `res/dm2.png`，界面最大 40 px 显示时足够清晰，无需自行缩放。原件 14,675 字节，SHA-256 `224c7106d5c54ff58d453bc8e838c7704fb3d98dc6cffdf96c16113084685877`；仅用 oxipng 无损重新编码以减小体积，尺寸、模式与全部像素经逐像素比对与原件一致。
- 该图是全出血方形启动图标，按上文「启动图标圆角」规则在显示时加圆角，文件本身不处理。
- 此前使用[新浪帮助中心](https://help.sina.com.cn/)引用的 84 × 84 JPEG（同一设计），清晰度不足，已替换。未采用[免费邮箱登录页](https://mail.sina.com.cn/)的 [favicon](https://mail.sina.com.cn/favicon.ico)（与新浪门户 favicon 字节相同）和登录页的 `apple-touch-icon`（旧版设计）；APK 内没有官方的透明圆角版本。

## Fastmail

- 专用预设暂缓，没有 Fastmail 添加入口；以下仅保留素材调研，不随应用打包标识。核验日期：2026-11-19。
- 原件：[Fastmail 媒体中心](https://www.fastmail.com/media-kit/) → **Download logos** → [官方 ZIP](https://www.fastmail.com/assets/brand/Fastmail_Logos.zip)。其中 `Fastmail_Logos_RGB/FM-Icon-RGB.png` 是独立彩色图标，3073 × 3073，118,934 字节，SHA-256 `bd08edf72f994cd6c9c99710030d3617bc32ed5806839fa2bb614b4e61b02fce`。图标确实存在；未确认的是 MailX 的分发许可。
- [Fastmail 品牌指南](https://www.fastmail.com/policies/brand-guidelines/) General terms §2 的有限许可仅限 Fastmail 批准的用途，例举符合 API 条款和开发者政策的开发者开发所定义的 `Client Application`；Logo use guidelines §1.5.2.6 列明不得分发或以其他方式提供标识。仅采用标准 IMAP/SMTP 的预设不应视作获批应用，也不据媒体包可下载就认定有分发许可。另核对了 [Fastmail 现行服务条款](https://www.fastmail.com/policies/terms-of-service/)（2026-07-02 生效）。

## 飞书邮箱（中国版）

- 文件：`feishu.png`，700 × 700 RGBA PNG，13,812 字节。此入口使用**飞书主品牌标识**，不使用帮助中心“邮箱”栏目的黄色信封。只用于“飞书邮箱（中国版）”；国际版入口使用下列 Lark 官网原件。
- 来源链：[飞书邮箱产品页](https://www.feishu.cn/product/email)的 `link[rel="icon"]` 指向[官方透明底 PNG](https://p1-hera.feishucdn.com/tos-cn-i-jbbdkfciu3/84a9f036fe2b44f99b899fff4beeb963~tplv-jbbdkfciu3-image:0:0.image)；[飞书官网](https://www.feishu.cn/)的分享图也使用该素材的缩小版本。保留官方配色、留白及透明度，不做格式转换、裁切或主题换色。核验日期：2026-11-20。

## Lark Mail（国际版）

- 文件：`lark.png`，700 × 700 RGBA PNG，13,052 字节。仅用于 `lark` 入口，和中国版入口分别显示完整产品名称；不通过改色、裁切或叠加角标区分两者。
- 来源：[Lark 邮箱产品页](https://www.larksuite.com/en_us/product/email)的 `link[rel="icon"]` 引用[透明背景 PNG 原件](https://p16-hera-overseas.larksuitecdn.com/tos-mya-i-lojyj5t9n9/9b87226605154fb7b8141a9c94de22e9.png~tplv-lojyj5t9n9-origin.image)。直接保存 CDN 返回的完整文件，未重新编码；不复用中国版素材，也不从横向字标提取图形。核验日期：2026-11-20。

## 阿里邮箱（阿里云邮箱 / 阿里企业邮箱）

- 文件：`alimail.png`，192 × 192 RGB PNG，8,255 字节。完整保留白底与红色折叠 M 阿里邮箱产品标识，用于 `aliyun`（阿里云邮箱）与 `aliyun-qiye`（阿里企业邮箱）两个入口，分别配完整产品名称显示；不使用阿里云集团云标识替代。
- 来源链：[阿里云邮箱登录页](https://mail.aliyun.com/) 与 [阿里企业邮箱登录页](https://qiye.aliyun.com/) 顶部「客户端」均指向[阿里邮箱官方客户端下载页](https://mail.aliyun.com/mail-pages/download.html)，其中 iOS 下载入口 `https://mail.aliyun.com/mail-pages/download/alimail_ios` 302 跳转至 Apple App Store 官方应用[阿里邮箱（`id1590302171`）](https://apps.apple.com/cn/app/id1590302171)（发布者 `Alibaba Cloud Computing Ltd.`，包名 `com.alibaba.alimail.store.catalyst2`）。经 iTunes Lookup 确认其官方应用图标原件为 [192 × 192 PNG](https://is1-ssl.mzstatic.com/image/thumb/Purple221/v4/e6/c7/99/e6c79923-2608-4aec-6de0-416111267e98/AppIcon-0-0-1x_U007emarketing-0-8-0-85-220.png/192x192bb.png)。直接保存 CDN 返回的 PNG 字节，未裁切、去背景、改色或重新编码。核验日期：2026-12-14。
- 该图是全出血方形启动图标，按上文「启动图标圆角」规则在显示时设 `logoShape: 'launcher'` 加圆角，文件本身保持官方像素不变。

## Yahoo Mail

- 文件：`yahoo-mail.png`，250 × 250 RGBA PNG，33,688 字节。完整保留官方 Yahoo Mail 紫色图标与自带透明圆角，用于 `yahoo`（Yahoo 邮箱国际版）入口；不用于 Yahoo! JAPAN。
- 来源链：[Yahoo Mail 官方移动产品页](https://mobile.yahoo.com/mail)直接引用[官方产品图标 PNG 原件](https://s.yimg.com/cv/apiv2/myc/mail/Mail_iOS_app_icon.png)。直接保存官网 CDN 返回的原始字节，未裁切、缩放、改色或重新编码；图形四角本身已是透明圆角，因此不额外设置 `logoShape: 'launcher'`。核验日期：2026-12-17。

## Yandex Mail

- 文件：`yandex-mail.png`，192 × 192 RGB PNG，6,314 字节。完整保留 Yandex Mail 信封产品标识，用于 `yandex`（Yandex 邮箱及 Yandex 360）入口；不使用 Yandex 360 套件三球标识替代。
- 来源链：[Yandex Mail 官方产品页](https://360.yandex.com/mail/)直接链向 Apple App Store 官方应用[Yandex Mail（`id441785419`）](https://apps.apple.com/ru/app/id441785419)（发布者 `DIRECT CURSUS COMPUTER SYSTEMS TRADING LLC`，包名 `ru.yandex.mail`）。经 iTunes Lookup（`https://itunes.apple.com/lookup?id=441785419`）确认其官方应用图标原件为 [192 × 192 PNG](https://is1-ssl.mzstatic.com/image/thumb/Purple221/v4/e1/84/ab/e184abb0-1424-5ce0-612e-154b9d6bda8f/AppIcon-0-0-1x_U007epad-0-1-0-85-220.png/192x192bb.png)。直接保存 CDN 返回的原始 PNG 字节，未裁切、去背景、改色或重新编码。核验日期：2026-12-17。
- 该图是全出血方形启动图标，按上文「启动图标圆角」规则在显示时设 `logoShape: 'launcher'` 加圆角，文件本身保持官方像素不变。

## 文件核验与维护

QQ 邮箱与网易邮箱的核验日期：2026-10-30；中国移动 139 邮箱的核验日期：2026-11-11；中国电信 189 邮箱的核验日期：2026-12-20；iCloud Mail 的核验日期：2026-11-06；Gmail 的核验日期：2026-11-08；Microsoft Outlook 与 Microsoft 标识的核验日期：2026-11-10；Exchange 的核验日期：2026-11-16。下表记录本地文件的 SHA-256，用于发现素材更新或意外修改。

| 文件 | SHA-256 |
| --- | --- |
| `qqmail.png` | `ea5718ce82f326c827ac6de52bc2e759864650956062faa61fcaf61694d0ab6e` |
| `netease-163.png` | `3c47492e5f0c3ab280571be237468d245111cb24df5454b250138e5ae8134ada` |
| `netease-126.png` | `7a938c619dbeca51d4ece451d4f8b02107435638be5ab6e98fa3ed8c3d694b2d` |
| `netease-yeah.png` | `77f34d1b7c3ac5477cf9a1e79e8c601a990332e9186aeab428e0dd3a82d4fc86` |
| `linuxdo.svg` | `7a4afc879633d66b8aa454afd4480cea968ff978cfcb4a36c2d07c8383b42401` |
| `mail-139.png` | `837435be15ce7c6d53d6fb52f830bbbae9e3b42a9fe51e2a7cdd2a138cf3f2b1` |
| `mail-189.png` | `035bae21488c681be4911a17ae0e20e2cbe71f737e01bfb752ed022d846ce4b0` |
| `icloud-mail.png` | `eb04a20229ea2fe673b7b78bf84213176a8ae765bf5c5ec88ac5c2458585f869` |
| `gmail.svg` | `0a242131424b796a26247a8edd41d66fa294da6d177897526a19b7e81aedfdb8` |
| `gmail.png` | `00a41522d18e0a708cc1fab65df2537be0debc50dcc43f617ef40104b4a09a1e` |
| `outlook.svg` | `81bfb24bb128298a9ed0ea6fe8d9ba8cff703b26d6a7cbd18cc4314cecba8f1f` |
| `outlook.png` | `9b17824559ca8f69e4837b7bbd69e3739a1413ecb6ee1d3e92d442982ebe7e86` |
| `microsoft.svg` | `929f48f88c8ca7f3f5d294be47ec4caf51acc28ac25340c19a903125d7ecd84a` |
| `microsoft.png` | `0d37bcaf143586bcba86dd2fcfac77ec5e38e4cdfdecc3e8ff8eddcfe3c7732c` |
| `exchange.png` | `c5b2dbc1cc27483d5513ed183a5dedac5d59ad101a57593909b24e1048281ebd` |
| `sina-mail.png` | `dfcbe0e693a306ae1ed64c20bc55c3d5b811155f8462b50729dc5a91a9038ab7` |
| `feishu.png` | `cfd2b879c472a2674520492c84a0304c537a19964b8a2dcd3562c57de773268b` |
| `lark.png` | `a99925e6db13b5a72c64dde7ec4d9b63b8af6d84ec2e5fd2e7c975d00a519c3c` |
| `alimail.png` | `2df360be5294b3609c8a1f1f423faadbeae24e6537e76ddf93ffa09fa164e576` |
| `yahoo-mail.png` | `d6e0fec0401c623594871612bbeb614ada2385e5586c441f0603c6f5fd0b726c` |
| `yandex-mail.png` | `c2b26201df15d3db020518bc2e6e6e07b238e86f75d28ba352303661105eebc2` |

服务商名称及图形属于各自权利人，与 MailX 自有品牌资源分开维护。
