import 'i18next'
import common from '../../../locales/zh-CN/common.json'
import settings from '../../../locales/zh-CN/settings.json'
import accounts from '../../../locales/zh-CN/accounts.json'
import mail from '../../../locales/zh-CN/mail.json'
import composer from '../../../locales/zh-CN/composer.json'
import errors from '../../../locales/zh-CN/errors.json'
import updater from '../../../locales/zh-CN/updater.json'
import now from '../../../locales/zh-CN/now.json'
import ai from '../../../locales/zh-CN/ai.json'
import appMenu from '../../../locales/zh-CN/appMenu.json'
import profiles from '../../../locales/zh-CN/profiles.json'
import contacts from '../../../locales/zh-CN/contacts.json'
import onboarding from '../../../locales/zh-CN/onboarding.json'
import notifications from '../../../locales/zh-CN/notifications.json'

declare module 'i18next' {
  interface CustomTypeOptions {
    defaultNS: 'common'
    returnNull: false
    resources: { common: typeof common; settings: typeof settings; accounts: typeof accounts; mail: typeof mail; composer: typeof composer; errors: typeof errors; updater: typeof updater; now: typeof now; ai: typeof ai; appMenu: typeof appMenu; onboarding: typeof onboarding; profiles: typeof profiles; contacts: typeof contacts; notifications: typeof notifications }
  }
}
